//! Ports of 13 standalone `wp-includes/` API files (59 functions total):
//! - `wp-includes/pluggable-deprecated.php` (8 functions)
//! - `wp-includes/https-detection.php` (6 functions)
//! - `wp-includes/https-migration.php` (4 functions)
//! - `wp-includes/error-protection.php` (6 functions)
//! - `wp-includes/default-constants.php` (6 functions)
//! - `wp-includes/speculative-loading.php` (5 functions)
//! - `wp-includes/view-config.php` (7 functions)
//! - `wp-includes/robots-template.php` (3 functions)
//! - `wp-includes/view-transitions.php` (2 functions)
//! - `wp-includes/json-schema.php` (3 functions)
//! - `wp-includes/abilities-api.php` (6 functions)
//! - `wp-includes/abilities.php` (1 function)
//! - `wp-includes/ai-client.php` (2 functions)

use crate::class_wp_speculation_rules::WpSpeculationRules;
use crate::class_wp_url_pattern_prefixer::WpUrlPatternPrefixer;
use crate::class_wp_view_config_data::WpViewConfigData;
use crate::{HookContext, apply_filters, do_action};
use serde_json::{Map, Value as Json, json};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use wprs_php::{Key, PhpArray, Value};

fn emit_deprecated<C: HookContext>(ctx: &mut C, function: &str, version: &str, replacement: &str) {
    do_action(
        ctx,
        "deprecated_function_run",
        &[
            Value::String(function.as_bytes().to_vec()),
            Value::String(replacement.as_bytes().to_vec()),
            Value::String(version.as_bytes().to_vec()),
        ],
    );
}

fn val_to_string(v: &Value) -> String {
    String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
}

fn url_scheme(url: &str) -> Option<&str> {
    url.split_once("://").map(|(s, _)| s)
}

fn url_host(url: &str) -> Option<&str> {
    let rest = url.split_once("://").map(|(_, r)| r)?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    Some(host_port.split(':').next().unwrap_or(host_port))
}

fn strip_http_scheme(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("https://") {
        format!("//{rest}")
    } else if let Some(rest) = url.strip_prefix("http://") {
        format!("//{rest}")
    } else {
        url.to_string()
    }
}

// ============================================================================
// 1. wp-includes/pluggable-deprecated.php (8 functions)
// ============================================================================

/// `pluggable-deprecated.php::set_current_user( $id, $name = '' )`
pub fn set_current_user<C: HookContext>(ctx: &mut C, current_user_id: &mut i64, id: i64) -> i64 {
    emit_deprecated(ctx, "set_current_user", "3.0.0", "wp_set_current_user()");
    *current_user_id = id;
    id
}

/// `pluggable-deprecated.php::get_currentuserinfo()`
pub fn get_currentuserinfo<C: HookContext>(ctx: &mut C, current_user_id: i64) -> i64 {
    emit_deprecated(ctx, "get_currentuserinfo", "4.5.0", "wp_get_current_user()");
    current_user_id
}

/// `pluggable-deprecated.php::get_userdatabylogin( $user_login )`
pub fn get_userdatabylogin<C: HookContext, T>(ctx: &mut C, user: Option<T>) -> Option<T> {
    emit_deprecated(ctx, "get_userdatabylogin", "3.3.0", "get_user_by('login')");
    user
}

/// `pluggable-deprecated.php::get_user_by_email( $email )`
pub fn get_user_by_email<C: HookContext, T>(ctx: &mut C, user: Option<T>) -> Option<T> {
    emit_deprecated(ctx, "get_user_by_email", "3.3.0", "get_user_by('email')");
    user
}

/// `pluggable-deprecated.php::wp_setcookie( $username, ... )`
pub fn wp_setcookie<C: HookContext>(ctx: &mut C, user_id: Option<i64>, remember: bool) -> bool {
    emit_deprecated(ctx, "wp_setcookie", "2.5.0", "wp_set_auth_cookie()");
    let _ = remember;
    user_id.is_some()
}

/// `pluggable-deprecated.php::wp_clearcookie()`
pub fn wp_clearcookie<C: HookContext>(ctx: &mut C) {
    emit_deprecated(ctx, "wp_clearcookie", "2.5.0", "wp_clear_auth_cookie()");
    do_action(ctx, "clear_auth_cookie", &[]);
}

/// `pluggable-deprecated.php::wp_get_cookie_login()`
pub fn wp_get_cookie_login<C: HookContext>(ctx: &mut C) -> bool {
    emit_deprecated(ctx, "wp_get_cookie_login", "2.5.0", "");
    false
}

/// `pluggable-deprecated.php::wp_login( $username, $password, $deprecated = '' )`
pub fn wp_login<C: HookContext>(
    ctx: &mut C,
    auth_result: Result<(), &str>,
    global_error: &mut String,
) -> bool {
    emit_deprecated(ctx, "wp_login", "2.5.0", "wp_signon()");
    match auth_result {
        Ok(()) => true,
        Err(msg) => {
            *global_error = msg.to_string();
            false
        }
    }
}

// ============================================================================
// 2. wp-includes/https-detection.php (6 functions)
// ============================================================================

/// `https-detection.php::wp_is_home_url_using_https()`
pub fn wp_is_home_url_using_https(home_url: &str) -> bool {
    url_scheme(home_url) == Some("https")
}

/// `https-detection.php::wp_is_site_url_using_https()`
pub fn wp_is_site_url_using_https<C: HookContext>(ctx: &mut C, siteurl_option: &str) -> bool {
    let filtered = apply_filters(
        ctx,
        "site_url",
        Value::String(siteurl_option.as_bytes().to_vec()),
        &[Value::String(Vec::new()), Value::Null, Value::Null],
    );
    let site_url = val_to_string(&filtered);
    url_scheme(&site_url) == Some("https")
}

/// `https-detection.php::wp_is_using_https()`
pub fn wp_is_using_https<C: HookContext>(
    ctx: &mut C,
    home_url: &str,
    siteurl_option: &str,
) -> bool {
    wp_is_home_url_using_https(home_url) && wp_is_site_url_using_https(ctx, siteurl_option)
}

/// `https-detection.php::wp_get_https_detection_errors()`
pub fn wp_get_https_detection_errors<C: HookContext>(ctx: &mut C) -> BTreeMap<String, Vec<String>> {
    let pre = apply_filters(ctx, "pre_wp_get_https_detection_errors", Value::Null, &[]);
    if let Value::Array(arr) = pre {
        let mut out = BTreeMap::new();
        for (k, v) in arr.iter() {
            let code = match k {
                Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                Key::Int(i) => i.to_string(),
            };
            let mut msgs = Vec::new();
            match v {
                Value::Array(inner) => {
                    for (_, m) in inner.iter() {
                        msgs.push(val_to_string(m));
                    }
                }
                other => msgs.push(val_to_string(other)),
            }
            out.insert(code, msgs);
        }
        return out;
    }
    BTreeMap::new()
}

/// `https-detection.php::wp_is_https_supported()`
pub fn wp_is_https_supported<C: HookContext>(ctx: &mut C) -> bool {
    wp_get_https_detection_errors(ctx).is_empty()
}

/// `https-detection.php::wp_is_local_html_output( $html )`
pub fn wp_is_local_html_output(
    html: &str,
    has_rsd_link: bool,
    rsd_url: &str,
    has_rest_link: bool,
    rest_url: &str,
) -> Option<bool> {
    if has_rsd_link {
        let pattern = strip_http_scheme(rsd_url);
        return Some(html.contains(&pattern));
    }
    if has_rest_link {
        let pattern = strip_http_scheme(rest_url);
        return Some(html.contains(&pattern));
    }
    None
}

// ============================================================================
// 3. wp-includes/https-migration.php (4 functions)
// ============================================================================

/// `https-migration.php::wp_should_replace_insecure_home_url()`
pub fn wp_should_replace_insecure_home_url<C: HookContext>(
    ctx: &mut C,
    home_url: &str,
    siteurl_option: &str,
    https_migration_required: bool,
) -> bool {
    let base = wp_is_using_https(ctx, home_url, siteurl_option)
        && https_migration_required
        && url_host(home_url) == url_host(siteurl_option);
    apply_filters(
        ctx,
        "wp_should_replace_insecure_home_url",
        Value::Bool(base),
        &[],
    )
    .to_bool()
}

/// `https-migration.php::wp_replace_insecure_home_url( $content )`
pub fn wp_replace_insecure_home_url<C: HookContext>(
    ctx: &mut C,
    content: &str,
    home_url: &str,
    siteurl_option: &str,
    https_migration_required: bool,
) -> String {
    if !wp_should_replace_insecure_home_url(ctx, home_url, siteurl_option, https_migration_required)
    {
        return content.to_string();
    }
    let https_url = if let Some(rest) = home_url.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        home_url.to_string()
    };
    let http_url = https_url.replacen("https://", "http://", 1);
    let escaped_https = https_url.replace('/', "\\/");
    let escaped_http = http_url.replace('/', "\\/");
    content
        .replace(&http_url, &https_url)
        .replace(&escaped_http, &escaped_https)
}

/// `https-migration.php::wp_update_urls_to_https()`
pub fn wp_update_urls_to_https<C: HookContext>(
    ctx: &mut C,
    home: &mut String,
    siteurl: &mut String,
) -> bool {
    let orig_home = home.clone();
    let orig_siteurl = siteurl.clone();
    *home = orig_home.replace("http://", "https://");
    *siteurl = orig_siteurl.replace("http://", "https://");
    if !wp_is_using_https(ctx, home, siteurl) {
        *home = orig_home;
        *siteurl = orig_siteurl;
        return false;
    }
    true
}

/// `https-migration.php::wp_update_https_migration_required( $old_url, $new_url )`
pub fn wp_update_https_migration_required(
    is_installing: bool,
    old_url: &str,
    new_url: &str,
    fresh_site: bool,
) -> Option<bool> {
    if is_installing {
        return None;
    }
    let old_trimmed = old_url.trim_end_matches('/');
    let new_as_http = new_url.trim_end_matches('/').replace("https://", "http://");
    if old_trimmed != new_as_http {
        return None;
    }
    Some(!fresh_site)
}

// ============================================================================
// 4. wp-includes/error-protection.php (6 functions)
// ============================================================================

/// Storage handle returned by `wp_paused_plugins` / `wp_paused_themes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PausedExtensionsHandle {
    pub extension_type: &'static str,
}

/// `error-protection.php::wp_paused_plugins()`
pub fn wp_paused_plugins() -> PausedExtensionsHandle {
    PausedExtensionsHandle {
        extension_type: "plugin",
    }
}

/// `error-protection.php::wp_paused_themes()`
pub fn wp_paused_themes() -> PausedExtensionsHandle {
    PausedExtensionsHandle {
        extension_type: "theme",
    }
}

/// `error-protection.php::wp_get_extension_error_description( $error )`
pub fn wp_get_extension_error_description(
    error_type: i64,
    line: i64,
    file: &str,
    message: &str,
) -> String {
    let type_name = match error_type {
        1 => "E_ERROR".to_string(),
        2 => "E_WARNING".to_string(),
        4 => "E_PARSE".to_string(),
        8 => "E_NOTICE".to_string(),
        16 => "E_CORE_ERROR".to_string(),
        32 => "E_CORE_WARNING".to_string(),
        64 => "E_COMPILE_ERROR".to_string(),
        128 => "E_COMPILE_WARNING".to_string(),
        256 => "E_USER_ERROR".to_string(),
        512 => "E_USER_WARNING".to_string(),
        1024 => "E_USER_NOTICE".to_string(),
        2048 => "E_STRICT".to_string(),
        4096 => "E_RECOVERABLE_ERROR".to_string(),
        8192 => "E_DEPRECATED".to_string(),
        16384 => "E_USER_DEPRECATED".to_string(),
        other => other.to_string(),
    };
    format!(
        "An error of type <code>{type_name}</code> was caused in line <code>{line}</code> of the file <code>{file}</code>. Error message: <code>{message}</code>"
    )
}

/// `error-protection.php::wp_is_fatal_error_handler_enabled()`
pub fn wp_is_fatal_error_handler_enabled<C: HookContext>(
    ctx: &mut C,
    disable_constant: bool,
) -> bool {
    let enabled = !disable_constant;
    apply_filters(
        ctx,
        "wp_fatal_error_handler_enabled",
        Value::Bool(enabled),
        &[],
    )
    .to_bool()
}

/// `error-protection.php::wp_register_fatal_error_handler()`
pub fn wp_register_fatal_error_handler<C: HookContext>(
    ctx: &mut C,
    disable_constant: bool,
) -> bool {
    wp_is_fatal_error_handler_enabled(ctx, disable_constant)
}

/// Minimal Recovery Mode state returned by `wp_recovery_mode()`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecoveryModeHandle {
    pub active: bool,
}

/// `error-protection.php::wp_recovery_mode()`
pub fn wp_recovery_mode() -> RecoveryModeHandle {
    RecoveryModeHandle { active: false }
}

// ============================================================================
// 5. wp-includes/default-constants.php (6 functions)
// ============================================================================

/// Default constant bundle populated by `wp-includes/default-constants.php`.
#[derive(Debug, Clone, Default)]
pub struct DefaultConstants {
    pub values: BTreeMap<String, Value>,
}

/// `default-constants.php::wp_initial_constants()`
pub fn wp_initial_constants(consts: &mut DefaultConstants) {
    let kb: i64 = 1024;
    let mb: i64 = 1024 * kb;
    let gb: i64 = 1024 * mb;
    let tb: i64 = 1024 * gb;
    consts.values.insert("KB_IN_BYTES".into(), Value::Int(kb));
    consts.values.insert("MB_IN_BYTES".into(), Value::Int(mb));
    consts.values.insert("GB_IN_BYTES".into(), Value::Int(gb));
    consts.values.insert("TB_IN_BYTES".into(), Value::Int(tb));
    consts
        .values
        .insert("WP_FEATURE_BETTER_PASSWORDS".into(), Value::Bool(true));
    consts
        .values
        .insert("MINUTE_IN_SECONDS".into(), Value::Int(60));
    consts
        .values
        .insert("HOUR_IN_SECONDS".into(), Value::Int(3600));
    consts
        .values
        .insert("DAY_IN_SECONDS".into(), Value::Int(86400));
    consts
        .values
        .insert("WEEK_IN_SECONDS".into(), Value::Int(604_800));
    consts
        .values
        .insert("MONTH_IN_SECONDS".into(), Value::Int(2_592_000));
    consts
        .values
        .insert("YEAR_IN_SECONDS".into(), Value::Int(31_536_000));
}

/// `default-constants.php::wp_plugin_directory_constants()`
pub fn wp_plugin_directory_constants(
    consts: &mut DefaultConstants,
    content_dir: &str,
    siteurl: &str,
) {
    let content_url = format!("{siteurl}/wp-content");
    consts
        .values
        .entry("WP_CONTENT_URL".into())
        .or_insert_with(|| Value::String(content_url.as_bytes().to_vec()));
    consts
        .values
        .entry("WP_PLUGIN_DIR".into())
        .or_insert_with(|| Value::String(format!("{content_dir}/plugins").into_bytes()));
    consts
        .values
        .entry("WP_PLUGIN_URL".into())
        .or_insert_with(|| Value::String(format!("{content_url}/plugins").into_bytes()));
    consts
        .values
        .entry("PLUGINDIR".into())
        .or_insert_with(|| Value::String(b"wp-content/plugins".to_vec()));
    consts
        .values
        .entry("WPMU_PLUGIN_DIR".into())
        .or_insert_with(|| Value::String(format!("{content_dir}/mu-plugins").into_bytes()));
    consts
        .values
        .entry("WPMU_PLUGIN_URL".into())
        .or_insert_with(|| Value::String(format!("{content_url}/mu-plugins").into_bytes()));
    consts
        .values
        .entry("MUPLUGINDIR".into())
        .or_insert_with(|| Value::String(b"wp-content/mu-plugins".to_vec()));
}

/// `default-constants.php::wp_cookie_constants()`
pub fn wp_cookie_constants(consts: &mut DefaultConstants, siteurl: &str, home: &str) {
    let hash = if siteurl.is_empty() {
        String::new()
    } else {
        crate::load_compat::md5_hex_for_compat(siteurl.as_bytes())
    };
    consts
        .values
        .entry("COOKIEHASH".into())
        .or_insert_with(|| Value::String(hash.as_bytes().to_vec()));
    consts
        .values
        .entry("TEST_COOKIE".into())
        .or_insert_with(|| Value::String(b"wordpress_test_cookie".to_vec()));
    consts
        .values
        .entry("COOKIE_DOMAIN".into())
        .or_insert_with(|| Value::String(Vec::new()));
    let strip_origin = |u: &str| -> String {
        let with_slash = format!("{u}/");
        if let Some(rest) = with_slash
            .strip_prefix("https://")
            .or_else(|| with_slash.strip_prefix("http://"))
            && let Some(idx) = rest.find('/')
        {
            return rest[idx..].to_string();
        }
        with_slash
    };
    let cp = strip_origin(home);
    let scp = strip_origin(siteurl);
    consts
        .values
        .entry("COOKIEPATH".into())
        .or_insert_with(|| Value::String(cp.into_bytes()));
    consts
        .values
        .entry("SITECOOKIEPATH".into())
        .or_insert_with(|| Value::String(scp.as_bytes().to_vec()));
    consts
        .values
        .entry("ADMIN_COOKIE_PATH".into())
        .or_insert_with(|| Value::String(format!("{scp}wp-admin").into_bytes()));
}

/// `default-constants.php::wp_ssl_constants()`
pub fn wp_ssl_constants(consts: &mut DefaultConstants, siteurl: &str) -> bool {
    let is_https = url_scheme(siteurl) == Some("https");
    consts
        .values
        .entry("FORCE_SSL_ADMIN".into())
        .or_insert(Value::Bool(is_https));
    consts
        .values
        .get("FORCE_SSL_ADMIN")
        .is_some_and(Value::to_bool)
}

/// `default-constants.php::wp_functionality_constants()`
pub fn wp_functionality_constants(consts: &mut DefaultConstants) {
    consts
        .values
        .entry("AUTOSAVE_INTERVAL".into())
        .or_insert(Value::Int(60));
    consts
        .values
        .entry("EMPTY_TRASH_DAYS".into())
        .or_insert(Value::Int(30));
    consts
        .values
        .entry("WP_POST_REVISIONS".into())
        .or_insert(Value::Bool(true));
    consts
        .values
        .entry("WP_CRON_LOCK_TIMEOUT".into())
        .or_insert(Value::Int(60));
}

/// `default-constants.php::wp_templating_constants()`
pub fn wp_templating_constants(
    consts: &mut DefaultConstants,
    template_dir: &str,
    stylesheet_dir: &str,
) {
    consts.values.insert(
        "TEMPLATEPATH".into(),
        Value::String(template_dir.as_bytes().to_vec()),
    );
    consts.values.insert(
        "STYLESHEETPATH".into(),
        Value::String(stylesheet_dir.as_bytes().to_vec()),
    );
    consts
        .values
        .entry("WP_DEFAULT_THEME".into())
        .or_insert_with(|| Value::String(b"twentytwentyfive".to_vec()));
}

// ============================================================================
// 6. wp-includes/speculative-loading.php (5 functions)
// ============================================================================

/// `speculative-loading.php::wp_get_speculative_loading_override( string $name )`
pub fn wp_get_speculative_loading_override(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// `speculative-loading.php::wp_get_speculation_rules_default_configuration()`
pub fn wp_get_speculation_rules_default_configuration() -> (String, String) {
    let mut default_mode = "prefetch".to_string();
    if let Some(m) = wp_get_speculative_loading_override("WP_SPECULATIVE_LOADING_DEFAULT_MODE")
        && WpSpeculationRules::is_valid_mode(&m)
    {
        default_mode = m;
    }
    let mut default_eagerness = "conservative".to_string();
    if let Some(e) = wp_get_speculative_loading_override("WP_SPECULATIVE_LOADING_DEFAULT_EAGERNESS")
        && WpSpeculationRules::is_valid_eagerness(&e)
        && e != "immediate"
    {
        default_eagerness = e;
    }
    (default_mode, default_eagerness)
}

/// `speculative-loading.php::wp_get_speculation_rules_configuration()`
pub fn wp_get_speculation_rules_configuration<C: HookContext>(
    ctx: &mut C,
    is_logged_in: bool,
    has_pretty_permalinks: bool,
) -> Option<(String, String)> {
    let initial = if !is_logged_in && has_pretty_permalinks {
        let mut a = PhpArray::new();
        a.insert(
            Key::from_bytes(b"mode".to_vec()),
            Value::String(b"auto".to_vec()),
        );
        a.insert(
            Key::from_bytes(b"eagerness".to_vec()),
            Value::String(b"auto".to_vec()),
        );
        Value::Array(a)
    } else {
        Value::Null
    };
    let filtered = apply_filters(ctx, "wp_speculation_rules_configuration", initial, &[]);
    if matches!(filtered, Value::Null) {
        return None;
    }
    let (default_mode, default_eagerness) = wp_get_speculation_rules_default_configuration();
    let Value::Array(arr) = filtered else {
        return Some((default_mode, default_eagerness));
    };
    let mode_raw = arr
        .get(&Key::from_bytes(b"mode".to_vec()))
        .map(val_to_string)
        .unwrap_or_default();
    let mode = if mode_raw.is_empty()
        || mode_raw == "auto"
        || !WpSpeculationRules::is_valid_mode(&mode_raw)
    {
        default_mode
    } else {
        mode_raw
    };
    let eager_raw = arr
        .get(&Key::from_bytes(b"eagerness".to_vec()))
        .map(val_to_string)
        .unwrap_or_default();
    let eagerness = if eager_raw.is_empty()
        || eager_raw == "auto"
        || eager_raw == "immediate"
        || !WpSpeculationRules::is_valid_eagerness(&eager_raw)
    {
        default_eagerness
    } else {
        eager_raw
    };
    Some((mode, eagerness))
}

/// `speculative-loading.php::wp_get_speculation_rules()`
pub fn wp_get_speculation_rules<C: HookContext>(
    ctx: &mut C,
    is_logged_in: bool,
    has_pretty_permalinks: bool,
    prefixer: &WpUrlPatternPrefixer,
) -> Option<WpSpeculationRules> {
    let (mode, eagerness) =
        wp_get_speculation_rules_configuration(ctx, is_logged_in, has_pretty_permalinks)?;
    let mut base_excludes = vec![
        prefixer.prefix_path_pattern(ctx, "/wp-*.php", "site"),
        prefixer.prefix_path_pattern(ctx, "/wp-admin/*", "site"),
        prefixer.prefix_path_pattern(ctx, "/*", "uploads"),
        prefixer.prefix_path_pattern(ctx, "/*", "content"),
        prefixer.prefix_path_pattern(ctx, "/*", "plugins"),
        prefixer.prefix_path_pattern(ctx, "/*", "template"),
        prefixer.prefix_path_pattern(ctx, "/*", "stylesheet"),
    ];
    if has_pretty_permalinks {
        base_excludes.push(prefixer.prefix_path_pattern(ctx, "/*\\?(.+)", "home"));
    } else {
        base_excludes.push(prefixer.prefix_path_pattern(ctx, "/*\\?*(^|&)*nonce*=*", "home"));
    }
    let extra_val = apply_filters(
        ctx,
        "wp_speculation_rules_href_exclude_paths",
        Value::Array(PhpArray::new()),
        &[Value::String(mode.as_bytes().to_vec())],
    );
    if let Value::Array(arr) = extra_val {
        for (_, v) in arr.iter() {
            if let Value::String(b) = v {
                let s = String::from_utf8_lossy(b);
                base_excludes.push(prefixer.prefix_path_pattern(ctx, &s, "home"));
            }
        }
    }
    let mut seen = HashSet::new();
    let excludes: Vec<String> = base_excludes
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .collect();

    let mut conditions = vec![
        json!({"href_matches": prefixer.prefix_path_pattern(ctx, "/*", "home")}),
        json!({"not": {"href_matches": excludes}}),
        json!({"not": {"selector_matches": "a[rel~=\"nofollow\"]"}}),
        json!({"not": {"selector_matches": format!(".no-{mode}, .no-{mode} a")}}),
    ];
    if mode == "prerender" {
        conditions.push(json!({"not": {"selector_matches": ".no-prefetch, .no-prefetch a"}}));
    }
    let mut rules = WpSpeculationRules::new();
    rules.add_rule(
        &mode,
        "main",
        json_to_map(json!({
            "source": "document",
            "where": { "and": conditions },
            "eagerness": eagerness,
        })),
    );
    do_action(ctx, "wp_load_speculation_rules", &[]);
    Some(rules)
}

/// `speculative-loading.php::wp_print_speculation_rules()`
pub fn wp_print_speculation_rules<C: HookContext>(
    ctx: &mut C,
    is_logged_in: bool,
    has_pretty_permalinks: bool,
    prefixer: &WpUrlPatternPrefixer,
) -> String {
    let Some(rules) = wp_get_speculation_rules(ctx, is_logged_in, has_pretty_permalinks, prefixer)
    else {
        return String::new();
    };
    let encoded = serde_json::to_string(&rules.json_serialize()).unwrap_or_default();
    format!("<script type=\"speculationrules\">\n{encoded}\n</script>\n")
}

// ============================================================================
// 7. wp-includes/view-config.php (7 functions)
// ============================================================================

/// `view-config.php::wp_get_entity_view_config_hook_name( $kind, $name )`
pub fn wp_get_entity_view_config_hook_name(kind: &str, name: &str) -> String {
    format!("get_entity_view_config_{kind}_{name}").to_ascii_lowercase()
}

/// `view-config.php::_wp_get_default_posttype_form()`
pub fn _wp_get_default_posttype_form() -> Json {
    json!({
        "layout": { "type": "panel" },
        "fields": [
            { "id": "featured_media", "layout": { "type": "regular", "labelPosition": "none" } },
            { "id": "post-content-info", "layout": { "type": "regular", "labelPosition": "none" } },
            { "id": "excerpt", "layout": { "type": "panel", "labelPosition": "top" } },
            {
                "id": "status",
                "label": "Status",
                "children": [
                    { "id": "status", "layout": { "type": "regular", "labelPosition": "none" } },
                    "scheduled_date",
                    "password",
                    "sticky"
                ]
            },
            "date",
            "slug",
            "author",
            "template",
            {
                "id": "discussion",
                "label": "Discussion",
                "children": [
                    { "id": "comment_status", "layout": { "type": "regular", "labelPosition": "none" } },
                    "ping_status"
                ]
            },
            "parent",
            "format",
            "revisions"
        ]
    })
}

fn json_to_map(v: Json) -> Map<String, Json> {
    match v {
        Json::Object(m) => m,
        _ => Map::new(),
    }
}

/// `view-config.php::wp_get_entity_view_config( $kind, $name )`
pub fn wp_get_entity_view_config<C: HookContext>(
    ctx: &mut C,
    kind: &str,
    name: &str,
    all_items_label: Option<&str>,
) -> Json {
    let title = all_items_label.unwrap_or("All items");
    let config = json_to_map(json!({
        "default_view": {
            "type": "table",
            "filters": [],
            "sort": { "field": "title", "direction": "asc" },
            "perPage": 20,
            "fields": ["author", "status"],
            "titleField": "title"
        },
        "default_layouts": { "table": {}, "grid": {}, "list": {} },
        "view_list": [{ "title": title, "slug": "all" }],
        "form": if kind == "postType" { _wp_get_default_posttype_form() } else { json!([]) }
    }));
    let mut data = WpViewConfigData::new(config);
    if kind == "postType" {
        match name {
            "page" => _wp_get_entity_view_config_posttype_page(&mut data),
            "wp_block" => _wp_get_entity_view_config_posttype_wp_block(&mut data, &[]),
            "wp_template_part" => {
                _wp_get_entity_view_config_posttype_wp_template_part(&mut data, &[])
            }
            "wp_template" => _wp_get_entity_view_config_posttype_wp_template(&mut data, &[]),
            _ => {}
        }
    }
    Json::Object(data.apply_filters(ctx, kind, name))
}

/// `view-config.php::_wp_get_entity_view_config_posttype_page( $data )`
pub fn _wp_get_entity_view_config_posttype_page(data: &mut WpViewConfigData) {
    let table_layout = json!({ "styles": { "author": { "align": "start" } } });
    let default_layouts = json!({
        "table": { "layout": table_layout },
        "grid": {},
        "list": {}
    });
    let default_view = json!({
        "type": "list",
        "filters": [],
        "perPage": 20,
        "sort": { "field": "title", "direction": "asc" },
        "showLevels": true,
        "titleField": "title",
        "mediaField": "featured_media",
        "fields": ["author", "status"]
    });
    let status_view = |title: &str, slug: &str, value: &str| {
        json!({
            "title": title,
            "slug": slug,
            "view": {
                "filters": [{ "field": "status", "operator": "isAny", "value": value, "isLocked": true }]
            }
        })
    };
    let view_list = json!([
        status_view("Published", "published", "publish"),
        status_view("Scheduled", "future", "future"),
        status_view("Drafts", "drafts", "draft"),
        status_view("Pending", "pending", "pending"),
        status_view("Private", "private", "private"),
        {
            "title": "Trash",
            "slug": "trash",
            "view": {
                "type": "table",
                "layout": table_layout,
                "filters": [{ "field": "status", "operator": "isAny", "value": "trash", "isLocked": true }]
            }
        }
    ]);
    data.set(
        &json_to_map(json!({ "default_view": default_view, "default_layouts": default_layouts })),
        1,
    );
    data.merge(&json_to_map(json!({ "view_list": view_list })), 1);
}

/// `view-config.php::_wp_get_entity_view_config_posttype_wp_block( $data )`
pub fn _wp_get_entity_view_config_posttype_wp_block(
    data: &mut WpViewConfigData,
    categories: &[(String, String)],
) {
    let grid_layout = json!({ "badgeFields": ["sync-status"] });
    let default_layouts = json!({
        "table": { "layout": { "styles": { "author": { "width": "1%" } } } },
        "grid": { "layout": grid_layout }
    });
    let default_view = json!({
        "type": "grid",
        "perPage": 20,
        "titleField": "title",
        "mediaField": "preview",
        "fields": ["sync-status"],
        "filters": [],
        "layout": grid_layout
    });
    let mut view_list = vec![
        json!({ "title": "All patterns", "slug": "all-patterns" }),
        json!({ "title": "My patterns", "slug": "my-patterns" }),
    ];
    for (slug, label) in categories {
        view_list.push(json!({ "title": label, "slug": slug }));
    }
    let form = json!({
        "layout": { "type": "panel" },
        "fields": [
            { "id": "excerpt", "layout": { "type": "panel", "labelPosition": "top" } },
            { "id": "post-content-info", "layout": { "type": "regular", "labelPosition": "none" } },
            "sync-status",
            "revisions"
        ]
    });
    data.set(
        &json_to_map(json!({
            "default_view": default_view,
            "default_layouts": default_layouts,
            "view_list": view_list,
            "form": form
        })),
        1,
    );
}

/// `view-config.php::_wp_get_entity_view_config_posttype_wp_template_part( $data )`
pub fn _wp_get_entity_view_config_posttype_wp_template_part(
    data: &mut WpViewConfigData,
    areas: &[(String, String)],
) {
    let default_layouts = json!({
        "table": { "layout": { "styles": { "author": { "width": "1%" } } } },
        "grid": { "layout": [] }
    });
    let default_view = json!({
        "type": "grid",
        "perPage": 20,
        "titleField": "title",
        "mediaField": "preview",
        "fields": ["author"],
        "filters": [],
        "layout": []
    });
    let mut view_list = vec![json!({ "title": "All template parts", "slug": "all-parts" })];
    for (area, label) in areas {
        view_list.push(json!({
            "title": label,
            "slug": area,
            "view": {
                "filters": [{ "field": "area", "operator": "is", "value": area, "isLocked": true }]
            }
        }));
    }
    let form = json!({
        "layout": { "type": "panel" },
        "fields": [
            { "id": "last_edited_date", "layout": { "type": "panel", "labelPosition": "none" } },
            "revisions"
        ]
    });
    data.set(
        &json_to_map(json!({
            "default_view": default_view,
            "default_layouts": default_layouts,
            "view_list": view_list,
            "form": form
        })),
        1,
    );
}

/// `view-config.php::_wp_get_entity_view_config_posttype_wp_template( $data )`
pub fn _wp_get_entity_view_config_posttype_wp_template(
    data: &mut WpViewConfigData,
    authors: &[String],
) {
    let default_view = json!({
        "type": "grid",
        "perPage": 20,
        "sort": { "field": "title", "direction": "asc" },
        "titleField": "title",
        "descriptionField": "description",
        "mediaField": "preview",
        "fields": ["author", "active", "slug", "theme"],
        "filters": [],
        "showMedia": true
    });
    let default_layouts = json!({
        "table": { "showMedia": false },
        "grid": { "showMedia": true },
        "list": { "showMedia": false }
    });
    let mut view_list = vec![json!({ "title": "All templates", "slug": "all" })];
    for author in authors {
        view_list.push(json!({
            "title": author,
            "slug": author,
            "view": {
                "filters": [{ "field": "author", "operator": "is", "value": author, "isLocked": true }]
            }
        }));
    }
    let form = json!({
        "layout": { "type": "panel" },
        "fields": [
            { "id": "description", "layout": { "type": "panel", "labelPosition": "top" } },
            { "id": "description_readonly", "layout": { "type": "regular", "labelPosition": "none" } },
            { "id": "last_edited_date", "layout": { "type": "panel", "labelPosition": "none" } },
            "revisions",
            "posts_page_title",
            "posts_per_page",
            "default_comment_status"
        ]
    });
    data.set(
        &json_to_map(json!({
            "default_view": default_view,
            "default_layouts": default_layouts,
            "view_list": view_list,
            "form": form
        })),
        1,
    );
}

// ============================================================================
// 8. wp-includes/robots-template.php (3 functions)
// ============================================================================

fn apply_no_robots(robots: &mut BTreeMap<String, Value>, blog_public: bool) {
    robots.insert("noindex".to_string(), Value::Bool(true));
    if blog_public {
        robots.insert("follow".to_string(), Value::Bool(true));
    } else {
        robots.insert("nofollow".to_string(), Value::Bool(true));
    }
}

/// `robots-template.php::wp_robots_noindex_embeds( array $robots )`
pub fn wp_robots_noindex_embeds(
    mut robots: BTreeMap<String, Value>,
    is_embed: bool,
    blog_public: bool,
) -> BTreeMap<String, Value> {
    if is_embed {
        apply_no_robots(&mut robots, blog_public);
    }
    robots
}

/// `robots-template.php::wp_robots_noindex_search( array $robots )`
pub fn wp_robots_noindex_search(
    mut robots: BTreeMap<String, Value>,
    is_search: bool,
    blog_public: bool,
) -> BTreeMap<String, Value> {
    if is_search {
        apply_no_robots(&mut robots, blog_public);
    }
    robots
}

/// `robots-template.php::wp_robots_max_image_preview_large( array $robots )`
pub fn wp_robots_max_image_preview_large(
    mut robots: BTreeMap<String, Value>,
    blog_public: bool,
) -> BTreeMap<String, Value> {
    if blog_public {
        robots.insert(
            "max-image-preview".to_string(),
            Value::String(b"large".to_vec()),
        );
    }
    robots
}

// ============================================================================
// 9. wp-includes/view-transitions.php (2 functions)
// ============================================================================

/// `view-transitions.php::wp_enqueue_view_transitions_admin_css()`
pub fn wp_enqueue_view_transitions_admin_css(enqueued: &mut Vec<String>) {
    if !enqueued.iter().any(|h| h == "wp-view-transitions-admin") {
        enqueued.push("wp-view-transitions-admin".to_string());
    }
}

/// `view-transitions.php::wp_get_view_transitions_admin_css()`
pub fn wp_get_view_transitions_admin_css(wp_root: &Path, script_debug: bool) -> String {
    let affix = if script_debug { "" } else { ".min" };
    let path = wp_root.join(format!("wp-admin/css/view-transitions{affix}.css"));
    std::fs::read_to_string(path).unwrap_or_default()
}

// ============================================================================
// 10. wp-includes/json-schema.php (3 functions)
// ============================================================================

const REST_SCHEMA_KEYWORDS: &[&str] = &[
    "title",
    "description",
    "default",
    "type",
    "format",
    "enum",
    "items",
    "properties",
    "additionalProperties",
    "patternProperties",
    "minProperties",
    "maxProperties",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minLength",
    "maxLength",
    "pattern",
    "minItems",
    "maxItems",
    "uniqueItems",
    "anyOf",
    "oneOf",
];

/// `json-schema.php::wp_get_json_schema_allowed_keywords( string $schema_profile = 'rest-api' )`
pub fn wp_get_json_schema_allowed_keywords<C: HookContext>(
    ctx: &mut C,
    schema_profile: &str,
) -> Vec<String> {
    let mut kw: Vec<String> = if schema_profile == "draft-04" {
        let mut v = vec!["$schema".to_string(), "id".to_string(), "$ref".to_string()];
        v.extend(REST_SCHEMA_KEYWORDS.iter().map(|s| (*s).to_string()));
        v.extend(
            [
                "required",
                "allOf",
                "not",
                "definitions",
                "dependencies",
                "additionalItems",
            ]
            .iter()
            .map(|s| (*s).to_string()),
        );
        v
    } else {
        REST_SCHEMA_KEYWORDS
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    };
    let mut arr = PhpArray::new();
    for (i, s) in kw.iter().enumerate() {
        arr.insert(Key::Int(i as i64), Value::String(s.as_bytes().to_vec()));
    }
    let filtered = apply_filters(
        ctx,
        "wp_json_schema_allowed_keywords",
        Value::Array(arr),
        &[Value::String(schema_profile.as_bytes().to_vec())],
    );
    if let Value::Array(out) = filtered {
        kw = out.iter().map(|(_, v)| val_to_string(v)).collect();
    }
    kw
}

/// `json-schema.php::wp_prepare_json_schema_for_client( array $schema, string $schema_profile = 'draft-04' )`
pub fn wp_prepare_json_schema_for_client<C: HookContext>(
    ctx: &mut C,
    schema: &Map<String, Json>,
    schema_profile: &str,
) -> Map<String, Json> {
    let allowed: HashSet<String> = wp_get_json_schema_allowed_keywords(ctx, schema_profile)
        .into_iter()
        .collect();
    _wp_prepare_json_schema_for_client_with_allowed_keywords(schema, &allowed)
}

/// `json-schema.php::_wp_prepare_json_schema_for_client_with_allowed_keywords( array $schema, array $allowed_keywords )`
pub fn _wp_prepare_json_schema_for_client_with_allowed_keywords(
    schema: &Map<String, Json>,
    allowed: &HashSet<String>,
) -> Map<String, Json> {
    let mut out = Map::new();
    for (k, v) in schema {
        if allowed.contains(k) {
            out.insert(k.clone(), v.clone());
        }
    }
    if out.get("type").and_then(Json::as_str) == Some("object")
        && let Some(Json::Array(arr)) = out.get("default")
        && arr.is_empty()
    {
        out.insert("default".to_string(), Json::Object(Map::new()));
    }

    if let Some(Json::Object(props)) = out.get_mut("properties") {
        let has_req_arr =
            matches!(schema.get("required"), Some(Json::Array(_))) && allowed.contains("required");
        let mut required = Vec::new();
        for (prop_name, prop_val) in props.iter_mut() {
            if let Json::Object(prop_obj) = prop_val
                && let Some(Json::Bool(b)) = prop_obj.get("required").cloned()
            {
                if !has_req_arr && b {
                    required.push(Json::String(prop_name.clone()));
                }
                prop_obj.remove("required");
            }
        }
        if !has_req_arr && !required.is_empty() {
            out.insert("required".to_string(), Json::Array(required));
        }
    }

    if matches!(out.get("required"), Some(Json::Bool(_))) {
        out.remove("required");
    }

    for kw in [
        "properties",
        "patternProperties",
        "definitions",
        "dependencies",
    ] {
        if let Some(Json::Object(map)) = out.get_mut(kw) {
            for (_, child) in map.iter_mut() {
                if let Json::Object(child_obj) = child {
                    *child =
                        Json::Object(_wp_prepare_json_schema_for_client_with_allowed_keywords(
                            child_obj, allowed,
                        ));
                }
            }
        }
    }
    for kw in ["not", "additionalProperties", "additionalItems"] {
        if let Some(Json::Object(child_obj)) = out.get(kw).cloned() {
            out.insert(
                kw.to_string(),
                Json::Object(_wp_prepare_json_schema_for_client_with_allowed_keywords(
                    &child_obj, allowed,
                )),
            );
        }
    }
    if let Some(items_val) = out.get_mut("items") {
        match items_val {
            Json::Object(obj) => {
                *items_val = Json::Object(
                    _wp_prepare_json_schema_for_client_with_allowed_keywords(obj, allowed),
                );
            }
            Json::Array(arr) => {
                for item in arr.iter_mut() {
                    if let Json::Object(obj) = item {
                        *item = Json::Object(
                            _wp_prepare_json_schema_for_client_with_allowed_keywords(obj, allowed),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    for kw in ["anyOf", "oneOf", "allOf"] {
        if let Some(Json::Array(arr)) = out.get_mut(kw) {
            for item in arr.iter_mut() {
                if let Json::Object(obj) = item {
                    *item = Json::Object(_wp_prepare_json_schema_for_client_with_allowed_keywords(
                        obj, allowed,
                    ));
                }
            }
        }
    }
    out
}

// ============================================================================
// 11. wp-includes/abilities-api.php (6) + wp-includes/abilities.php (1)
// ============================================================================

/// Lightweight ability registration record.
#[derive(Debug, Clone, PartialEq)]
pub struct AbilityEntry {
    pub name: String,
    pub label: String,
    pub description: String,
    pub category: String,
    pub meta: Map<String, Json>,
}

/// Request-local Abilities registry backing `abilities-api.php` and `abilities.php`.
#[derive(Debug, Default, Clone)]
pub struct AbilitiesStore {
    pub abilities: BTreeMap<String, AbilityEntry>,
}

/// `abilities-api.php::wp_register_ability( string $name, array $args )`
pub fn wp_register_ability<C: HookContext>(
    ctx: &mut C,
    store: &mut AbilitiesStore,
    entry: AbilityEntry,
) -> Option<AbilityEntry> {
    if !ctx.hooks().doing_action(Some("wp_abilities_api_init")) {
        return None;
    }
    if store.abilities.contains_key(&entry.name) {
        return None;
    }
    store.abilities.insert(entry.name.clone(), entry.clone());
    Some(entry)
}

/// `abilities-api.php::wp_unregister_ability( string $name )`
pub fn wp_unregister_ability(store: &mut AbilitiesStore, name: &str) -> Option<AbilityEntry> {
    store.abilities.remove(name)
}

/// `abilities-api.php::wp_has_ability( string $name )`
pub fn wp_has_ability(store: &AbilitiesStore, name: &str) -> bool {
    store.abilities.contains_key(name)
}

/// `abilities-api.php::wp_get_ability( string $name )`
pub fn wp_get_ability<'a>(store: &'a AbilitiesStore, name: &str) -> Option<&'a AbilityEntry> {
    store.abilities.get(name)
}

/// `abilities-api.php::_wp_get_abilities_match_meta( array $meta, array $conditions )`
pub fn _wp_get_abilities_match_meta(
    meta: &Map<String, Json>,
    conditions: &Map<String, Json>,
) -> bool {
    for (k, cond) in conditions {
        let Some(actual) = meta.get(k) else {
            return false;
        };
        if let Json::Object(cond_obj) = cond {
            let Json::Object(actual_obj) = actual else {
                return false;
            };
            if !_wp_get_abilities_match_meta(actual_obj, cond_obj) {
                return false;
            }
        } else if actual != cond {
            return false;
        }
    }
    true
}

/// `abilities-api.php::wp_get_abilities( array $args = array() )`
pub fn wp_get_abilities<C: HookContext>(
    ctx: &mut C,
    store: &AbilitiesStore,
    category: Option<&str>,
    namespace: Option<&str>,
    meta: Option<&Map<String, Json>>,
) -> Vec<AbilityEntry> {
    let ns_prefix = namespace
        .filter(|s| !s.is_empty())
        .map(|s| format!("{}/", s.trim_end_matches('/')));
    let mut matched = Vec::new();
    for entry in store.abilities.values() {
        if let Some(cat) = category.filter(|s| !s.is_empty())
            && entry.category != cat
        {
            continue;
        }
        if let Some(ref ns) = ns_prefix
            && !entry.name.starts_with(ns)
        {
            continue;
        }
        if let Some(m) = meta.filter(|m| !m.is_empty())
            && !_wp_get_abilities_match_meta(&entry.meta, m)
        {
            continue;
        }
        let include = apply_filters(
            ctx,
            "wp_get_abilities_item_include",
            Value::Bool(true),
            &[Value::String(entry.name.as_bytes().to_vec())],
        )
        .to_bool();
        if include {
            matched.push(entry.clone());
        }
    }
    let _ = apply_filters(
        ctx,
        "wp_get_abilities_result",
        Value::Array(PhpArray::new()),
        &[],
    );
    matched
}

/// `abilities.php::wp_register_core_abilities()`
pub fn wp_register_core_abilities<C: HookContext>(ctx: &mut C, store: &mut AbilitiesStore) {
    let core_meta = || {
        let mut m = Map::new();
        m.insert(
            "annotations".to_string(),
            json!({ "readonly": true, "destructive": false, "idempotent": true }),
        );
        m.insert("public".to_string(), Json::Bool(true));
        m.insert("show_in_rest".to_string(), Json::Bool(true));
        m
    };
    let defs = [
        ("core/get-site-info", "Get Site Information", "site"),
        ("core/get-user-info", "Get User Information", "user"),
        ("core/get-environment-info", "Get Environment Info", "site"),
    ];
    for (name, label, cat) in defs {
        wp_register_ability(
            ctx,
            store,
            AbilityEntry {
                name: name.to_string(),
                label: label.to_string(),
                description: String::new(),
                category: cat.to_string(),
                meta: core_meta(),
            },
        );
    }
}

// ============================================================================
// 12. wp-includes/ai-client.php (2 functions)
// ============================================================================

/// `ai-client.php::wp_supports_ai()`
pub fn wp_supports_ai<C: HookContext>(ctx: &mut C, wp_ai_support_const: Option<bool>) -> bool {
    if wp_ai_support_const == Some(false) {
        return false;
    }
    apply_filters(ctx, "wp_supports_ai", Value::Bool(true), &[]).to_bool()
}

/// Minimal prompt builder handle returned by `wp_ai_client_prompt()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiPromptBuilder {
    pub prompt: Option<String>,
}

/// `ai-client.php::wp_ai_client_prompt( $prompt = null )`
pub fn wp_ai_client_prompt(prompt: Option<&str>) -> AiPromptBuilder {
    AiPromptBuilder {
        prompt: prompt.map(ToString::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::wp_update_https_migration_required as required;

    #[test]
    fn https_migration_required_only_for_the_https_version_of_home() {
        // The HTTPS version of the old URL: required unless the site is fresh.
        assert_eq!(
            required(false, "http://a.test", "https://a.test", false),
            Some(true)
        );
        assert_eq!(
            required(false, "http://a.test/", "https://a.test/", true),
            Some(false)
        );
        // Any other change resets the option.
        assert_eq!(
            required(false, "http://a.test", "https://b.test", false),
            None
        );
        assert_eq!(
            required(false, "https://a.test", "http://a.test", false),
            None
        );
        // Nothing happens while WordPress is being installed.
        assert_eq!(
            required(true, "http://a.test", "https://a.test", false),
            None
        );
    }
}
