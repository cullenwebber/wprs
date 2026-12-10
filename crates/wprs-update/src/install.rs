//! Installing a release, and rolling back (ADR 0020).
//!
//! `install` runs in its own process (`wprs update install`, started by the
//! CLI, the Updates screen or the automatic updater), never inside the
//! server it replaces:
//!
//! 1. fetch and verify the signed feed, pick the release (never a lower
//!    version), check the database can migrate to it;
//! 2. download the bundle, check size, SHA-256 and signature, unpack it and
//!    ask the new binary its version;
//! 3. back up the database;
//! 4. maintenance mode, when the schema changes;
//! 5. keep the old binary as `wprs.previous` and the old asset folders under
//!    `wp-content/upgrade/wprs/previous`, then rename the new ones in;
//! 6. run pending `wprs_db_version` migrations with the new binary;
//! 7. restart: start the new server next to the old one (both listen on the
//!    port), wait for its health check, then stop the old one gracefully;
//! 8. on any failure after step 5, put the old files back, restore the
//!    backup if the schema changed, make sure the old version serves again,
//!    and record the failure for the admin notice.

use crate::archive::{self, Bundle};
use crate::feed::{self, Feed, Release};
use crate::health;
use crate::keys::PublicKey;
use crate::policy;
use crate::status::{State, StatusFile};
use crate::version::Version;
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Exit status of `wprs serve` after SIGHUP: "restart me" for a supervisor
/// (systemd's `Restart=on-failure` restarts it with the binary now on disk).
pub const EXIT_RESTART: i32 = 75;

/// Largest bundle downloaded.
const MAX_BUNDLE_BYTES: u64 = 1024 * 1024 * 1024;

/// Where an install keeps its files.
#[derive(Debug, Clone)]
pub struct Layout {
    /// The wprs binary that is replaced.
    pub binary: PathBuf,
    /// The install root (`--root`): wp-admin, wp-includes, wp-content.
    pub root: PathBuf,
    /// `wp-content/upgrade/wprs`.
    pub work: PathBuf,
}

impl Layout {
    pub fn new(binary: PathBuf, root: PathBuf) -> Self {
        let work = work_dir(&root);
        Self { binary, root, work }
    }

    /// `wprs.previous` next to the binary.
    pub fn previous_binary(&self) -> PathBuf {
        let name = self
            .binary
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "wprs".into());
        self.binary.with_file_name(format!("{name}.previous"))
    }

    fn staged_binary(&self) -> PathBuf {
        let name = self
            .binary
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "wprs".into());
        self.binary.with_file_name(format!(".{name}.new"))
    }

    fn staging(&self) -> PathBuf {
        self.work.join("staging")
    }

    fn previous_assets(&self) -> PathBuf {
        self.work.join("previous")
    }

    fn trash(&self) -> PathBuf {
        self.work.join("trash")
    }

    pub fn journal(&self) -> PathBuf {
        self.work.join("journal.json")
    }

    /// `ABSPATH/.maintenance`, as WordPress.
    pub fn maintenance(&self) -> PathBuf {
        self.root.join(".maintenance")
    }
}

/// `wp-content/upgrade/wprs` under an install root.
pub fn work_dir(root: &Path) -> PathBuf {
    root.join("wp-content").join("upgrade").join("wprs")
}

/// How `wprs serve` was started, recorded by the server at start-up in
/// `<work>/serve.json` so an update can restart it the same way.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ServeArgs {
    pub config: PathBuf,
    pub listen: SocketAddr,
    pub workers: u16,
    pub root: PathBuf,
    #[serde(default)]
    pub pid_file: Option<PathBuf>,
    pub pid: u32,
    pub binary: PathBuf,
    pub version: String,
    /// `systemd` when the server runs under a supervisor that restarts it.
    #[serde(default)]
    pub supervisor: Option<String>,
}

impl ServeArgs {
    pub fn path(work: &Path) -> PathBuf {
        work.join("serve.json")
    }

    pub fn read(work: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(Self::path(work)).ok()?).ok()
    }

    pub fn write(&self, work: &Path) -> Result<(), String> {
        fs::create_dir_all(work).map_err(|e| e.to_string())?;
        let path = Self::path(work);
        let tmp = path.with_extension(format!("json.{}", std::process::id()));
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    fn command(&self, binary: &Path, listen: SocketAddr, pid_file: bool) -> Command {
        let mut cmd = Command::new(binary);
        cmd.arg("serve")
            .arg("--config")
            .arg(&self.config)
            .arg("--listen")
            .arg(listen.to_string())
            .arg("--workers")
            .arg(self.workers.to_string())
            .arg("--root")
            .arg(&self.root);
        if pid_file && let Some(p) = &self.pid_file {
            cmd.arg("--pid-file").arg(p);
        }
        cmd
    }
}

/// How the running server is replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restart {
    /// Start the new server beside the old one (SO_REUSEPORT), then stop
    /// the old one: no request is refused.
    Handoff { old_pid: u32 },
    /// Ask the old server to exit with [`EXIT_RESTART`]; its supervisor
    /// starts the binary now on disk.
    Supervisor { old_pid: u32 },
    /// No server is running: check the new binary on a free loopback port.
    Standalone,
}

impl Restart {
    /// Choose from the recorded serve state: a live server is handed off,
    /// or restarted by its supervisor.
    pub fn detect(serve: Option<&ServeArgs>) -> Self {
        match serve {
            Some(s) if process_alive(s.pid) => match s.supervisor.as_deref() {
                Some(_) => Self::Supervisor { old_pid: s.pid },
                None => Self::Handoff { old_pid: s.pid },
            },
            _ => Self::Standalone,
        }
    }
}

/// The site-specific steps: HTTP, the database and stored state.
pub trait Host {
    /// GET a URL through wprs's HTTP client.
    fn fetch(&mut self, url: &str, limit: usize) -> Result<Vec<u8>, String>;
    /// `generated_at` of the newest feed accepted before (0 for none).
    fn seen_feed(&mut self) -> i64;
    /// Store an accepted feed (replay protection, the Updates screen).
    fn remember_feed(&mut self, feed: &Feed);
    /// The database's `wprs_db_version`.
    fn db_version(&mut self) -> Result<u32, String>;
    /// Back the database up; the backup's path, or None when the engine has
    /// no backup path (the caller refuses unless backups are skipped).
    fn backup_database(&mut self, label: &str) -> Result<Option<PathBuf>, String>;
    /// Put a backup back.
    fn restore_database(&mut self, backup: &Path) -> Result<(), String>;
}

pub struct Options {
    pub layout: Layout,
    /// wprs.toml.
    pub config: PathBuf,
    /// How the server runs (for the restart), if known.
    pub serve: Option<ServeArgs>,
    pub restart: Restart,
    pub feed_url: String,
    pub channel: String,
    pub keys: Vec<PublicKey>,
    pub current: Version,
    pub target: String,
    /// `--version X`; None for the newest release.
    pub requested: Option<String>,
    pub health_timeout: Duration,
    pub skip_backup: bool,
    /// `cli`, `admin` or `automatic`.
    pub trigger: String,
    pub echo: bool,
}

/// What an install changed, kept for `wprs update rollback`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Journal {
    pub from: String,
    pub to: String,
    pub binary: PathBuf,
    pub previous_binary: PathBuf,
    /// Paths under the root that were replaced, and whether one existed.
    pub swapped: Vec<(PathBuf, bool)>,
    pub backup: Option<PathBuf>,
    pub db_version_before: u32,
    pub completed_at: i64,
    #[serde(default)]
    pub rolled_back: bool,
}

impl Journal {
    pub fn read(layout: &Layout) -> Option<Self> {
        serde_json::from_slice(&fs::read(layout.journal()).ok()?).ok()
    }

    fn save(&self, layout: &Layout) -> Result<(), String> {
        fs::create_dir_all(&layout.work).map_err(|e| e.to_string())?;
        let tmp = layout.journal().with_extension("json.tmp");
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        fs::rename(&tmp, layout.journal()).map_err(|e| e.to_string())
    }
}

/// Fetch and verify the feed (the "Check again" step).
pub fn check(
    host: &mut dyn Host,
    feed_url: &str,
    channel: &str,
    keys: &[PublicKey],
) -> Result<Feed, String> {
    let bytes = host.fetch(feed_url, feed::MAX_FEED_BYTES)?;
    let feed = feed::verify(&bytes, keys, channel, crate::now(), host.seen_feed())
        .map_err(|e| e.to_string())?;
    host.remember_feed(&feed);
    Ok(feed)
}

/// Install a release. Returns the journal of a completed update.
pub fn install(opts: &Options, host: &mut dyn Host) -> Result<Journal, String> {
    let layout = &opts.layout;
    fs::create_dir_all(&layout.work).map_err(|e| format!("{}: {e}", layout.work.display()))?;
    let _lock = Lock::acquire(&layout.work)?;
    let current = opts.current.to_string();
    let mut status = StatusFile::new(
        &layout.work,
        &current,
        opts.requested.as_deref().unwrap_or(""),
        &opts.trigger,
    );
    status.echo = opts.echo;
    match prepare(opts, host, &mut status) {
        Ok((release, bundle, db_before)) => {
            apply(opts, host, &mut status, &release, &bundle, db_before)
        }
        Err(e) => {
            status.finish(State::Failed, Some(e.clone()));
            Err(e)
        }
    }
}

/// Steps 1 and 2: nothing on the site changes.
fn prepare(
    opts: &Options,
    host: &mut dyn Host,
    status: &mut StatusFile,
) -> Result<(Release, Bundle, u32), String> {
    status.step(format!("Checking {} for updates…", opts.feed_url));
    let feed = check(host, &opts.feed_url, &opts.channel, &opts.keys)?;
    let release = policy::select(
        &feed,
        &opts.current,
        &opts.target,
        opts.requested.as_deref(),
    )
    .map_err(|e| e.to_string())?
    .clone();
    status.set_target(&release.version);
    let db_before = host.db_version()?;
    if db_before < release.min_db_version {
        return Err(format!(
            "wprs {} cannot migrate this database (wprs_db_version {db_before}; it needs {} or later). Install an intermediate release first.",
            release.version, release.min_db_version
        ));
    }
    if db_before > release.db_version {
        return Err(format!(
            "this database (wprs_db_version {db_before}) is newer than wprs {} supports ({})",
            release.version, release.db_version
        ));
    }
    let artifact = release
        .artifacts
        .get(&opts.target)
        .ok_or_else(|| format!("wprs {} has no build for {}", release.version, opts.target))?;
    if artifact.size > MAX_BUNDLE_BYTES {
        return Err("the update bundle is larger than 1 GiB".into());
    }
    if !(artifact.url.starts_with("https://") || feed::is_loopback_http(&artifact.url)) {
        return Err("update bundles are only downloaded over https".into());
    }
    status.step(format!("Downloading update from {}…", artifact.url));
    let bytes = host.fetch(&artifact.url, artifact.size as usize + 1)?;
    status.step("Verifying the download (SHA-256 and Ed25519 signature)…");
    feed::verify_artifact(&opts.keys, &release.version, &opts.target, artifact, &bytes)?;
    status.step("Unpacking the update…");
    let bundle = archive::unpack(&bytes, &opts.layout.staging())?;
    drop(bytes);
    status.step("Checking the new version…");
    let reported = run_capture(&bundle.binary, &["update", "version"])?;
    if reported.trim() != release.version {
        return Err(format!(
            "the downloaded binary reports version {:?}, not {}",
            reported.trim(),
            release.version
        ));
    }
    Ok((release, bundle, db_before))
}

/// Steps 3 to 8.
fn apply(
    opts: &Options,
    host: &mut dyn Host,
    status: &mut StatusFile,
    release: &Release,
    bundle: &Bundle,
    db_before: u32,
) -> Result<Journal, String> {
    let layout = &opts.layout;
    let backup = if opts.skip_backup {
        status.step("Skipping the database backup (--skip-backup).");
        None
    } else {
        status.step("Backing up the database…");
        let label = format!("{}-to-{}", opts.current, release.version);
        match host.backup_database(&label) {
            Ok(Some(path)) => {
                status.step(format!("Database backed up to {}.", path.display()));
                Some(path)
            }
            Ok(None) => {
                let e = "this database engine has no automatic backup; back it up yourself and run `wprs update install --skip-backup`".to_string();
                status.finish(State::Failed, Some(e.clone()));
                return Err(e);
            }
            Err(e) => {
                let e = format!("database backup failed: {e}");
                status.finish(State::Failed, Some(e.clone()));
                return Err(e);
            }
        }
    };
    let schema_change = release.db_version > db_before;
    if schema_change {
        status.step("Enabling Maintenance mode…");
        maintenance(layout, true)?;
    }
    status.step("Installing the latest version…");
    let mut journal = Journal {
        from: opts.current.to_string(),
        to: release.version.clone(),
        binary: layout.binary.clone(),
        previous_binary: layout.previous_binary(),
        swapped: Vec::new(),
        backup,
        db_version_before: db_before,
        completed_at: 0,
        rolled_back: false,
    };
    if let Err(e) = swap_in(layout, bundle, &mut journal) {
        let _ = restore_files(layout, &journal);
        maintenance(layout, false)?;
        status.finish(State::Failed, Some(e.clone()));
        return Err(e);
    }
    let mut spawned: Option<u32> = None;
    let outcome = (|| -> Result<(), String> {
        status.step("Upgrading database…");
        let out = run_capture(
            &layout.binary,
            &[
                "update",
                "migrate",
                "--config",
                &opts.config.to_string_lossy(),
            ],
        )?;
        let out = out.trim();
        if !out.is_empty() {
            status.step(out.to_string());
        }
        status.step("Restarting wprs…");
        restart(opts, &release.version, &mut spawned, status)
    })();
    match outcome {
        Ok(()) => {
            if schema_change {
                status.step("Disabling Maintenance mode…");
            }
            maintenance(layout, false)?;
            journal.completed_at = crate::now();
            journal.save(layout)?;
            let _ = fs::remove_dir_all(layout.staging());
            let _ = fs::remove_dir_all(layout.trash());
            status.step(format!("wprs updated successfully to {}.", release.version));
            status.finish(State::Done, None);
            Ok(journal)
        }
        Err(e) => {
            recover(opts, host, status, &journal, spawned, &e);
            Err(e)
        }
    }
}

/// Undo a failed install: old files back, the backup back when the schema
/// moved, the old version serving again, the failure recorded.
fn recover(
    opts: &Options,
    host: &mut dyn Host,
    status: &mut StatusFile,
    journal: &Journal,
    spawned: Option<u32>,
    error: &str,
) {
    let layout = &opts.layout;
    status.step(format!(
        "The update failed: {error}. Restoring wprs {}…",
        journal.from
    ));
    if let Some(pid) = spawned {
        stop_process(pid, Duration::from_secs(10));
    }
    let mut problems = Vec::new();
    if let Err(e) = restore_files(layout, journal) {
        problems.push(format!("restoring files: {e}"));
    }
    match host.db_version() {
        Ok(now) if now != journal.db_version_before => match &journal.backup {
            Some(backup) => {
                status.step(format!("Restoring the database from {}…", backup.display()));
                if let Err(e) = host.restore_database(backup) {
                    problems.push(format!("restoring the database: {e}"));
                }
            }
            None => problems.push("the schema changed and there is no backup".into()),
        },
        Ok(_) => status.step("The database schema did not change; the backup is kept."),
        Err(e) => problems.push(format!("reading wprs_db_version: {e}")),
    }
    let mut ignored = None;
    if let Err(e) = ensure_serving(opts, &journal.from, &mut ignored, status) {
        problems.push(format!("restarting wprs {}: {e}", journal.from));
    }
    let _ = maintenance(layout, false);
    let message = if problems.is_empty() {
        format!(
            "The update to wprs {} failed and wprs {} was restored: {error}",
            journal.to, journal.from
        )
    } else {
        format!(
            "The update to wprs {} failed: {error}. Restoring wprs {} also failed: {}",
            journal.to,
            journal.from,
            problems.join("; ")
        )
    };
    status.finish(State::RolledBack, Some(message));
}

/// After files were restored, make sure `version` is what answers.
fn ensure_serving(
    opts: &Options,
    version: &str,
    spawned: &mut Option<u32>,
    status: &mut StatusFile,
) -> Result<(), String> {
    match &opts.restart {
        Restart::Standalone => Ok(()),
        Restart::Handoff { old_pid } => {
            if process_alive(*old_pid) {
                // The old server never stopped serving.
                return Ok(());
            }
            status.step(format!("Starting wprs {version} again…"));
            start_detached(opts, version, spawned)
        }
        Restart::Supervisor { .. } => {
            let serve = opts.serve.as_ref().ok_or("no recorded serve arguments")?;
            match health::probe(serve.listen, Duration::from_secs(2)) {
                Ok(h) if h.version == version => Ok(()),
                Ok(h) => {
                    let pid = h.pid.ok_or("the server did not report its pid")?;
                    restart_with(
                        opts,
                        &Restart::Supervisor { old_pid: pid },
                        version,
                        spawned,
                        status,
                    )
                }
                // The supervisor keeps restarting the (restored) binary.
                Err(_) => wait_for_version(serve.listen, version, None, opts.health_timeout),
            }
        }
    }
}

/// Start the server with the restored binary when nothing serves.
fn start_detached(opts: &Options, version: &str, spawned: &mut Option<u32>) -> Result<(), String> {
    let serve = opts.serve.as_ref().ok_or("no recorded serve arguments")?;
    let mut child = spawn_server(opts, serve.listen, true)?;
    *spawned = Some(child.id());
    wait_healthy(&mut child, serve.listen, version, opts.health_timeout)
}

fn restart(
    opts: &Options,
    version: &str,
    spawned: &mut Option<u32>,
    status: &mut StatusFile,
) -> Result<(), String> {
    restart_with(opts, &opts.restart, version, spawned, status)
}

fn restart_with(
    opts: &Options,
    how: &Restart,
    version: &str,
    spawned: &mut Option<u32>,
    status: &mut StatusFile,
) -> Result<(), String> {
    match how {
        Restart::Standalone => {
            let addr = free_loopback()?;
            let mut child = spawn_server(opts, addr, false)?;
            let result = wait_healthy(&mut child, addr, version, opts.health_timeout);
            stop_child(&mut child);
            result.map(|_| status.step("The new version started and answered its health check."))
        }
        Restart::Handoff { old_pid } => {
            let serve = opts.serve.as_ref().ok_or("no recorded serve arguments")?;
            let mut child = spawn_server(opts, serve.listen, true)?;
            *spawned = Some(child.id());
            wait_healthy(&mut child, serve.listen, version, opts.health_timeout)?;
            status.step("The new version is serving; stopping the old one…");
            stop_process(*old_pid, Duration::from_secs(30));
            // Every answer must now come from the new version.
            for _ in 0..5 {
                std::thread::sleep(Duration::from_millis(200));
                if let Some(code) = child.try_wait().map_err(|e| e.to_string())? {
                    return Err(format!("the new server exited with {code}"));
                }
                let h = health::probe(serve.listen, Duration::from_secs(5))?;
                if h.version != version {
                    return Err(format!(
                        "health reports version {} after the restart",
                        h.version
                    ));
                }
            }
            Ok(())
        }
        Restart::Supervisor { old_pid } => {
            let serve = opts.serve.as_ref().ok_or("no recorded serve arguments")?;
            if !signal(*old_pid, "HUP") {
                return Err(format!("could not signal wprs (pid {old_pid})"));
            }
            wait_for_version(serve.listen, version, Some(*old_pid), opts.health_timeout)
        }
    }
}

fn spawn_server(opts: &Options, listen: SocketAddr, pid_file: bool) -> Result<Child, String> {
    let serve = match &opts.serve {
        Some(s) => s.clone(),
        None => ServeArgs {
            config: opts.config.clone(),
            listen,
            workers: 1,
            root: opts.layout.root.clone(),
            pid_file: None,
            pid: 0,
            binary: opts.layout.binary.clone(),
            version: String::new(),
            supervisor: None,
        },
    };
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(opts.layout.work.join("server.log"))
        .map_err(|e| e.to_string())?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = serve.command(&opts.layout.binary, listen, pid_file);
    // Lets the new server bind the port the old one still listens on.
    cmd.env("WPRS_HANDOFF", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(err));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Its own process group: it outlives the server that started us.
        cmd.process_group(0);
    }
    cmd.spawn()
        .map_err(|e| format!("starting {}: {e}", opts.layout.binary.display()))
}

/// Wait until `addr` answers health from this child with `version`.
fn wait_healthy(
    child: &mut Child,
    addr: SocketAddr,
    version: &str,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut last = String::from("no answer");
    while Instant::now() < deadline {
        if let Some(code) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("the new server exited with {code}"));
        }
        match health::probe(addr, Duration::from_secs(2)) {
            Ok(h) if h.pid == Some(child.id()) && h.version == version => return Ok(()),
            Ok(h) => last = format!("answered by version {} (pid {:?})", h.version, h.pid),
            Err(e) => last = e,
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    stop_child(child);
    Err(format!(
        "the new server did not pass its health check within {}s ({last})",
        timeout.as_secs()
    ))
}

/// Wait until health on `addr` reports `version` (from a pid other than `not_pid`).
fn wait_for_version(
    addr: SocketAddr,
    version: &str,
    not_pid: Option<u32>,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut last = String::from("no answer");
    while Instant::now() < deadline {
        match health::probe(addr, Duration::from_secs(2)) {
            Ok(h) if h.version == version && (not_pid.is_none() || h.pid != not_pid) => {
                return Ok(());
            }
            Ok(h) => last = format!("answered by version {}", h.version),
            Err(e) => last = e,
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!(
        "wprs {version} did not pass its health check within {}s ({last})",
        timeout.as_secs()
    ))
}

/// Rename the new binary and asset folders in, keeping the old ones.
fn swap_in(layout: &Layout, bundle: &Bundle, journal: &mut Journal) -> Result<(), String> {
    let previous = layout.previous_assets();
    if previous.exists() {
        fs::remove_dir_all(&previous).map_err(|e| format!("{}: {e}", previous.display()))?;
    }
    fs::create_dir_all(&previous).map_err(|e| e.to_string())?;
    journal.save(layout)?;
    for rel in asset_entries(&bundle.assets)? {
        let dest = layout.root.join(&rel);
        let had = dest.exists();
        if had {
            let keep = previous.join(&rel);
            if let Some(parent) = keep.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::rename(&dest, &keep).map_err(|e| format!("{}: {e}", dest.display()))?;
        }
        journal.swapped.push((rel.clone(), had));
        journal.save(layout)?;
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::rename(bundle.assets.join(&rel), &dest)
            .map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    // The binary last: copy the running one aside, then one atomic rename.
    fs::copy(&layout.binary, layout.previous_binary())
        .map_err(|e| format!("keeping {}: {e}", layout.previous_binary().display()))?;
    let staged = layout.staged_binary();
    fs::copy(&bundle.binary, &staged).map_err(|e| format!("{}: {e}", staged.display()))?;
    archive::set_mode(&staged, 0o755)?;
    fs::rename(&staged, &layout.binary).map_err(|e| format!("{}: {e}", layout.binary.display()))?;
    journal.save(layout)
}

/// The folders a bundle replaces: each top-level asset entry, and each
/// theme and plugin folder under wp-content (never uploads, languages,
/// the database or other plugins).
fn asset_entries(assets: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let list = |dir: &Path| -> Result<Vec<String>, String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        Ok(names)
    };
    for name in list(assets)? {
        if name == "wp-content" {
            for kind in ["themes", "plugins"] {
                let dir = assets.join("wp-content").join(kind);
                if dir.is_dir() {
                    for slug in list(&dir)? {
                        if dir.join(&slug).is_dir() {
                            out.push(PathBuf::from("wp-content").join(kind).join(slug));
                        }
                    }
                }
            }
        } else if name != "wprs.toml" && !name.starts_with('.') {
            out.push(PathBuf::from(name));
        }
    }
    Ok(out)
}

/// Put the files a journal replaced back.
fn restore_files(layout: &Layout, journal: &Journal) -> Result<(), String> {
    if journal.binary != layout.binary || journal.previous_binary != layout.previous_binary() {
        return Err("journal binary paths do not match installation layout".into());
    }
    for (rel, _) in &journal.swapped {
        if rel.is_absolute()
            || rel.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(format!("journal contains unsafe path: {}", rel.display()));
        }
    }
    let previous_binary = &journal.previous_binary;
    let mut errors = Vec::new();
    if previous_binary.is_file() {
        let staged = layout.staged_binary();
        let result = fs::copy(previous_binary, &staged)
            .map_err(|e| e.to_string())
            .and_then(|_| archive::set_mode(&staged, 0o755))
            .and_then(|_| fs::rename(&staged, &journal.binary).map_err(|e| e.to_string()));
        if let Err(e) = result {
            errors.push(format!("{}: {e}", journal.binary.display()));
        }
    }
    let trash = layout.trash().join(crate::now().to_string());
    for (rel, had) in journal.swapped.iter().rev() {
        let dest = layout.root.join(rel);
        if dest.exists() {
            let gone = trash.join(rel);
            if let Some(parent) = gone.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Err(e) = fs::rename(&dest, &gone) {
                errors.push(format!("{}: {e}", dest.display()));
                continue;
            }
        }
        if *had {
            let keep = layout.previous_assets().join(rel);
            if let Err(e) = fs::rename(&keep, &dest) {
                errors.push(format!("{}: {e}", dest.display()));
            }
        }
    }
    let _ = fs::remove_dir_all(layout.trash());
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

pub struct RollbackOptions {
    pub layout: Layout,
    pub config: PathBuf,
    pub serve: Option<ServeArgs>,
    pub restart: Restart,
    pub health_timeout: Duration,
    /// Also restore the pre-update database backup.
    pub restore_database: bool,
    pub echo: bool,
}

/// `wprs update rollback`: go back to the version before the last update.
/// The only path that installs a lower version.
pub fn rollback(opts: &RollbackOptions, host: &mut dyn Host) -> Result<Journal, String> {
    let layout = &opts.layout;
    fs::create_dir_all(&layout.work).map_err(|e| e.to_string())?;
    let _lock = Lock::acquire(&layout.work)?;
    let mut journal = Journal::read(layout).ok_or("there is no completed update to roll back")?;
    if journal.completed_at == 0 || journal.rolled_back {
        return Err("there is no completed update to roll back".into());
    }
    if !journal.previous_binary.is_file() {
        return Err(format!(
            "{} is missing; nothing to roll back to",
            journal.previous_binary.display()
        ));
    }
    let db_now = host.db_version()?;
    let need_restore = db_now != journal.db_version_before;
    if (need_restore || opts.restore_database)
        && journal.backup.as_ref().is_none_or(|b| !b.exists())
    {
        return Err(format!(
            "the database schema changed in wprs {} and its pre-update backup is missing",
            journal.to
        ));
    }
    let mut status = StatusFile::new(&layout.work, &journal.to, &journal.from, "rollback");
    status.echo = opts.echo;
    status.step(format!("Rolling back to wprs {}…", journal.from));
    let install = Options {
        layout: layout.clone(),
        config: opts.config.clone(),
        serve: opts.serve.clone(),
        restart: opts.restart.clone(),
        feed_url: String::new(),
        channel: String::new(),
        keys: Vec::new(),
        current: Version::parse(&journal.to).ok_or("journal version")?,
        target: String::new(),
        requested: None,
        health_timeout: opts.health_timeout,
        skip_backup: true,
        trigger: "rollback".into(),
        echo: opts.echo,
    };
    let schema = need_restore || opts.restore_database;
    if schema {
        maintenance(layout, true)?;
    }
    let result = (|| -> Result<(), String> {
        restore_files(layout, &journal)?;
        if schema {
            let backup = journal.backup.clone().ok_or("no backup")?;
            status.step(format!("Restoring the database from {}…", backup.display()));
            host.restore_database(&backup)?;
        }
        let mut spawned = None;
        restart_with(
            &install,
            &install.restart,
            &journal.from,
            &mut spawned,
            &mut status,
        )
    })();
    let _ = maintenance(layout, false);
    match result {
        Ok(()) => {
            journal.rolled_back = true;
            journal.save(layout)?;
            status.step(format!("Rolled back to wprs {}.", journal.from));
            status.finish(State::Done, None);
            Ok(journal)
        }
        Err(e) => {
            status.finish(State::Failed, Some(e.clone()));
            Err(e)
        }
    }
}

/// WP_Upgrader::maintenance_mode(): `<?php $upgrading = time(); ?>`.
pub fn maintenance(layout: &Layout, on: bool) -> Result<(), String> {
    let file = layout.maintenance();
    if on {
        fs::write(&file, format!("<?php $upgrading = {}; ?>", crate::now()))
            .map_err(|e| format!("{}: {e}", file.display()))
    } else {
        match fs::remove_file(&file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }
}

/// One update at a time per install.
struct Lock(PathBuf);

impl Lock {
    fn acquire(work: &Path) -> Result<Self, String> {
        let path = work.join("lock");
        let pid = std::process::id();
        let tmp = work.join(format!(".lock.{pid}.tmp"));
        // Populate temp file with PID first, then atomically hard-link to `lock`
        // so concurrent updaters never observe an empty (0-byte) lock file.
        {
            use std::io::Write as _;
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp)
                .map_err(|e| format!("create lock temp file: {e}"))?;
            let _ = write!(f, "{pid}");
            let _ = f.sync_all();
        }
        let mut acquired = false;
        for _ in 0..2 {
            match fs::hard_link(&tmp, &path) {
                Ok(()) => {
                    acquired = true;
                    break;
                }
                Err(_) => {
                    let holder = fs::read_to_string(&path)
                        .ok()
                        .and_then(|s| s.trim().parse::<u32>().ok());
                    if holder.is_some_and(process_alive) {
                        let _ = fs::remove_file(&tmp);
                        return Err("another update is already running".into());
                    }
                    let _ = fs::remove_file(&path);
                }
            }
        }
        let _ = fs::remove_file(&tmp);
        if acquired {
            Ok(Self(path))
        } else {
            Err("could not take the update lock".into())
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn run_capture(binary: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("running {}: {e}", binary.display()))?;
    if !out.status.success() {
        return Err(format!(
            "`{} {}` failed ({}): {}",
            binary.display(),
            args.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn free_loopback() -> Result<SocketAddr, String> {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map_err(|e| e.to_string())
}

fn stop_child(child: &mut Child) {
    let _ = signal(child.id(), "TERM");
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// SIGTERM a process and wait for it to go.
fn stop_process(pid: u32, timeout: Duration) {
    if !signal(pid, "TERM") {
        return;
    }
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline && process_alive(pid) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Send a signal with kill(1) (no unsafe code in wprs).
pub fn signal(pid: u32, name: &str) -> bool {
    if pid == 0 {
        return false;
    }
    Command::new("kill")
        .arg(format!("-{name}"))
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether `pid` is running (an exited process not yet reaped by its
/// parent counts as gone).
pub fn process_alive(pid: u32) -> bool {
    if !signal(pid, "0") {
        return false;
    }
    match Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .stderr(Stdio::null())
        .output()
    {
        Ok(out) => !String::from_utf8_lossy(&out.stdout).trim().starts_with('Z'),
        Err(_) => true,
    }
}
