//! Settings model, validation, and `wp_options` persistence for WPRS Security.

use serde::{Deserialize, Serialize};
use wprs_options::OptionsContext;
use wprs_php::Value;
use wprs_sdk::{PluginHost, SecurityPolicy};

/// `wp_options` key storing serialized [`SecuritySettings`] JSON.
pub const OPTION_SECURITY_SETTINGS: &str = "wprs_security_settings";

/// Reserved path slugs that cannot be used as a custom login URL.
const RESERVED_SLUGS: &[&str] = &[
    "admin",
    "author",
    "category",
    "comments",
    "dashboard",
    "embed",
    "feed",
    "index",
    "index.php",
    "login",
    "login.php",
    "page",
    "robots.txt",
    "search",
    "sitemap.xml",
    "tag",
    "wp-activate",
    "wp-activate.php",
    "wp-admin",
    "wp-comments-post.php",
    "wp-config.php",
    "wp-content",
    "wp-cron.php",
    "wp-includes",
    "wp-json",
    "wp-load.php",
    "wp-login",
    "wp-login.php",
    "wp-signup",
    "wp-signup.php",
    "wp-sitemap.xml",
    "xmlrpc",
    "xmlrpc.php",
];

/// Persistent configuration for WPRS Security.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecuritySettings {
    /// Optional custom login URL slug (e.g. `"secret-portal"` -> `/secret-portal`).
    /// Empty string disables custom login URL and keeps `/wp-login.php`.
    pub custom_login_slug: String,
    /// Disable `/xmlrpc.php` completely (blocks `system.multicall` & XML-RPC brute-force).
    pub disable_xmlrpc: bool,
    /// Block unauthenticated `/wp-json/wp/v2/users` enumeration.
    pub block_rest_user_enum: bool,
    /// Block unauthenticated `/?author=N` enumeration probes.
    pub block_author_enum: bool,
    /// Return a generic login error instead of revealing whether a username exists.
    pub generic_login_errors: bool,
    /// Disable WordPress Application Passwords (REST Basic Auth).
    pub disable_app_passwords: bool,
    /// Send standard HTTP security headers on responses.
    pub security_headers: bool,
    /// Enable IP-based login brute-force rate limiting and lockouts.
    pub rate_limit_enabled: bool,
    /// Failed login attempts allowed within `attempt_window_mins` before locking out the IP.
    pub max_login_attempts: u32,
    /// Rolling observation window in minutes.
    pub attempt_window_mins: u32,
    /// Lockout duration in minutes after exceeding `max_login_attempts`.
    pub lockout_duration_mins: u32,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            custom_login_slug: String::new(),
            disable_xmlrpc: true,
            block_rest_user_enum: true,
            block_author_enum: true,
            generic_login_errors: true,
            disable_app_passwords: false,
            security_headers: true,
            rate_limit_enabled: true,
            max_login_attempts: 5,
            attempt_window_mins: 15,
            lockout_duration_mins: 30,
        }
    }
}

impl SecuritySettings {
    /// Convert settings into the request-scoped [`SecurityPolicy`] enforced by `wprs`.
    pub fn to_policy(&self) -> SecurityPolicy {
        let custom_login_slug = normalize_login_slug(&self.custom_login_slug).ok().flatten();
        SecurityPolicy {
            custom_login_slug,
            disable_xmlrpc: self.disable_xmlrpc,
            block_rest_user_enum: self.block_rest_user_enum,
            block_author_enum: self.block_author_enum,
            generic_login_errors: self.generic_login_errors,
            disable_app_passwords: self.disable_app_passwords,
            security_headers: self.security_headers,
            rate_limit_enabled: self.rate_limit_enabled,
            max_login_attempts: self.max_login_attempts.clamp(1, 100),
            attempt_window_mins: self.attempt_window_mins.clamp(1, 1440),
            lockout_duration_mins: self.lockout_duration_mins.clamp(1, 10080),
        }
    }
}

/// Normalize and validate a custom login slug.
///
/// - Empty / whitespace-only input returns `Ok(None)` (keeps default `/wp-login.php`).
/// - Otherwise strips leading/trailing `/`, lowercases ASCII, enforces `[a-z0-9_-]{3,64}`,
///   and rejects reserved WordPress paths so administrators cannot break core routes.
pub fn normalize_login_slug(raw: &str) -> Result<Option<String>, String> {
    let trimmed = raw.trim().trim_matches('/').trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let slug = trimmed.to_ascii_lowercase();
    if slug.len() < 3 {
        return Err("Custom login slug must be at least 3 characters long.".into());
    }
    if slug.len() > 64 {
        return Err("Custom login slug must be 64 characters or fewer.".into());
    }
    if slug.contains('/') {
        return Err("Custom login slug must be a single path segment (no slashes).".into());
    }
    if !slug
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(
            "Custom login slug may only contain lowercase letters, numbers, hyphens (-), and underscores (_)."
                .into(),
        );
    }
    if RESERVED_SLUGS.contains(&slug.as_str()) {
        return Err(format!(
            "'{slug}' is a reserved WordPress path. Choose a different login slug."
        ));
    }
    Ok(Some(slug))
}

/// Load [`SecuritySettings`] from `wp_options`, falling back to [`SecuritySettings::default`].
pub fn load_settings<C: OptionsContext>(cx: &mut C) -> SecuritySettings {
    let Ok(val) = wprs_options::get(cx, OPTION_SECURITY_SETTINGS, None) else {
        return SecuritySettings::default();
    };
    let raw = match val {
        Value::String(bytes) => String::from_utf8(bytes).ok(),
        _ => None,
    };
    raw.and_then(|s| serde_json::from_str::<SecuritySettings>(&s).ok())
        .unwrap_or_default()
}

/// Persist [`SecuritySettings`] into `wp_options` and invalidate the cached policy.
pub fn save_settings<C: PluginHost>(cx: &mut C, settings: &SecuritySettings) -> Result<(), String> {
    let json = serde_json::to_string(settings).map_err(|e| e.to_string())?;
    wprs_options::update(
        cx,
        OPTION_SECURITY_SETTINGS,
        Value::String(json.into_bytes()),
        &Value::Bool(true),
    )
    .map_err(|e| e.to_string())?;
    crate::invalidate_cached_policy(cx);
    Ok(())
}
