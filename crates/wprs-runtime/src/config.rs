//! Runtime replacement for wp-config.php (SPEC §4.5); no PHP config is executed.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    error::Error,
    fmt, fs,
    io::Write,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
};
use wprs_db::DatabaseConfig;

/// PHP constant equivalents use their original names under [wordpress]. Values
/// remain immutable boot configuration until their owning subsystems consume them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub database: DatabaseConfig,
    #[serde(default)]
    pub wordpress: BTreeMap<String, Constant>,
    /// wp_mail delivery (`[mail]`); the default writes to a local log file.
    #[serde(default)]
    pub mail: wprs_mail::MailConfig,
    /// `[themes]`: which compiled-in classic themes this site has installed.
    #[serde(default)]
    pub themes: ThemesConfig,
    /// `[cache]`: optional process-wide object cache (SPEC §5.5).
    #[serde(default)]
    pub cache: CacheConfig,
    /// `[server]`: optional HTTP request safety limits (SPEC §10).
    #[serde(default)]
    pub server: ServerConfig,
    /// `[storage]`: optional remote uploads backend (`local`, `s3`/R2, `vercel_blob`).
    #[serde(default)]
    pub storage: wprs_media::storage::StorageConfig,
    /// `[updates]`: wprs's own signed update feed (ADR 0020).
    #[serde(default)]
    pub updates: wprs_update::settings::UpdatesConfig,
}

/// Process-wide object cache configuration (`[cache]`, SPEC §5.5).
/// Defaults to `shared = false` and `page_cache = false` so external DB
/// mutations (such as differential test harnesses) never see stale reads;
/// enable `shared = true` (and optionally `page_cache = true`) in single-writer
/// production deployments.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct CacheConfig {
    #[serde(default)]
    pub shared: bool,
    #[serde(default = "default_cache_max_entries")]
    pub max_entries: usize,
    #[serde(default = "default_cache_ttl_secs")]
    pub ttl_secs: u64,
    #[serde(default)]
    pub page_cache: bool,
    #[serde(default = "default_page_cache_max_entries")]
    pub page_cache_max_entries: usize,
    #[serde(default = "default_page_cache_ttl_secs")]
    pub page_cache_ttl_secs: u64,
}

fn default_cache_max_entries() -> usize {
    10_000
}

fn default_cache_ttl_secs() -> u64 {
    60
}

fn default_page_cache_max_entries() -> usize {
    1_000
}

fn default_page_cache_ttl_secs() -> u64 {
    60
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            shared: false,
            max_entries: default_cache_max_entries(),
            ttl_secs: default_cache_ttl_secs(),
            page_cache: false,
            page_cache_max_entries: default_page_cache_max_entries(),
            page_cache_ttl_secs: default_page_cache_ttl_secs(),
        }
    }
}

/// HTTP server hardening limits and transport options (`[server]`, SPEC §10).
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    #[serde(default = "default_max_body_bytes")]
    pub max_body_bytes: usize,
    #[serde(default = "default_request_timeout_secs")]
    pub request_timeout_secs: u64,
    /// Enable Brotli (`br`) and gzip response compression when the client
    /// explicitly negotiates them via `Accept-Encoding` (defaults to `true`).
    /// Requests without `Accept-Encoding` (or `Accept-Encoding: identity`)
    /// always receive raw uncompressed bytes with unmodified headers.
    #[serde(default = "default_compression")]
    pub compression: bool,
    /// Combine contiguous static `wp-admin` `<script>` tags (including Gutenberg
    /// bundles and static inline scripts) into immutable pre-compressed bundles
    /// served from `/__wprs/bundle/<hash>.js`. Defaults to `false` so strict
    /// WordPress 7.2 HTML parity tests remain unchanged.
    #[serde(default)]
    pub bundle_admin_scripts: bool,
    /// The request header in which the reverse proxy in front of wprs passes
    /// the client address, e.g. `"x-real-ip"` (nginx, Caddy) or
    /// `"cf-connecting-ip"` (Cloudflare). Only that header is then read, so a
    /// client cannot name its own address in another one; set it only when
    /// every request arrives through a trusted reverse proxy. Unset, trusted
    /// proxy headers are resolved using the default policy (`WPRS_TRUST_CLOUDFLARE`,
    /// `x-forwarded-for`, `x-real-ip`) only for trusted proxy peers.
    #[serde(default)]
    pub client_ip_header: Option<String>,
    /// Maximum concurrent TCP connections accepted by the HTTP server.
    /// Defaults to `1024`; set to `0` to disable the cap.
    #[serde(default = "default_max_connections")]
    pub max_connections: usize,
}

fn default_max_body_bytes() -> usize {
    16 * 1024 * 1024
}

fn default_request_timeout_secs() -> u64 {
    120
}

fn default_compression() -> bool {
    true
}

fn default_max_connections() -> usize {
    1024
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            max_body_bytes: default_max_body_bytes(),
            request_timeout_secs: default_request_timeout_secs(),
            compression: default_compression(),
            bundle_admin_scripts: false,
            client_ip_header: None,
            max_connections: default_max_connections(),
        }
    }
}

/// A WordPress site lists a theme in wp-admin when its directory is in
/// wp-content/themes (search_theme_directories()). Every wprs build ships its
/// compiled classic themes, so the site names the ones it installed:
/// `installed = ["twentytwentyone"]`. The bundled block themes are always
/// installed, as in a fresh WordPress, and the active theme always is.
#[derive(Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct ThemesConfig {
    #[serde(default)]
    pub installed: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
#[derive(Clone)]
pub enum Constant {
    Bool(bool),
    Integer(i64),
    String(String),
}
impl Constant {
    pub fn to_bool(&self) -> bool {
        match self {
            Self::Bool(value) => *value,
            Self::Integer(value) => *value != 0,
            Self::String(value) => !value.is_empty() && value != "0",
        }
    }

    pub(crate) fn to_php_value(&self) -> wprs_php::Value {
        match self {
            Self::Bool(value) => wprs_php::Value::Bool(*value),
            Self::Integer(value) => wprs_php::Value::Int(*value),
            Self::String(value) => wprs_php::Value::String(value.as_bytes().to_vec()),
        }
    }

    pub(crate) fn to_int(&self) -> i64 {
        self.to_php_value().to_int()
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Read,
    Parse { line: usize },
    InvalidConstant,
    MissingSecret,
    Database(wprs_db::DbError),
    Mail(String),
    Storage(String),
}
impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read => formatter.write_str("Could not read wprs.toml; configure a fresh installation before serving"),
            // TOML's normal error includes source lines, which can contain passwords.
            Self::Parse { line } => write!(formatter, "Invalid runtime configuration near line {line}; source text is withheld to protect secrets"),
            Self::InvalidConstant => formatter.write_str("WordPress constant names must use uppercase ASCII letters, digits and underscores"),
            Self::MissingSecret => formatter.write_str("Configure all eight nonempty AUTH/SECURE_AUTH/LOGGED_IN/NONCE keys and salts under [wordpress]"),
            Self::Database(error) => fmt::Display::fmt(error, formatter),
            Self::Mail(error) => formatter.write_str(error),
            Self::Storage(error) => formatter.write_str(error),
        }
    }
}
impl Error for ConfigError {}

/// Resolved WordPress multisite constants (`wp-includes/load.php::is_multisite`
/// and `wp-includes/ms-settings.php`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultisiteConfig {
    pub enabled: bool,
    pub subdomain_install: bool,
    pub domain_current_site: Option<String>,
    pub path_current_site: String,
    pub site_id_current_site: i64,
    pub blog_id_current_site: i64,
}

impl Default for MultisiteConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            subdomain_install: false,
            domain_current_site: None,
            path_current_site: "/".to_string(),
            site_id_current_site: 1,
            blog_id_current_site: 1,
        }
    }
}

impl Config {
    pub fn read(path: &Path) -> Result<Self, ConfigError> {
        let source = fs::read_to_string(path).map_err(|_| ConfigError::Read)?;
        let mut config = Self::parse_raw(&source)?;
        // Support cloud environment variables (`WPRS_DATABASE_URL`, `DATABASE_URL`,
        // `POSTGRES_URL`, `POSTGRES_PRISMA_URL`, or Laravel-style `DB_*`) when
        // running on Laravel Cloud / Vercel / Neon / Cloudflare / containers.
        if let Some(explicit_url) = env_var("WPRS_DATABASE_URL") {
            config.database.url = Some(explicit_url);
        } else if config.database.url.as_deref().is_none_or(str::is_empty)
            && config.database.path.as_deref().is_none_or(str::is_empty)
            && config.database.name.is_empty()
            && let Some(env_url) = resolve_env_database_url(&env_var)
        {
            config.database.url = Some(env_url);
        }
        // Resolve relative SQLite file paths against the directory holding wprs.toml.
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        if let Some(ref db_path) = config.database.path
            && !db_path.is_empty()
            && db_path != ":memory:"
            && !Path::new(db_path).is_absolute()
        {
            config.database.path = Some(dir.join(db_path).to_string_lossy().into_owned());
        }
        config.storage = std::mem::take(&mut config.storage).with_env_defaults();
        config.validate_parts()?;
        // A relative mail log path is relative to the configuration file.
        config.mail = std::mem::take(&mut config.mail)
            .validate(dir)
            .map_err(ConfigError::Mail)?;
        Ok(config)
    }

    fn parse_raw(source: &str) -> Result<Self, ConfigError> {
        toml::from_str(source).map_err(|error: toml::de::Error| {
            let offset = error
                .span()
                .map(|span| span.start)
                .unwrap_or(0)
                .min(source.len());
            let line = source.as_bytes()[..offset]
                .iter()
                .filter(|b| **b == b'\n')
                .count()
                + 1;
            ConfigError::Parse { line }
        })
    }

    fn validate_parts(&self) -> Result<(), ConfigError> {
        self.database.validate().map_err(ConfigError::Database)?;
        self.storage.validate().map_err(ConfigError::Storage)?;
        for name in self.wordpress.keys() {
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            {
                return Err(ConfigError::InvalidConstant);
            }
        }
        for name in [
            "AUTH_KEY",
            "SECURE_AUTH_KEY",
            "LOGGED_IN_KEY",
            "NONCE_KEY",
            "AUTH_SALT",
            "SECURE_AUTH_SALT",
            "LOGGED_IN_SALT",
            "NONCE_SALT",
        ] {
            if !matches!(self.wordpress.get(name), Some(Constant::String(value)) if !value.is_empty())
            {
                return Err(ConfigError::MissingSecret);
            }
        }
        Ok(())
    }

    pub fn parse(source: &str) -> Result<Self, ConfigError> {
        let mut config = Self::parse_raw(source)?;
        config.validate_parts()?;
        config.mail = std::mem::take(&mut config.mail)
            .validate(Path::new(""))
            .map_err(ConfigError::Mail)?;
        Ok(config)
    }

    /// `wp-includes/load.php::is_multisite`: an explicitly defined `MULTISITE`
    /// wins; otherwise merely defining any legacy switch (`SUBDOMAIN_INSTALL`,
    /// `VHOST`, `SUNRISE`) enables multisite even when its value is false.
    pub fn is_multisite(&self) -> bool {
        match self.wordpress.get("MULTISITE") {
            Some(value) => value.to_bool(),
            None => ["SUBDOMAIN_INSTALL", "VHOST", "SUNRISE"]
                .iter()
                .any(|name| self.wordpress.contains_key(*name)),
        }
    }

    /// `WP_INSTALLING_NETWORK` constant check.
    pub fn is_installing_network(&self) -> bool {
        self.wordpress
            .get("WP_INSTALLING_NETWORK")
            .is_some_and(Constant::to_bool)
    }

    /// `SUBDOMAIN_INSTALL` constant (falling back to legacy `VHOST == 'yes'`).
    pub fn subdomain_install(&self) -> bool {
        match self.wordpress.get("SUBDOMAIN_INSTALL") {
            Some(value) => value.to_bool(),
            None => match self.wordpress.get("VHOST") {
                Some(Constant::String(s)) => s.eq_ignore_ascii_case("yes"),
                _ => false,
            },
        }
    }

    /// `DOMAIN_CURRENT_SITE` constant, if non-empty.
    pub fn domain_current_site(&self) -> Option<String> {
        match self.wordpress.get("DOMAIN_CURRENT_SITE") {
            Some(Constant::String(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        }
    }

    /// `PATH_CURRENT_SITE` constant (normalized to start and end with `/`, default `/`).
    pub fn path_current_site(&self) -> String {
        match self.wordpress.get("PATH_CURRENT_SITE") {
            Some(Constant::String(s)) if !s.is_empty() => {
                let mut out = if s.starts_with('/') {
                    s.clone()
                } else {
                    format!("/{s}")
                };
                if !out.ends_with('/') {
                    out.push('/');
                }
                out
            }
            _ => "/".to_string(),
        }
    }

    /// `SITE_ID_CURRENT_SITE` constant (default 1).
    pub fn site_id_current_site(&self) -> i64 {
        self.wordpress
            .get("SITE_ID_CURRENT_SITE")
            .map(Constant::to_int)
            .filter(|&n| n > 0)
            .unwrap_or(1)
    }

    /// `BLOG_ID_CURRENT_SITE` constant (default 1).
    pub fn blog_id_current_site(&self) -> i64 {
        self.wordpress
            .get("BLOG_ID_CURRENT_SITE")
            .map(Constant::to_int)
            .filter(|&n| n > 0)
            .unwrap_or(1)
    }

    /// Resolved multisite runtime configuration (`ms-settings.php`).
    pub fn multisite_config(&self) -> MultisiteConfig {
        MultisiteConfig {
            enabled: self.is_multisite(),
            subdomain_install: self.subdomain_install(),
            domain_current_site: self.domain_current_site(),
            path_current_site: self.path_current_site(),
            site_id_current_site: self.site_id_current_site(),
            blog_id_current_site: self.blog_id_current_site(),
        }
    }

    /// The defined key/salt string constants for wp_salt.
    pub fn secrets(&self) -> wprs_auth::cookie::Secrets {
        wprs_auth::cookie::Secrets::new(|name| match self.wordpress.get(name) {
            Some(Constant::String(value)) => Some(value.as_bytes().to_vec()),
            Some(Constant::Integer(value)) => Some(value.to_string().into_bytes()),
            Some(Constant::Bool(true)) => Some(b"1".to_vec()),
            Some(Constant::Bool(false)) => Some(Vec::new()),
            None => None,
        })
    }

    /// Exact configured value, with absent constants left for their reference
    /// default-constants.php subsystem to resolve. WP_MEMORY_LIMIT is accepted
    /// as a configuration value; Rust has no PHP memory-limit setting.
    pub fn constant(&self, name: &str) -> Option<&Constant> {
        self.wordpress.get(name)
    }
}

/// Read a trimmed, non-empty environment variable.
pub(crate) fn env_var(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn percent_encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'-') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

fn toml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn parse_env_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Resolve a database connection URL from standard cloud and Laravel Cloud
/// environment variables (`WPRS_DATABASE_URL`, `DATABASE_URL`, `POSTGRES_URL`,
/// `POSTGRES_PRISMA_URL`, or Laravel-style `DB_CONNECTION`/`DB_HOST`/
/// `DB_PORT`/`DB_DATABASE`/`DB_USERNAME`/`DB_PASSWORD`/`DB_SSLMODE`).
pub(crate) fn resolve_env_database_url(get: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    for var in [
        "WPRS_DATABASE_URL",
        "DATABASE_URL",
        "POSTGRES_URL",
        "POSTGRES_PRISMA_URL",
    ] {
        if let Some(url) = get(var) {
            return Some(url);
        }
    }
    let host = get("DB_HOST")?;
    let database = get("DB_DATABASE")?;
    let conn = get("DB_CONNECTION")
        .unwrap_or_else(|| "pgsql".to_owned())
        .to_ascii_lowercase();
    let (scheme, default_port) = match conn.as_str() {
        "pgsql" | "postgres" | "postgresql" => ("postgresql", "5432"),
        "mysql" | "mariadb" => ("mysql", "3306"),
        _ => return None,
    };
    let port = get("DB_PORT").unwrap_or_else(|| default_port.to_owned());
    let mut auth = String::new();
    if let Some(user) = get("DB_USERNAME") {
        auth.push_str(&percent_encode_component(&user));
        if let Some(pass) = get("DB_PASSWORD") {
            auth.push(':');
            auth.push_str(&percent_encode_component(&pass));
        }
        auth.push('@');
    }
    let host_part = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    let mut url = format!(
        "{scheme}://{auth}{host_part}:{port}/{}",
        percent_encode_component(&database)
    );
    if scheme == "postgresql"
        && let Some(sslmode) = get("DB_SSLMODE")
    {
        url.push_str("?sslmode=");
        url.push_str(&percent_encode_component(&sslmode));
    }
    Some(url)
}

/// Derive canonical site URL from `WPRS_SITE_URL`, Laravel Cloud (`APP_URL`),
/// or Vercel deployment URLs.
pub(crate) fn env_site_url(get: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    if let Some(url) = get("WPRS_SITE_URL").or_else(|| get("APP_URL")) {
        return Some(url);
    }
    if let Some(host) = get("VERCEL_PROJECT_PRODUCTION_URL").or_else(|| get("VERCEL_URL")) {
        return Some(format!("https://{host}"));
    }
    None
}

/// Whether `wprs serve` should synthesize an env-backed config when no
/// `wprs.toml` exists on disk (instead of serving `wp-admin/setup-config.php`).
pub(crate) fn should_auto_generate_config(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get("LARAVEL_CLOUD").is_some()
        || get("VERCEL").is_some()
        || resolve_env_database_url(get).is_some()
}

/// Whether invoking `wprs` with no CLI subcommand should automatically run
/// `wprs serve` (for zero-config PaaS runtimes like Laravel Cloud that launch
/// `/var/www/bin/wprs` directly with no arguments).
pub(crate) fn should_default_to_serve(
    get: &dyn Fn(&str) -> Option<String>,
    default_config_exists: bool,
) -> bool {
    default_config_exists
        || should_auto_generate_config(get)
        || get("PORT").is_some()
        || get("WPRS_CONFIG").is_some()
        || get("WPRS_LISTEN").is_some()
}

/// Resolve the HTTP listen address and whether it was auto-selected for cloud
/// dual-stack fallback.
pub(crate) fn resolve_cloud_listen_addr(
    explicit: Option<SocketAddr>,
    get: &dyn Fn(&str) -> Option<String>,
) -> (SocketAddr, bool) {
    if let Some(addr) = explicit {
        return (addr, false);
    }
    if let Some(raw) = get("WPRS_LISTEN")
        && let Ok(addr) = raw.parse::<SocketAddr>()
    {
        return (addr, false);
    }
    let cloud_mode = get("PORT").is_some()
        || get("WPRS_LISTEN_HOST").is_some()
        || should_auto_generate_config(get);
    if !cloud_mode {
        return (SocketAddr::from((Ipv4Addr::LOCALHOST, 8080)), false);
    }
    let port = get("PORT")
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(8080);
    if let Some(host) = get("WPRS_LISTEN_HOST") {
        let cleaned = host.trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = cleaned.parse::<IpAddr>() {
            return (SocketAddr::new(ip, port), false);
        }
    }
    if get("LARAVEL_CLOUD").is_some() {
        (SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)), true)
    } else {
        (SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)), false)
    }
}

/// Render a runtime `wprs.toml` directly from cloud environment variables.
/// Returns `(toml_contents, used_ephemeral_salts)`.
pub(crate) fn render_env_config_toml(
    root: &Path,
    get: &dyn Fn(&str) -> Option<String>,
) -> (String, bool) {
    let db_url = resolve_env_database_url(get);
    let sqlite_path = get("WPRS_SQLITE_PATH").unwrap_or_else(|| {
        root.join("wp-content/database/site.sqlite")
            .to_string_lossy()
            .into_owned()
    });
    let db_prefix = get("WPRS_DB_PREFIX").unwrap_or_else(|| "wp_".to_owned());
    let pool_max = get("WPRS_DB_POOL_MAX")
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|&value| value > 0)
        .unwrap_or(16);

    let storage_driver = get("WPRS_STORAGE_DRIVER").unwrap_or_else(|| {
        if get("BLOB_READ_WRITE_TOKEN").is_some() {
            "vercel_blob".to_owned()
        } else if get("R2_BUCKET")
            .or_else(|| get("S3_BUCKET"))
            .or_else(|| get("AWS_BUCKET"))
            .is_some()
        {
            "s3".to_owned()
        } else {
            "local".to_owned()
        }
    });

    let multi_replica_default = !(get("VERCEL").is_some() || get("LARAVEL_CLOUD").is_some());
    let cache_shared = get("WPRS_CACHE_SHARED")
        .and_then(|value| parse_env_bool(&value))
        .unwrap_or(multi_replica_default);
    let page_cache = get("WPRS_PAGE_CACHE")
        .and_then(|value| parse_env_bool(&value))
        .unwrap_or(multi_replica_default);

    let seed_source = get("WPRS_SECRET_SEED").or_else(|| {
        let app_key = get("APP_KEY").unwrap_or_default();
        let db = db_url.clone().unwrap_or_default();
        let blob = get("BLOB_READ_WRITE_TOKEN").unwrap_or_default();
        let r2 = get("R2_SECRET_ACCESS_KEY").unwrap_or_default();
        let aws = get("AWS_SECRET_ACCESS_KEY").unwrap_or_default();
        if app_key.is_empty() && db.is_empty() && blob.is_empty() && r2.is_empty() && aws.is_empty()
        {
            None
        } else {
            Some(format!("wprs-auto-seed:{app_key}:{db}:{blob}:{r2}:{aws}"))
        }
    });
    let used_ephemeral_salts = seed_source.is_none();

    let gen_key = |label: &str| -> String {
        if let Some(ref seed) = seed_source {
            let mut hasher = Sha256::new();
            hasher.update(seed.as_bytes());
            hasher.update(b":");
            hasher.update(label.as_bytes());
            hex_encode(&hasher.finalize())
        } else {
            let mut random = [0u8; 32];
            if getrandom::fill(&mut random).is_err() {
                let mut hasher = Sha256::new();
                hasher.update(label.as_bytes());
                hasher.update(std::process::id().to_le_bytes());
                return hex_encode(&hasher.finalize());
            }
            hex_encode(&random)
        }
    };

    let site_url = env_site_url(get).unwrap_or_default();
    let force_ssl_admin = site_url.starts_with("https://")
        || get("VERCEL").is_some()
        || get("LARAVEL_CLOUD").is_some();

    let mut out = String::with_capacity(1024);
    out.push_str("[database]\n");
    if let Some(ref url) = db_url {
        out.push_str(&format!("url = \"{}\"\n", toml_escape(url)));
    } else {
        out.push_str("driver = \"sqlite\"\n");
        out.push_str(&format!("path = \"{}\"\n", toml_escape(&sqlite_path)));
    }
    out.push_str(&format!("prefix = \"{}\"\n", toml_escape(&db_prefix)));
    out.push_str(&format!("pool_max = {pool_max}\n\n"));

    out.push_str("[storage]\n");
    out.push_str(&format!(
        "driver = \"{}\"\n\n",
        toml_escape(&storage_driver)
    ));

    out.push_str("[cache]\n");
    out.push_str(&format!("shared = {cache_shared}\n"));
    out.push_str(&format!("page_cache = {page_cache}\n\n"));

    out.push_str("[server]\n");
    out.push_str("compression = true\n");
    out.push_str("bundle_admin_scripts = true\n\n");

    out.push_str("[mail]\n");
    out.push_str("transport = \"log\"\n");
    let mail_log = std::env::temp_dir().join("wprs-mail.jsonl");
    out.push_str(&format!(
        "log_path = \"{}\"\n\n",
        toml_escape(&mail_log.to_string_lossy())
    ));

    let update_feed = get("WPRS_UPDATE_FEED");
    let update_channel = get("WPRS_UPDATE_CHANNEL");
    let update_hook = get("WPRS_UPDATE_DEPLOY_HOOK");
    let update_hook_token = get("WPRS_UPDATE_DEPLOY_HOOK_TOKEN");
    let update_hook_ref = get("WPRS_UPDATE_DEPLOY_HOOK_REF");
    if update_feed.is_some() || update_channel.is_some() || update_hook.is_some() {
        out.push_str("[updates]\n");
        if let Some(feed) = update_feed {
            out.push_str(&format!("feed = \"{}\"\n", toml_escape(&feed)));
        }
        if let Some(channel) = update_channel {
            out.push_str(&format!("channel = \"{}\"\n", toml_escape(&channel)));
        }
        if let Some(hook) = update_hook {
            out.push_str(&format!("deploy_hook = \"{}\"\n", toml_escape(&hook)));
        }
        if let Some(token) = update_hook_token {
            out.push_str(&format!(
                "deploy_hook_token = \"{}\"\n",
                toml_escape(&token)
            ));
        }
        if let Some(git_ref) = update_hook_ref {
            out.push_str(&format!(
                "deploy_hook_ref = \"{}\"\n",
                toml_escape(&git_ref)
            ));
        }
        out.push('\n');
    }

    out.push_str("[wordpress]\n");
    if force_ssl_admin {
        out.push_str("FORCE_SSL_ADMIN = true\n");
    }
    for key in [
        "AUTH_KEY",
        "SECURE_AUTH_KEY",
        "LOGGED_IN_KEY",
        "NONCE_KEY",
        "AUTH_SALT",
        "SECURE_AUTH_SALT",
        "LOGGED_IN_SALT",
        "NONCE_SALT",
    ] {
        out.push_str(&format!("{key} = \"{}\"\n", gen_key(key)));
    }
    (out, used_ephemeral_salts)
}

/// Synthesize a `0600` runtime config file from cloud environment variables.
pub(crate) fn write_env_config_file(root: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let path = env_var("WPRS_GENERATED_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("wprs.toml"));
    let (contents, ephemeral) = render_env_config_toml(root, &env_var);
    if ephemeral {
        tracing::warn!(
            "No persistent secret found; generating ephemeral auth salts (set WPRS_SECRET_SEED to keep sessions across restarts)"
        );
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        file.write_all(contents.as_bytes())?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let mut file = fs::File::create(&path)?;
        file.write_all(contents.as_bytes())?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn valid() -> String {
        let mut config = String::from(
            "[database]\nname='test'\nuser='test'\npassword='SECRET_NEVER_LOG'\n[wordpress]\n",
        );
        for name in [
            "AUTH_KEY",
            "SECURE_AUTH_KEY",
            "LOGGED_IN_KEY",
            "NONCE_KEY",
            "AUTH_SALT",
            "SECURE_AUTH_SALT",
            "LOGGED_IN_SALT",
            "NONCE_SALT",
        ] {
            config.push_str(&format!("{name}='SECRET_NEVER_LOG'\n"));
        }
        config
    }
    #[test]
    fn config_accepts_constant_equivalents_and_preserves_types() {
        let mut source = valid();
        source.push_str("WP_DEBUG=true\nWP_POST_REVISIONS=5\nWP_MEMORY_LIMIT='40M'\nMULTISITE=false\nWP_HOME='https://example.test'\n");
        let config = Config::parse(&source).unwrap();
        assert!(matches!(
            config.constant("WP_DEBUG"),
            Some(Constant::Bool(true))
        ));
        assert!(matches!(
            config.constant("WP_POST_REVISIONS"),
            Some(Constant::Integer(5))
        ));
        assert!(config.constant("ABSENT").is_none());
    }
    #[test]
    fn multisite_constants_and_installing_network_are_parsed() {
        for value in ["true", "1", "'false'"] {
            let source = format!(
                "{}MULTISITE=false\nWP_INSTALLING_NETWORK={value}\n",
                valid()
            );
            let cfg = Config::parse(&source).expect("parses cleanly");
            assert!(!cfg.is_multisite());
            assert!(cfg.is_installing_network());
        }
        for value in ["false", "0", "'0'", "''"] {
            let source = format!("{}WP_INSTALLING_NETWORK={value}\n", valid());
            let cfg = Config::parse(&source).expect("parses cleanly");
            assert!(!cfg.is_installing_network());
        }
        let source = format!(
            "{}MULTISITE=true\nSUBDOMAIN_INSTALL=true\nDOMAIN_CURRENT_SITE='net.example.test'\nPATH_CURRENT_SITE='/sub'\nSITE_ID_CURRENT_SITE=2\nBLOG_ID_CURRENT_SITE=3\n",
            valid()
        );
        let cfg = Config::parse(&source).expect("multisite config parses");
        let ms = cfg.multisite_config();
        assert!(ms.enabled);
        assert!(ms.subdomain_install);
        assert_eq!(ms.domain_current_site.as_deref(), Some("net.example.test"));
        assert_eq!(ms.path_current_site, "/sub/");
        assert_eq!(ms.site_id_current_site, 2);
        assert_eq!(ms.blog_id_current_site, 3);
    }

    #[test]
    fn malformed_secret_and_database_debug_are_redacted() {
        let broken = valid().replace("password='SECRET_NEVER_LOG'", "password='SECRET_NEVER_LOG");
        let error = Config::parse(&broken).err().unwrap();
        assert!(!error.to_string().contains("SECRET_NEVER_LOG"));
        assert!(!format!("{error:?}").contains("SECRET_NEVER_LOG"));
        let database = Config::parse(&valid()).unwrap().database;
        assert!(!format!("{database:?}").contains("SECRET_NEVER_LOG"));
    }
    #[test]
    fn prefix_injection_unknown_database_fields_and_missing_keys_are_rejected() {
        assert!(
            Config::parse(
                &valid().replace("name='test'", "name='test'\nprefix='wp_;DROP TABLE users;'")
            )
            .is_err()
        );
        assert!(
            Config::parse(
                &valid().replace("[wordpress]", "unknown='SECRET_NEVER_LOG'\n[wordpress]")
            )
            .is_err()
        );
        assert!(
            Config::parse(&valid().replace("AUTH_KEY='SECRET_NEVER_LOG'", "AUTH_KEY=''")).is_err()
        );
    }

    #[test]
    fn cache_and_server_config_defaults_and_overrides() {
        let default_cfg = Config::parse(&valid()).unwrap();
        assert!(!default_cfg.cache.shared);
        assert_eq!(default_cfg.cache.max_entries, 10_000);
        assert_eq!(default_cfg.cache.ttl_secs, 60);
        assert!(!default_cfg.cache.page_cache);
        assert_eq!(default_cfg.cache.page_cache_max_entries, 1_000);
        assert_eq!(default_cfg.cache.page_cache_ttl_secs, 60);
        assert_eq!(default_cfg.server.max_body_bytes, 16 * 1024 * 1024);
        assert_eq!(default_cfg.server.request_timeout_secs, 120);
        assert!(default_cfg.server.compression);

        let mut custom = valid();
        custom.push_str(
            "[cache]\nshared = true\nmax_entries = 25000\nttl_secs = 300\n\
             page_cache = true\npage_cache_max_entries = 5000\npage_cache_ttl_secs = 120\n\
             [server]\nmax_body_bytes = 8388608\nrequest_timeout_secs = 30\ncompression = false\n",
        );
        let cfg = Config::parse(&custom).unwrap();
        assert!(cfg.cache.shared);
        assert_eq!(cfg.cache.max_entries, 25_000);
        assert_eq!(cfg.cache.ttl_secs, 300);
        assert!(cfg.cache.page_cache);
        assert_eq!(cfg.cache.page_cache_max_entries, 5_000);
        assert_eq!(cfg.cache.page_cache_ttl_secs, 120);
        assert_eq!(cfg.server.max_body_bytes, 8 * 1024 * 1024);
        assert_eq!(cfg.server.request_timeout_secs, 30);
        assert!(!cfg.server.compression);
    }

    #[test]
    fn single_site_guard_matches_pinned_wordpress_detection() {
        let document: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/config.json")).unwrap();
        assert_eq!(document["reference_version"], "7.2");
        assert_eq!(document["source"], "wp-includes/load.php::is_multisite");
        let cases = document["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 96);
        for (index, case) in cases.iter().enumerate() {
            assert_eq!(case["id"], format!("config:multisite:{index:04}"));
            let mut source = valid();
            for (name, value) in case["constants"].as_object().unwrap() {
                source.push_str(&format!("{name}={value}\n"));
            }
            let config = Config::parse(&source).expect("config must parse");
            assert_eq!(
                config.is_multisite(),
                case["multisite"].as_bool().unwrap(),
                "{}",
                case["id"]
            );
        }
    }

    #[test]
    fn cloud_env_bootstrap_supports_laravel_cloud_zero_config() {
        let mut env = std::collections::HashMap::new();
        env.insert("LARAVEL_CLOUD", "1");
        env.insert("PORT", "9000");
        env.insert("APP_URL", "https://blog.laravel.cloud");
        env.insert("APP_KEY", "base64:secretkey123");
        env.insert("DB_CONNECTION", "pgsql");
        env.insert("DB_HOST", "pg.laravel.internal");
        env.insert("DB_PORT", "5432");
        env.insert("DB_DATABASE", "wprs_prod");
        env.insert("DB_USERNAME", "wprs_user");
        env.insert("DB_PASSWORD", "p@ss/w:rd#1");
        env.insert("DB_SSLMODE", "require");
        env.insert("AWS_BUCKET", "lc-media-bucket");
        env.insert("AWS_SECRET_ACCESS_KEY", "lc-secret");
        let get = |k: &str| env.get(k).map(|v| (*v).to_owned());

        assert!(should_auto_generate_config(&get));
        assert!(should_default_to_serve(&get, false));
        let (addr, auto_dual_stack) = resolve_cloud_listen_addr(None, &get);
        assert_eq!(addr, SocketAddr::from((Ipv6Addr::UNSPECIFIED, 9000)));
        assert!(auto_dual_stack);

        let (toml_text, ephemeral) = render_env_config_toml(Path::new("/var/www/html"), &get);
        assert!(!ephemeral);
        let parsed = Config::parse_raw(&toml_text).expect("generated TOML parses");
        assert_eq!(
            parsed.database.url.as_deref(),
            Some(
                "postgresql://wprs_user:p%40ss%2Fw%3Ard%231@pg.laravel.internal:5432/wprs_prod?sslmode=require"
            )
        );
        assert_eq!(
            parsed.storage.driver,
            wprs_media::storage::StorageDriver::S3
        );
        assert!(!parsed.cache.shared);
        assert!(!parsed.cache.page_cache);
        assert!(parsed.server.compression);
        assert!(parsed.server.bundle_admin_scripts);
        assert!(matches!(
            parsed.wordpress.get("FORCE_SSL_ADMIN"),
            Some(Constant::Bool(true))
        ));

        // Deterministic salts across restarts for the same environment.
        let (toml_again, _) = render_env_config_toml(Path::new("/var/www/html"), &get);
        assert_eq!(toml_text, toml_again);
    }

    #[test]
    fn non_cloud_defaults_preserve_local_listen_and_setup_config() {
        let empty = |_k: &str| -> Option<String> { None };
        assert!(!should_auto_generate_config(&empty));
        assert!(!should_default_to_serve(&empty, false));
        assert!(should_default_to_serve(&empty, true));
        let (addr, auto_dual_stack) = resolve_cloud_listen_addr(None, &empty);
        assert_eq!(addr, SocketAddr::from((Ipv4Addr::LOCALHOST, 8080)));
        assert!(!auto_dual_stack);
    }
}
