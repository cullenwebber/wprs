//! The runtime side of wprs's updater (ADR 0020): `wprs update`, the
//! HTTP client, database and stored state behind
//! [`wprs_update::install::Host`], the daily check and automatic updates in
//! the in-process scheduler, and what the Updates screen reads.
//!
//! Everything here is inert unless an update feed applies
//! ([`wprs_update::settings::UpdatesConfig::feed_url`]): official release
//! builds use wprs's own feed by default, other builds only a feed set in
//! wprs.toml. Inert, the Updates screen renders exactly as before.

use crate::Ctx;
use crate::config;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use wprs_php::Value;
use wprs_update::feed::Feed;
use wprs_update::install::{self, Host, Layout, Restart, ServeArgs};
use wprs_update::settings::{ManagedReason, UpdatesConfig};
use wprs_update::status::{self, State, Status};
use wprs_update::version::Version;
use wprs_update::{VERSION, policy};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Site transient caching the last check (the `update_core` of wprs).
pub const TRANSIENT: &str = "wprs_update_core";
/// Site option: generation time of the newest feed accepted (replay protection).
const SEEN_OPTION: &str = "wprs_update_feed_seen";
/// How often the scheduler checks, as WordPress's twice-daily core check
/// but daily (the brief); a failed check retries after an hour.
const CHECK_INTERVAL: i64 = 86_400;
const RETRY_INTERVAL: i64 = 3_600;

/// The updater as this server process sees it, set once by `wprs serve`.
pub struct Runtime {
    pub config: UpdatesConfig,
    pub config_path: PathBuf,
    pub root: PathBuf,
    pub binary: PathBuf,
    pub feed_url: String,
    /// Why this install cannot replace itself (None: self mode).
    pub managed: Option<ManagedReason>,
    pub multisite: bool,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// The active updater, or None when no feed applies.
pub fn runtime() -> Option<&'static Runtime> {
    RUNTIME.get()
}

impl Runtime {
    pub fn work(&self) -> PathBuf {
        install::work_dir(&self.root)
    }
}

/// What the last check found, stored in the [`TRANSIENT`].
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Checked {
    pub last_checked: i64,
    /// The version running when the check ran.
    pub version_checked: String,
    #[serde(default)]
    pub offer: Option<Offer>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub version: String,
    pub notes_url: String,
    #[serde(default)]
    pub security: bool,
    /// The release can be installed automatically under `[updates] auto`.
    #[serde(default)]
    pub automatic: bool,
}

/// At `wprs serve` start: resolve the updater and record how this server
/// was started (for the restart after an update).
pub fn on_serve(
    config: &config::Config,
    config_path: &Path,
    listen: std::net::SocketAddr,
    workers: u16,
    root: &Path,
    pid_file: Option<&Path>,
) {
    let Some(feed_url) = config.updates.feed_url() else {
        return;
    };
    let binary = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .unwrap_or_else(|_| PathBuf::from("wprs"));
    let absolute = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let root = absolute(root);
    let managed = wprs_update::settings::resolve_mode(
        &config.updates,
        &binary,
        &root,
        wprs_update::RELEASE_BUILD,
    )
    .err();
    let runtime = Runtime {
        config: config.updates.clone(),
        config_path: absolute(config_path),
        root: root.clone(),
        binary: binary.clone(),
        feed_url,
        managed,
        multisite: config.multisite_config().enabled,
    };
    if runtime.managed.is_none() {
        let serve = ServeArgs {
            config: runtime.config_path.clone(),
            listen,
            workers,
            root,
            pid_file: pid_file.map(absolute),
            pid: std::process::id(),
            binary,
            version: VERSION.into(),
            supervisor: std::env::var_os("INVOCATION_ID").map(|_| "systemd".to_string()),
        };
        if let Err(error) = serve.write(&runtime.work()) {
            tracing::warn!(%error, "Could not record serve arguments for updates");
        }
    }
    let _ = RUNTIME.set(runtime);
}

/// The cached check for the Updates screen and menu, None when inert or
/// when the stored check was made by another version.
pub fn checked(ctx: &mut Ctx) -> Option<Checked> {
    runtime()?;
    let stored = wprs_options::site_transients::get(ctx, TRANSIENT).ok()?;
    let Value::String(bytes) = stored else {
        return None;
    };
    let checked: Checked = serde_json::from_slice(&bytes).ok()?;
    (checked.version_checked == VERSION).then_some(checked)
}

/// The release offered now, if any.
pub fn offer(ctx: &mut Ctx) -> Option<Offer> {
    checked(ctx)?.offer
}

/// The outcome of the last update run, for the admin notice.
pub fn last_run() -> Option<Status> {
    status::read(&runtime()?.work())
}

pub fn dismiss_last_run() {
    if let Some(rt) = runtime() {
        status::dismiss(&rt.work());
    }
}

/// Whether an update process is running now.
pub fn running() -> bool {
    runtime().is_some_and(|rt| {
        std::fs::read_to_string(rt.work().join("lock"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .is_some_and(install::process_alive)
    })
}

/// "Check again" and the scheduled check: fetch, verify, cache.
pub fn check_now(ctx: &mut Ctx) -> Checked {
    let Some(rt) = runtime() else {
        return Checked::default();
    };
    let now = wprs_update::now();
    let mut host = CtxHost { ctx };
    let result = install::check(
        &mut host,
        &rt.feed_url,
        rt.config.channel.as_str(),
        &wprs_update::keys::trusted_keys(),
    );
    let current = Version::parse(VERSION);
    let auto = crate::admin::wprs_update::effective_auto(host.ctx);
    let checked = match (result, current) {
        (Ok(feed), Some(current)) => Checked {
            last_checked: now,
            version_checked: VERSION.into(),
            offer: policy::newest(&feed, &current, wprs_update::TARGET).map(|r| Offer {
                version: r.version.clone(),
                notes_url: r.notes_url.clone(),
                security: r.security,
                automatic: policy::automatic(&feed, &current, wprs_update::TARGET, auto)
                    .is_some_and(|a| a.version == r.version),
            }),
            error: None,
        },
        (Ok(_), None) => Checked {
            last_checked: now,
            version_checked: VERSION.into(),
            offer: None,
            error: Some(format!(
                "this build's version {VERSION:?} is not a release version"
            )),
        },
        (Err(error), _) => {
            tracing::warn!(%error, feed = %rt.feed_url, "wprs update check failed");
            Checked {
                last_checked: now,
                version_checked: VERSION.into(),
                offer: None,
                error: Some(error),
            }
        }
    };
    let json = serde_json::to_vec(&checked).unwrap_or_default();
    if let Err(error) = wprs_options::site_transients::set(
        &mut *host.ctx,
        TRANSIENT,
        Value::String(json),
        &Value::Int(0),
    ) {
        tracing::warn!(%error, "Could not store the update check");
    }
    checked
}

/// The scheduler's daily check, then an automatic update when allowed.
pub fn scheduled(ctx: &mut Ctx) {
    let Some(rt) = runtime() else {
        return;
    };
    let now = wprs_update::now();
    let due = match checked(ctx) {
        Some(c) if c.error.is_some() => now - c.last_checked >= RETRY_INTERVAL,
        Some(c) => now - c.last_checked >= CHECK_INTERVAL,
        None => true,
    };
    if !due {
        return;
    }
    let checked = check_now(ctx);
    let Some(offer) = checked.offer.filter(|o| o.automatic) else {
        return;
    };
    if rt.managed.is_some() || running() {
        return;
    }
    // Do not retry a release whose automatic update already failed.
    if let Some(last) = last_run()
        && last.to == offer.version
        && matches!(last.state, State::Failed | State::RolledBack)
    {
        return;
    }
    tracing::info!(version = %offer.version, "Starting automatic wprs update");
    if let Err(error) = spawn_install(&offer.version, "automatic") {
        tracing::warn!(%error, "Could not start the automatic update");
    }
}

/// Whether a managed/container deploy hook is configured (via `[updates] deploy_hook`
/// or `WPRS_UPDATE_DEPLOY_HOOK`).
pub fn has_deploy_hook() -> bool {
    runtime().is_some_and(|rt| rt.config.effective_deploy_hook().is_some())
}

/// Trigger the configured deploy hook (Vercel Deploy Hook, GitHub Actions
/// `workflow_dispatch` for Cloudflare Containers, or any custom webhook)
/// to roll out `target_version` in managed/container deployments.
pub fn trigger_deploy_hook(
    ctx: &mut Ctx,
    target_version: &str,
) -> std::result::Result<String, String> {
    let rt = runtime().ok_or("updates are not configured")?;
    let url = rt
        .config
        .effective_deploy_hook()
        .ok_or("no deploy_hook configured")?;
    if url.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return Err("deploy_hook contains invalid control characters".into());
    }
    let is_loopback = wprs_update::feed::is_loopback_http(&url);
    if !url.starts_with("https://") && !is_loopback {
        return Err("deploy_hook must use https://".into());
    }
    let host = extract_url_host(&url).ok_or("deploy_hook has no valid host")?;
    if host == "wordpress.org"
        || host.ends_with(".wordpress.org")
        || host == "w.org"
        || host.ends_with(".w.org")
    {
        return Err("deploy_hook cannot target wordpress.org".into());
    }

    let is_github_dispatch =
        host == "api.github.com" && url.to_ascii_lowercase().contains("/dispatches");
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    if let Some(token) = rt.config.effective_deploy_hook_token() {
        if token.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
            return Err("deploy_hook_token contains invalid control characters".into());
        }
        headers.push(("Authorization".to_string(), format!("Bearer {token}")));
    } else if is_github_dispatch {
        return Err(
            "GitHub Actions workflow_dispatch requires deploy_hook_token (or WPRS_UPDATE_DEPLOY_HOOK_TOKEN)"
                .into(),
        );
    }
    if is_github_dispatch {
        headers.push((
            "Accept".to_string(),
            "application/vnd.github+json".to_string(),
        ));
        headers.push(("X-GitHub-Api-Version".to_string(), "2022-11-28".to_string()));
    }

    let payload = if is_github_dispatch {
        serde_json::json!({
            "ref": rt.config.effective_deploy_hook_ref(),
        })
    } else {
        serde_json::json!({
            "event": "wprs_update",
            "from": VERSION,
            "to": target_version,
        })
    };
    let body = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let args = wprs_http_client::RequestArgs {
        timeout: Some(30.0),
        redirection: Some(3),
        user_agent: Some(format!("wprs/{VERSION}; {}", wprs_update::TARGET)),
        reject_unsafe_urls: Some(!is_loopback),
        headers,
        body: Some(body),
        ..wprs_http_client::RequestArgs::default()
    };
    let response = wprs_http_client::wp_remote_post(ctx, &url, args).map_err(|e| e.to_string())?;
    let code = wprs_http_client::wp_remote_retrieve_response_code(&response);
    if !(200..300).contains(&code) {
        let preview = String::from_utf8_lossy(&response.body);
        let snippet: String = preview.chars().take(200).collect();
        return Err(format!("deploy hook answered HTTP {code}: {snippet}"));
    }
    tracing::info!(
        from = VERSION,
        to = target_version,
        status = code,
        "Triggered managed deploy hook for wprs update"
    );
    Ok(if is_github_dispatch {
        format!("Triggered GitHub Actions workflow to deploy WPRS {target_version} (HTTP {code}).")
    } else {
        format!("Triggered deploy hook to roll out WPRS {target_version} (HTTP {code}).")
    })
}

fn extract_url_host(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        host_port.trim_start_matches('[').split(']').next()?
    } else {
        host_port.split(':').next()?
    }
    .to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// Start `wprs update install` in its own process (the Updates screen's
/// "Update now" and automatic updates). It outlives this server.
pub fn spawn_install(version: &str, trigger: &str) -> std::result::Result<u32, String> {
    let rt = runtime().ok_or("updates are not configured")?;
    if let Some(reason) = &rt.managed {
        return Err(reason.describe().into());
    }
    if running() {
        return Err("an update is already running".into());
    }
    let work = rt.work();
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    // Clear the previous outcome so the progress page starts fresh.
    let _ = std::fs::remove_file(status::path(&work));
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(work.join("update.log"))
        .map_err(|e| e.to_string())?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(&rt.binary);
    cmd.args(["update", "install", "--config"])
        .arg(&rt.config_path)
        .arg("--root")
        .arg(&rt.root)
        .args(["--version", version, "--trigger", trigger])
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(err));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    Ok(child.id())
}

/// [`Host`] over a request context: wprs's HTTP client and options.
struct CtxHost<'a> {
    ctx: &'a mut Ctx,
}

fn fetch(ctx: &mut Ctx, url: &str, limit: usize) -> std::result::Result<Vec<u8>, String> {
    let args = wprs_http_client::RequestArgs {
        timeout: Some(300.0),
        redirection: Some(5),
        user_agent: Some(format!("wprs/{VERSION}; {}", wprs_update::TARGET)),
        limit_response_size: Some(limit),
        // Enforce safe-HTTP SSRF checks on all public HTTPS URLs while still
        // permitting explicit loopback HTTP feeds used for local testing.
        reject_unsafe_urls: Some(!wprs_update::feed::is_loopback_http(url)),
        ..wprs_http_client::RequestArgs::default()
    };
    let response = wprs_http_client::wp_remote_get(ctx, url, args).map_err(|e| e.to_string())?;
    let code = wprs_http_client::wp_remote_retrieve_response_code(&response);
    if code != 200 {
        return Err(format!("{url} answered HTTP {code}"));
    }
    Ok(response.body)
}

fn seen_feed(ctx: &mut Ctx) -> i64 {
    match wprs_options::site::get(ctx, SEEN_OPTION, Value::Int(0)) {
        Ok(v) => v.to_int(),
        Err(_) => 0,
    }
}

fn remember_feed(ctx: &mut Ctx, feed: &Feed) {
    if feed.generated_at > seen_feed(ctx) {
        let _ = wprs_options::site::update(ctx, SEEN_OPTION, Value::Int(feed.generated_at));
    }
}

impl Host for CtxHost<'_> {
    fn fetch(&mut self, url: &str, limit: usize) -> std::result::Result<Vec<u8>, String> {
        fetch(self.ctx, url, limit)
    }
    fn seen_feed(&mut self) -> i64 {
        seen_feed(self.ctx)
    }
    fn remember_feed(&mut self, feed: &Feed) {
        remember_feed(self.ctx, feed);
    }
    fn db_version(&mut self) -> std::result::Result<u32, String> {
        Err("not available in a request".into())
    }
    fn backup_database(&mut self, _: &str) -> std::result::Result<Option<PathBuf>, String> {
        Err("not available in a request".into())
    }
    fn restore_database(&mut self, _: &Path) -> std::result::Result<(), String> {
        Err("not available in a request".into())
    }
}

/// [`Host`] for `wprs update`: its own context and database handle.
struct CliHost {
    ctx: Ctx,
    config: config::Config,
    config_path: PathBuf,
    root: PathBuf,
}

impl CliHost {
    fn open(config_path: &Path, root: &Path) -> Result<Self> {
        let config = config::Config::read(config_path)?;
        let database = Arc::new(wprs_db::Database::open_for_upgrade(&config.database)?);
        let connection = database.connection()?;
        let mut ctx = Ctx::new("UPDATE", Arc::clone(&database), connection);
        ctx.secrets = Arc::new(config.secrets());
        Ok(Self {
            ctx,
            config,
            config_path: config_path.to_path_buf(),
            root: root.to_path_buf(),
        })
    }

    /// `wprs wp db export|import <file>` with this binary (mysqldump/mysql).
    fn wp_db(&self, verb: &str, file: &Path) -> std::result::Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let out = Command::new(exe)
            .arg("wp")
            .arg(format!("--config={}", self.config_path.display()))
            .arg(format!("--path={}", self.root.display()))
            .args(["db", verb])
            .arg(file)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "wp db {verb}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
}

impl Host for CliHost {
    fn fetch(&mut self, url: &str, limit: usize) -> std::result::Result<Vec<u8>, String> {
        fetch(&mut self.ctx, url, limit)
    }
    fn seen_feed(&mut self) -> i64 {
        seen_feed(&mut self.ctx)
    }
    fn remember_feed(&mut self, feed: &Feed) {
        remember_feed(&mut self.ctx, feed);
    }
    fn db_version(&mut self) -> std::result::Result<u32, String> {
        wprs_db::Database::open_for_upgrade(&self.config.database)
            .and_then(|db| db.wprs_db_version())
            .map_err(|e| e.to_string())
    }
    fn backup_database(&mut self, label: &str) -> std::result::Result<Option<PathBuf>, String> {
        if let Some(path) = wprs_db::upgrade::backup_sqlite(&self.config.database, label)? {
            return Ok(Some(path));
        }
        match self.config.database.resolved_driver() {
            Ok(wprs_db::DatabaseDriver::MySql) => {
                let dir = install::work_dir(&self.root).join("backups");
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let file = dir.join(format!("{label}-{}.sql", wprs_update::now()));
                self.wp_db("export", &file)?;
                Ok(Some(file))
            }
            _ => Ok(None),
        }
    }
    fn restore_database(&mut self, backup: &Path) -> std::result::Result<(), String> {
        if wprs_db::upgrade::restore_sqlite(&self.config.database, backup)? {
            return Ok(());
        }
        self.wp_db("import", backup)
    }
}

/// `wprs update …` (ADR 0020).
#[derive(clap::Subcommand)]
pub enum UpdateCommand {
    /// Check the update feed and show the newest release.
    Check {
        #[arg(long, default_value = "wprs.toml")]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    /// Download, verify and install a release, then restart wprs.
    Install {
        #[arg(long, default_value = "wprs.toml")]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Install this version instead of the newest (never a lower one).
        #[arg(long)]
        version: Option<String>,
        /// Do not back up the database first (you made your own backup).
        #[arg(long)]
        skip_backup: bool,
        /// The binary to replace (default: the running server's, else this one).
        #[arg(long)]
        binary: Option<PathBuf>,
        #[arg(long, default_value = "cli", hide = true)]
        trigger: String,
    },
    /// Go back to the version before the last update.
    Rollback {
        #[arg(long, default_value = "wprs.toml")]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Also restore the database backup taken before the update.
        #[arg(long)]
        restore_database: bool,
    },
    /// Print this binary's version (used to check a downloaded binary).
    Version,
    /// Run pending wprs_db_version migrations.
    Migrate {
        #[arg(long, default_value = "wprs.toml")]
        config: PathBuf,
    },
}

pub fn cli(command: UpdateCommand) -> Result<()> {
    match command {
        UpdateCommand::Version => {
            println!("{VERSION}");
            Ok(())
        }
        UpdateCommand::Migrate { config } => {
            let config = config::Config::read(&config)?;
            let database = wprs_db::Database::open_for_upgrade(&config.database)?;
            let (from, to) = database.migrate()?;
            if from != to {
                println!("Migrated the database from wprs_db_version {from} to {to}.");
            }
            Ok(())
        }
        UpdateCommand::Check { config, root } => {
            let mut host = CliHost::open(&config, &root)?;
            let updates = host.config.updates.clone();
            let feed_url = updates
                .feed_url()
                .ok_or("update checks are off ([updates] feed)")?;
            let feed = install::check(
                &mut host,
                &feed_url,
                updates.channel.as_str(),
                &wprs_update::keys::trusted_keys(),
            )?;
            let current = Version::parse(VERSION).ok_or("this build has no release version")?;
            let offer = policy::newest(&feed, &current, wprs_update::TARGET).map(|r| Offer {
                version: r.version.clone(),
                notes_url: r.notes_url.clone(),
                security: r.security,
                automatic: policy::automatic(&feed, &current, wprs_update::TARGET, updates.auto)
                    .is_some_and(|a| a.version == r.version),
            });
            let checked = Checked {
                last_checked: wprs_update::now(),
                version_checked: VERSION.into(),
                offer: offer.clone(),
                error: None,
            };
            if let Ok(json) = serde_json::to_vec(&checked) {
                let _ = wprs_options::site_transients::set(
                    &mut host.ctx,
                    TRANSIENT,
                    Value::String(json),
                    &Value::Int(0),
                );
            }
            println!("Current version: {VERSION} ({})", wprs_update::TARGET);
            match offer {
                Some(r) => {
                    println!("wprs {} is available: {}", r.version, r.notes_url);
                    if r.automatic {
                        println!("It will be installed automatically.");
                    }
                }
                None => println!("You have the latest version of wprs."),
            }
            Ok(())
        }
        UpdateCommand::Install {
            config,
            root,
            version,
            skip_backup,
            binary,
            trigger,
        } => {
            let mut host = CliHost::open(&config, &root)?;
            let updates = host.config.updates.clone();
            let feed_url = updates
                .feed_url()
                .ok_or("update checks are off ([updates] feed)")?;
            let root = std::path::absolute(&root)?;
            let work = install::work_dir(&root);
            let serve = ServeArgs::read(&work);
            let binary = match binary {
                Some(b) => b,
                None => match &serve {
                    Some(s) => s.binary.clone(),
                    None => std::env::current_exe()?.canonicalize()?,
                },
            };
            if let Err(reason) = wprs_update::settings::resolve_mode(
                &updates,
                &binary,
                &root,
                wprs_update::RELEASE_BUILD,
            ) {
                return Err(format!(
                    "this install is managed: {}; updates come from where wprs was installed",
                    reason.describe()
                )
                .into());
            }
            let restart = Restart::detect(serve.as_ref());
            let opts = install::Options {
                layout: Layout::new(binary, root),
                config: std::path::absolute(&config)?,
                serve,
                restart,
                feed_url,
                channel: updates.channel.as_str().into(),
                keys: wprs_update::keys::trusted_keys(),
                current: Version::parse(VERSION).ok_or("this build has no release version")?,
                target: wprs_update::TARGET.into(),
                requested: version,
                health_timeout: updates.health_timeout(),
                skip_backup,
                trigger,
                echo: true,
            };
            let journal = install::install(&opts, &mut host)?;
            println!("wprs {} is installed (was {}).", journal.to, journal.from);
            Ok(())
        }
        UpdateCommand::Rollback {
            config,
            root,
            restore_database,
        } => {
            let mut host = CliHost::open(&config, &root)?;
            let updates = host.config.updates.clone();
            let root = std::path::absolute(&root)?;
            let work = install::work_dir(&root);
            let serve = ServeArgs::read(&work);
            let layout = match install::Journal::read(&Layout::new(PathBuf::new(), root.clone())) {
                Some(j) => Layout::new(j.binary, root),
                None => return Err("there is no completed update to roll back".into()),
            };
            let opts = install::RollbackOptions {
                layout,
                config: std::path::absolute(&config)?,
                restart: Restart::detect(serve.as_ref()),
                serve,
                health_timeout: updates.health_timeout(),
                restore_database,
                echo: true,
            };
            let journal = install::rollback(&opts, &mut host)?;
            println!("Rolled back to wprs {}.", journal.from);
            Ok(())
        }
    }
}

/// The current status file as JSON, for the progress page.
pub fn status_json() -> Vec<u8> {
    let status = last_run();
    let health = serde_json::json!({
        "running": running(),
        "version": VERSION,
        "status": status,
    });
    serde_json::to_vec(&health).unwrap_or_default()
}

/// Whether `state` ended an update.
pub fn finished(state: State) -> bool {
    !matches!(state, State::Running)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Harness {
        #[command(subcommand)]
        cmd: UpdateCommand,
    }

    #[test]
    fn parses_update_cli_subcommands() {
        let check = Harness::try_parse_from(["update", "check", "--config", "/tmp/wprs.toml"])
            .expect("parse check");
        assert!(matches!(check.cmd, UpdateCommand::Check { .. }));

        let install = Harness::try_parse_from([
            "update",
            "install",
            "--version",
            "1.0.2",
            "--skip-backup",
            "--root",
            "/srv/wprs",
        ])
        .expect("parse install");
        match install.cmd {
            UpdateCommand::Install {
                version,
                skip_backup,
                root,
                ..
            } => {
                assert_eq!(version.as_deref(), Some("1.0.2"));
                assert!(skip_backup);
                assert_eq!(root, PathBuf::from("/srv/wprs"));
            }
            _ => panic!("expected Install"),
        }

        let rollback = Harness::try_parse_from(["update", "rollback", "--restore-database"])
            .expect("rollback");
        match rollback.cmd {
            UpdateCommand::Rollback {
                restore_database, ..
            } => assert!(restore_database),
            _ => panic!("expected Rollback"),
        }

        assert!(matches!(
            Harness::try_parse_from(["update", "version"])
                .expect("version")
                .cmd,
            UpdateCommand::Version
        ));
        assert!(matches!(
            Harness::try_parse_from(["update", "migrate"])
                .expect("migrate")
                .cmd,
            UpdateCommand::Migrate { .. }
        ));
    }
}
