//! Isolated temporary WPRS site lifecycle: temp site root, `wprs.toml`
//! generation, `wprs install`, `wprs wp`, `wprs serve` startup/restart/cleanup,
//! SQLite inspection, and mail log reading.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::Value;
use tempfile::TempDir;

use crate::E2eResult;
use crate::client::HttpClient;

pub const ADMIN_USER: &str = "admin";
pub const ADMIN_PASS: &str = "E2eAdminPass123!";
pub const ADMIN_EMAIL: &str = "admin@e2e.test";

/// Configuration options for spawning an isolated [`WprsSite`].
#[derive(Debug, Clone)]
pub struct SiteOptions {
    pub title: String,
    pub multisite: bool,
    pub pretty_permalinks: bool,
    pub shared_cache: bool,
    pub page_cache: bool,
    pub disallow_file_mods: bool,
    pub extra_wp_constants: BTreeMap<String, String>,
    pub update_feed: Option<String>,
    pub update_mode: Option<String>,
    pub deploy_hook: Option<String>,
    pub deploy_hook_token: Option<String>,
    pub extra_env: BTreeMap<String, String>,
    pub workers: usize,
}

impl Default for SiteOptions {
    fn default() -> Self {
        let mut extra_env = BTreeMap::new();
        // Enable Application Passwords over loopback HTTP by default.
        extra_env.insert("WP_ENVIRONMENT_TYPE".to_string(), "local".to_string());
        Self {
            title: "WPRS E2E Site".to_string(),
            multisite: false,
            pretty_permalinks: true,
            shared_cache: false,
            page_cache: false,
            disallow_file_mods: false,
            extra_wp_constants: BTreeMap::new(),
            update_feed: None,
            update_mode: None,
            deploy_hook: None,
            deploy_hook_token: None,
            extra_env,
            workers: 2,
        }
    }
}

/// A live, isolated WPRS server backed by a temporary SQLite site root.
pub struct WprsSite {
    pub dir: TempDir,
    pub binary: PathBuf,
    pub port: u16,
    pub options: SiteOptions,
    child: Option<Child>,
}

impl WprsSite {
    /// Install and boot a fresh isolated WPRS site with default options.
    pub async fn start() -> E2eResult<Self> {
        Self::start_with(SiteOptions::default()).await
    }

    /// Install and boot a fresh isolated WPRS site with custom options.
    pub async fn start_with(options: SiteOptions) -> E2eResult<Self> {
        let binary = locate_wprs_binary()?;
        let repo_root = locate_repo_root()?;
        let dir = tempfile::Builder::new()
            .prefix("wprs-e2e-")
            .tempdir()
            .map_err(|e| format!("failed to create tempdir: {e}"))?;

        prepare_site_root(dir.path(), &repo_root)?;

        let port = pick_free_port()?;
        let mut site = Self {
            dir,
            binary,
            port,
            options,
            child: None,
        };
        site.write_config()?;
        site.run_install()?;
        if site.options.pretty_permalinks {
            site.wp(&["option", "update", "permalink_structure", "/%postname%/"])?;
            site.wp(&["rewrite", "flush"])?;
        }
        site.spawn_server().await?;
        Ok(site)
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn config_path(&self) -> PathBuf {
        self.dir.path().join("wprs.toml")
    }

    pub fn db_path(&self) -> PathBuf {
        self.dir.path().join("site.sqlite")
    }

    pub fn mail_log_path(&self) -> PathBuf {
        self.dir.path().join("mail.jsonl")
    }

    pub fn serve_log_path(&self) -> PathBuf {
        self.dir.path().join("serve.log")
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Build a fresh anonymous [`HttpClient`] bound to this site.
    pub fn client(&self) -> HttpClient {
        HttpClient::new("127.0.0.1", self.port)
    }

    /// Build an authenticated admin [`HttpClient`].
    pub async fn admin_client(&self) -> E2eResult<HttpClient> {
        let mut c = self.client();
        c.login(ADMIN_USER, ADMIN_PASS).await?;
        Ok(c)
    }

    /// Execute `wprs wp --config <cfg> --path <root> <args...>`.
    pub fn wp(&self, args: &[&str]) -> E2eResult<String> {
        let mut cmd = Command::new(&self.binary);
        cmd.arg("wp")
            .arg("--config")
            .arg(self.config_path())
            .args(args)
            .current_dir(self.root());
        for (k, v) in &self.options.extra_env {
            cmd.env(k, v);
        }
        let out = cmd
            .output()
            .map_err(|e| format!("failed to run `wprs wp {}`: {e}", args.join(" ")))?;
        if !out.status.success() {
            return Err(format!(
                "`wprs wp {}` failed (exit {:?}):\nstdout: {}\nstderr: {}",
                args.join(" "),
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Stop the running `wprs serve` process.
    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Stop and start a fresh `wprs serve` process against the same DB & site root.
    pub async fn restart(&mut self) -> E2eResult<()> {
        self.stop();
        self.spawn_server().await
    }

    /// Update options, rewrite `wprs.toml`, and restart the server.
    pub async fn reconfigure_and_restart(&mut self) -> E2eResult<()> {
        self.stop();
        self.write_config()?;
        self.spawn_server().await
    }

    /// Execute a SQL statement directly against the site's SQLite database.
    pub fn sqlite_exec(&self, sql: &str) -> E2eResult<()> {
        let conn =
            Connection::open(self.db_path()).map_err(|e| format!("sqlite open failed: {e}"))?;
        conn.execute_batch(sql)
            .map_err(|e| format!("sqlite exec failed for `{sql}`: {e}"))?;
        Ok(())
    }

    /// Query a single string value from the site's SQLite database.
    pub fn sqlite_query_string(&self, sql: &str) -> E2eResult<Option<String>> {
        let conn =
            Connection::open(self.db_path()).map_err(|e| format!("sqlite open failed: {e}"))?;
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| format!("sqlite prepare failed: {e}"))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| format!("sqlite query failed: {e}"))?;
        if let Some(row) = rows.next().map_err(|e| format!("sqlite row error: {e}"))? {
            let val: String = row.get(0).map_err(|e| format!("sqlite col error: {e}"))?;
            Ok(Some(val))
        } else {
            Ok(None)
        }
    }

    /// Read all logged emails from `mail.jsonl` as parsed JSON entries.
    pub fn read_mail_log(&self) -> E2eResult<Vec<Value>> {
        let path = self.mail_log_path();
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
        let mut out = Vec::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let val: Value = serde_json::from_str(trimmed)
                .map_err(|e| format!("invalid mail.jsonl line ({e}): {trimmed}"))?;
            out.push(val);
        }
        Ok(out)
    }

    /// Tail of the server's stdout/stderr log for failure diagnostics.
    pub fn server_log_tail(&self) -> String {
        let raw = fs::read_to_string(self.serve_log_path()).unwrap_or_default();
        let lines: Vec<&str> = raw.lines().collect();
        let start = lines.len().saturating_sub(40);
        lines[start..].join("\n")
    }

    fn write_config(&self) -> E2eResult<()> {
        let mut cfg = String::new();
        cfg.push_str("[database]\n");
        cfg.push_str("driver = \"sqlite\"\n");
        cfg.push_str("path = \"site.sqlite\"\n");
        cfg.push_str("prefix = \"wp_\"\n\n");

        cfg.push_str("[cache]\n");
        cfg.push_str(&format!("shared = {}\n", self.options.shared_cache));
        cfg.push_str(&format!("page_cache = {}\n\n", self.options.page_cache));

        cfg.push_str("[server]\n");
        cfg.push_str("compression = true\n\n");

        cfg.push_str("[themes]\n");
        cfg.push_str("installed = [\"twentytwentyone\"]\n\n");

        cfg.push_str("[mail]\n");
        cfg.push_str("transport = \"log\"\n");
        cfg.push_str("log_path = \"mail.jsonl\"\n\n");

        if self.options.update_feed.is_some()
            || self.options.update_mode.is_some()
            || self.options.deploy_hook.is_some()
        {
            cfg.push_str("[updates]\n");
            if let Some(feed) = &self.options.update_feed {
                cfg.push_str(&format!("feed = {:?}\n", feed));
            }
            if let Some(mode) = &self.options.update_mode {
                cfg.push_str(&format!("mode = {:?}\n", mode));
            }
            if let Some(hook) = &self.options.deploy_hook {
                cfg.push_str(&format!("deploy_hook = {:?}\n", hook));
            }
            if let Some(tok) = &self.options.deploy_hook_token {
                cfg.push_str(&format!("deploy_hook_token = {:?}\n", tok));
            }
            cfg.push('\n');
        }

        cfg.push_str("[wordpress]\n");
        cfg.push_str(&format!("AUTH_KEY = \"{}\"\n", "a".repeat(64)));
        cfg.push_str(&format!("SECURE_AUTH_KEY = \"{}\"\n", "b".repeat(64)));
        cfg.push_str(&format!("LOGGED_IN_KEY = \"{}\"\n", "c".repeat(64)));
        cfg.push_str(&format!("NONCE_KEY = \"{}\"\n", "d".repeat(64)));
        cfg.push_str(&format!("AUTH_SALT = \"{}\"\n", "e".repeat(64)));
        cfg.push_str(&format!("SECURE_AUTH_SALT = \"{}\"\n", "f".repeat(64)));
        cfg.push_str(&format!("LOGGED_IN_SALT = \"{}\"\n", "1".repeat(64)));
        cfg.push_str(&format!("NONCE_SALT = \"{}\"\n", "2".repeat(64)));
        if self.options.disallow_file_mods {
            cfg.push_str("DISALLOW_FILE_MODS = true\n");
        }
        if self.options.multisite {
            cfg.push_str("MULTISITE = true\n");
            cfg.push_str("SUBDOMAIN_INSTALL = false\n");
            cfg.push_str(&format!(
                "DOMAIN_CURRENT_SITE = \"127.0.0.1:{}\"\n",
                self.port
            ));
            cfg.push_str("PATH_CURRENT_SITE = \"/\"\n");
            cfg.push_str("SITE_ID_CURRENT_SITE = 1\n");
            cfg.push_str("BLOG_ID_CURRENT_SITE = 1\n");
        }
        for (k, v) in &self.options.extra_wp_constants {
            cfg.push_str(&format!("{k} = {v}\n"));
        }

        fs::write(self.config_path(), cfg)
            .map_err(|e| format!("failed to write wprs.toml: {e}"))?;
        Ok(())
    }

    fn run_install(&self) -> E2eResult<()> {
        let mut cmd = Command::new(&self.binary);
        cmd.arg("install")
            .arg("--config")
            .arg(self.config_path())
            .arg("--url")
            .arg(self.base_url())
            .arg("--title")
            .arg(&self.options.title)
            .arg("--admin-user")
            .arg(ADMIN_USER)
            .arg("--admin-password-stdin")
            .arg("--admin-email")
            .arg(ADMIN_EMAIL)
            .current_dir(self.root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if self.options.multisite {
            cmd.arg("--multisite");
        }
        for (k, v) in &self.options.extra_env {
            cmd.env(k, v);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn `wprs install`: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = writeln!(stdin, "{ADMIN_PASS}");
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("failed waiting for `wprs install`: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "`wprs install` failed (exit {:?}):\nstdout: {}\nstderr: {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        Ok(())
    }

    async fn spawn_server(&mut self) -> E2eResult<()> {
        let log_file = File::create(self.serve_log_path())
            .map_err(|e| format!("failed creating serve.log: {e}"))?;
        let log_err = log_file
            .try_clone()
            .map_err(|e| format!("failed cloning serve.log handle: {e}"))?;

        let mut cmd = Command::new(&self.binary);
        cmd.arg("serve")
            .arg("--config")
            .arg(self.config_path())
            .arg("--root")
            .arg(self.root())
            .arg("--listen")
            .arg(format!("127.0.0.1:{}", self.port))
            .arg("--workers")
            .arg(self.options.workers.to_string())
            .current_dir(self.root())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(log_err));

        for (k, v) in &self.options.extra_env {
            cmd.env(k, v);
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn `wprs serve`: {e}"))?;
        self.child = Some(child);

        let deadline = Instant::now() + Duration::from_secs(20);
        let mut client = self.client();
        loop {
            if let Some(child) = self.child.as_mut()
                && let Ok(Some(status)) = child.try_wait()
            {
                return Err(format!(
                    "`wprs serve` exited prematurely with {status}\n--- serve.log ---\n{}",
                    self.server_log_tail()
                ));
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "`wprs serve` health check timed out on port {}\n--- serve.log ---\n{}",
                    self.port,
                    self.server_log_tail()
                ));
            }
            if let Ok(resp) = client.get("/__wprs/health").await
                && resp.status == 200
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
}

impl Drop for WprsSite {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn pick_free_port() -> E2eResult<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("failed binding ephemeral port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("failed reading local addr: {e}"))?
        .port();
    Ok(port)
}

pub fn locate_repo_root() -> E2eResult<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // crates/wprs-e2e -> repo root
    let root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| format!("cannot determine repo root from {}", manifest_dir.display()))?;
    Ok(root.to_path_buf())
}

pub fn locate_wprs_binary() -> E2eResult<PathBuf> {
    if let Ok(explicit) = std::env::var("WPRS_BIN")
        && !explicit.trim().is_empty()
    {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "WPRS_BIN points to non-existent binary: {}",
            path.display()
        ));
    }

    let mut candidates = Vec::new();
    // Look next to the currently running test executable (<target>/<profile>/deps/<bin>)
    if let Ok(exe) = std::env::current_exe()
        && let Some(profile_dir) = exe.parent().and_then(Path::parent)
    {
        candidates.push(profile_dir.join(bin_name()));
    }
    if let Ok(target_dir) = std::env::var("CARGO_TARGET_DIR") {
        let td = PathBuf::from(target_dir);
        candidates.push(td.join("debug").join(bin_name()));
        candidates.push(td.join("release").join(bin_name()));
    }
    if let Ok(repo) = locate_repo_root() {
        candidates.push(repo.join("target").join("debug").join(bin_name()));
        candidates.push(repo.join("target").join("release").join(bin_name()));
    }

    for c in &candidates {
        if c.is_file() {
            return Ok(c.clone());
        }
    }

    Err(format!(
        "compiled `wprs` binary not found (searched {:?}). Build it first with:\n  cargo build -p wprs --bin wprs\n(or run `./scripts/e2e.sh`)",
        candidates
    ))
}

fn bin_name() -> &'static str {
    if cfg!(windows) { "wprs.exe" } else { "wprs" }
}

fn prepare_site_root(site_root: &Path, repo_root: &Path) -> E2eResult<()> {
    // Symlink shipped core static assets
    symlink_dir(&repo_root.join("assets"), &site_root.join("assets"))?;

    // Fresh writable wp-content layout
    let wp_content = site_root.join("wp-content");
    let plugins_dir = wp_content.join("plugins");
    let themes_dir = wp_content.join("themes");
    let uploads_dir = wp_content.join("uploads");
    let upgrade_dir = wp_content.join("upgrade");
    for d in [&plugins_dir, &themes_dir, &uploads_dir, &upgrade_dir] {
        fs::create_dir_all(d).map_err(|e| format!("failed creating {}: {e}", d.display()))?;
    }

    // Copy stock index.php if present
    let idx_src = repo_root.join("wp-content/plugins/index.php");
    if idx_src.is_file() {
        fs::copy(&idx_src, plugins_dir.join("index.php"))
            .map_err(|e| format!("failed copying plugins/index.php: {e}"))?;
    }

    // Symlink shipped compiled-in plugins so `is_plugin_installed()` sees them
    for slug in ["wprs-cf", "wprs-commerce", "wprs-security", "wprs-smtp"] {
        let src = repo_root.join("wp-content/plugins").join(slug);
        if src.exists() {
            symlink_dir(&src, &plugins_dir.join(slug))?;
        }
    }

    // Copy shipped themes (assets.rs intentionally rejects symlinks inside wp-content/)
    for slug in [
        "twentytwentyfive",
        "twentytwentyfour",
        "twentytwentythree",
        "twentytwentyone",
    ] {
        let src = repo_root.join("wp-content/themes").join(slug);
        if src.exists() {
            copy_dir_all(&src, &themes_dir.join(slug))?;
        }
    }

    Ok(())
}

fn copy_dir_all(src: &Path, dst: &Path) -> E2eResult<()> {
    fs::create_dir_all(dst).map_err(|e| format!("mkdir {}: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("readdir {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let name = entry.file_name();
        // Skip target/ or git dirs if any exist inside compiled theme crate
        if name == "target" || name == ".git" {
            continue;
        }
        let ty = entry.file_type().map_err(|e| format!("filetype: {e}"))?;
        let from = entry.path();
        let to = dst.join(name);
        if ty.is_dir() {
            copy_dir_all(&from, &to)?;
        } else if ty.is_file() {
            fs::copy(&from, &to)
                .map_err(|e| format!("copy {} -> {}: {e}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn symlink_dir(src: &Path, dst: &Path) -> E2eResult<()> {
    std::os::unix::fs::symlink(src, dst).map_err(|e| {
        format!(
            "failed symlinking {} -> {}: {e}",
            dst.display(),
            src.display()
        )
    })
}

#[cfg(not(unix))]
fn symlink_dir(src: &Path, dst: &Path) -> E2eResult<()> {
    std::os::windows::fs::symlink_dir(src, dst).map_err(|e| {
        format!(
            "failed symlinking {} -> {}: {e}",
            dst.display(),
            src.display()
        )
    })
}
