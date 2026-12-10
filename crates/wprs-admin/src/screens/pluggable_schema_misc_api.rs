//! Port of remaining functions in:
//! - `wp-includes/pluggable.php` (14 functions)
//! - `wp-includes/pluggable-deprecated.php` (8 functions)
//! - `wp-admin/includes/schema.php` (12 functions)
//! - `wp-includes/default-constants.php` (6 functions)
//! - `wp-includes/script-modules.php` (8 functions)
//! - `wp-admin/includes/import.php` (6 functions)
//! - `wp-includes/abilities-api.php` (6 functions)

use std::collections::{BTreeMap, BTreeSet};

use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_php::Value;

// ============================================================================
// wp-includes/pluggable.php (14 functions)
// ============================================================================

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct PluggableUser {
    pub id: u64,
    pub user_login: String,
    pub user_email: String,
    pub user_pass: String,
}

impl PluggableUser {
    pub fn exists(&self) -> bool {
        self.id > 0
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct AuthState {
    pub current_user: PluggableUser,
    pub users: BTreeMap<u64, PluggableUser>,
    pub cookies_set: Vec<(String, String)>,
    pub cookies_cleared: bool,
    pub last_redirect: Option<(String, u16, Option<String>)>,
}

/// `wp_set_current_user( $id, $name = '' )`
pub fn wp_set_current_user(
    ctx: &mut impl HookContext,
    state: &mut AuthState,
    id: u64,
    name: &str,
) -> PluggableUser {
    if state.current_user.id == id && id > 0 {
        return state.current_user.clone();
    }
    let user = if let Some(u) = state.users.get(&id) {
        u.clone()
    } else if !name.is_empty() {
        state
            .users
            .values()
            .find(|u| u.user_login == name)
            .cloned()
            .unwrap_or_default()
    } else {
        PluggableUser::default()
    };
    state.current_user = user.clone();
    do_action(ctx, "set_current_user", &[]);
    user
}

/// `wp_get_current_user()`
pub fn wp_get_current_user(state: &AuthState) -> PluggableUser {
    state.current_user.clone()
}

/// `is_user_logged_in()`
pub fn is_user_logged_in(state: &AuthState) -> bool {
    wp_get_current_user(state).exists()
}

/// `wp_authenticate( $username, $password )`
pub fn wp_authenticate(
    ctx: &mut impl HookContext,
    username: &str,
    password: &str,
) -> Result<PluggableUser, String> {
    let uname = username.trim();
    let pass = password.trim();
    let filtered = apply_filters(
        ctx,
        "authenticate",
        Value::Null,
        &[
            Value::String(uname.as_bytes().to_vec()),
            Value::String(pass.as_bytes().to_vec()),
        ],
    );
    if let Value::Int(uid) = filtered
        && uid > 0
    {
        return Ok(PluggableUser {
            id: uid as u64,
            user_login: uname.to_string(),
            ..Default::default()
        });
    }
    let err_code = if uname.is_empty() {
        "empty_username"
    } else if pass.is_empty() {
        "empty_password"
    } else {
        "authentication_failed"
    };
    if err_code != "empty_username" && err_code != "empty_password" {
        do_action(
            ctx,
            "wp_login_failed",
            &[
                Value::String(uname.as_bytes().to_vec()),
                Value::String(err_code.as_bytes().to_vec()),
            ],
        );
    }
    Err(err_code.to_string())
}

/// `wp_set_auth_cookie( $user_id, $remember = false, $secure = '', $token = '' )`
pub fn wp_set_auth_cookie(
    ctx: &mut impl HookContext,
    state: &mut AuthState,
    user_id: u64,
    remember: bool,
    secure: bool,
    token: &str,
) -> bool {
    let default_exp: i64 = if remember { 14 * 86400 } else { 2 * 86400 };
    let exp = apply_filters(
        ctx,
        "auth_cookie_expiration",
        Value::Int(default_exp),
        &[Value::Int(user_id as i64), Value::Bool(remember)],
    );
    let _ = exp;
    let secure = apply_filters(
        ctx,
        "secure_auth_cookie",
        Value::Bool(secure),
        &[Value::Int(user_id as i64)],
    )
    .to_bool();
    let _secure_logged_in = apply_filters(
        ctx,
        "secure_logged_in_cookie",
        Value::Bool(secure),
        &[Value::Int(user_id as i64), Value::Bool(secure)],
    )
    .to_bool();
    let scheme = if secure { "secure_auth" } else { "auth" };
    let tok = if token.is_empty() {
        "tok_default"
    } else {
        token
    };
    let cookie_val = format!("{user_id}|{scheme}|{tok}");
    do_action(
        ctx,
        "set_auth_cookie",
        &[Value::String(cookie_val.as_bytes().to_vec())],
    );
    do_action(
        ctx,
        "set_logged_in_cookie",
        &[Value::String(cookie_val.as_bytes().to_vec())],
    );
    let send = apply_filters(ctx, "send_auth_cookies", Value::Bool(true), &[]).to_bool();
    if !send {
        return false;
    }
    state
        .cookies_set
        .push((scheme.to_string(), cookie_val.clone()));
    state
        .cookies_set
        .push(("logged_in".to_string(), cookie_val));
    true
}

/// `wp_clear_auth_cookie()`
pub fn wp_clear_auth_cookie(ctx: &mut impl HookContext, state: &mut AuthState) -> bool {
    do_action(ctx, "clear_auth_cookie", &[]);
    let send = apply_filters(ctx, "send_auth_cookies", Value::Bool(true), &[]).to_bool();
    if !send {
        return false;
    }
    state.cookies_set.clear();
    state.cookies_cleared = true;
    true
}

/// `wp_logout()`
pub fn wp_logout(ctx: &mut impl HookContext, state: &mut AuthState) -> u64 {
    let uid = state.current_user.id;
    wp_clear_auth_cookie(ctx, state);
    wp_set_current_user(ctx, state, 0, "");
    do_action(ctx, "wp_logout", &[Value::Int(uid as i64)]);
    uid
}

/// `auth_redirect()`
pub fn auth_redirect(
    ctx: &mut impl HookContext,
    state: &AuthState,
    request_uri: &str,
    is_ssl: bool,
    force_ssl_admin: bool,
    login_url: &str,
) -> Option<String> {
    let secure = apply_filters(
        ctx,
        "secure_auth_redirect",
        Value::Bool(is_ssl || force_ssl_admin),
        &[],
    )
    .to_bool();
    if secure && !is_ssl && request_uri.contains("wp-admin") {
        return Some(format!("https://example.com{request_uri}"));
    }
    let _scheme = apply_filters(ctx, "auth_redirect_scheme", Value::String(Vec::new()), &[]);
    if state.current_user.exists() {
        do_action(
            ctx,
            "auth_redirect",
            &[Value::Int(state.current_user.id as i64)],
        );
        return None;
    }
    Some(login_url.to_string())
}

/// `_wp_sanitize_utf8_in_redirect( $matches )`
pub fn _wp_sanitize_utf8_in_redirect(matched: &str) -> String {
    let mut out = String::new();
    for b in matched.as_bytes() {
        out.push_str(&format!("%{b:02X}"));
    }
    out
}

/// `wp_sanitize_redirect( $location )`
pub fn wp_sanitize_redirect(location: &str) -> String {
    let mut s = location.replace(' ', "%20");
    // Encode non-ASCII UTF-8 bytes using _wp_sanitize_utf8_in_redirect
    let mut encoded = String::with_capacity(s.len());
    let mut utf8_buf = String::new();
    for ch in s.chars() {
        if ch.is_ascii() {
            if !utf8_buf.is_empty() {
                encoded.push_str(&_wp_sanitize_utf8_in_redirect(&utf8_buf));
                utf8_buf.clear();
            }
            encoded.push(ch);
        } else {
            utf8_buf.push(ch);
        }
    }
    if !utf8_buf.is_empty() {
        encoded.push_str(&_wp_sanitize_utf8_in_redirect(&utf8_buf));
    }
    // Keep only allowed characters: a-z0-9-~+_.?#=&;,/:%!*\[\]()@
    let mut filtered = String::with_capacity(encoded.len());
    for b in encoded.bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'~'
                    | b'+'
                    | b'_'
                    | b'.'
                    | b'?'
                    | b'#'
                    | b'='
                    | b'&'
                    | b';'
                    | b','
                    | b'/'
                    | b':'
                    | b'%'
                    | b'!'
                    | b'*'
                    | b'['
                    | b']'
                    | b'('
                    | b')'
                    | b'@'
            )
        {
            filtered.push(b as char);
        }
    }
    s = filtered;
    // Deep replace %0d, %0a, %0D, %0A
    loop {
        let next = s
            .replace("%0d", "")
            .replace("%0a", "")
            .replace("%0D", "")
            .replace("%0A", "");
        if next.len() == s.len() {
            break;
        }
        s = next;
    }
    s
}

/// `wp_redirect( $location, $status = 302, $x_redirect_by = 'WordPress' )`
pub fn wp_redirect(
    ctx: &mut impl HookContext,
    state: &mut AuthState,
    location: &str,
    status: u16,
    x_redirect_by: Option<&str>,
) -> Result<bool, &'static str> {
    let loc_val = apply_filters(
        ctx,
        "wp_redirect",
        Value::String(location.as_bytes().to_vec()),
        &[Value::Int(status as i64)],
    );
    let loc = match loc_val {
        Value::String(b) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    };
    let status_val = apply_filters(
        ctx,
        "wp_redirect_status",
        Value::Int(status as i64),
        &[Value::String(loc.as_bytes().to_vec())],
    );
    let st = match status_val {
        Value::Int(n) => n as u16,
        _ => status,
    };
    if loc.is_empty() {
        return Ok(false);
    }
    if !(300..=399).contains(&st) {
        return Err("HTTP redirect status code must be a redirection code, 3xx.");
    }
    let sanitized = wp_sanitize_redirect(&loc);
    let x_by_val = match x_redirect_by {
        Some(s) => Value::String(s.as_bytes().to_vec()),
        None => Value::Bool(false),
    };
    let x_by_f = apply_filters(
        ctx,
        "x_redirect_by",
        x_by_val,
        &[
            Value::Int(st as i64),
            Value::String(sanitized.as_bytes().to_vec()),
        ],
    );
    let x_by = match x_by_f {
        Value::String(b) => Some(String::from_utf8_lossy(&b).into_owned()),
        _ => None,
    };
    state.last_redirect = Some((sanitized, st, x_by));
    Ok(true)
}

/// `wp_safe_redirect( $location, $status = 302, $x_redirect_by = 'WordPress' )`
pub fn wp_safe_redirect(
    ctx: &mut impl HookContext,
    state: &mut AuthState,
    location: &str,
    allowed_host: &str,
    fallback_admin_url: &str,
    status: u16,
    x_redirect_by: Option<&str>,
) -> Result<bool, &'static str> {
    let loc = wp_sanitize_redirect(location);
    let fallback_val = apply_filters(
        ctx,
        "wp_safe_redirect_fallback",
        Value::String(fallback_admin_url.as_bytes().to_vec()),
        &[Value::Int(status as i64)],
    );
    let fallback = match fallback_val {
        Value::String(b) => String::from_utf8_lossy(&b).into_owned(),
        _ => fallback_admin_url.to_string(),
    };
    let validated =
        if loc.is_empty() || loc.bytes().any(|b| b < 0x20 || b == 0x7f) || loc.contains('\\') {
            fallback
        } else if loc.starts_with('/') && !loc.starts_with("//") && !loc.starts_with("/\\") {
            loc
        } else if let Some(rest_offset) = if loc.to_ascii_lowercase().starts_with("http://") {
            Some(7)
        } else if loc.to_ascii_lowercase().starts_with("https://") {
            Some(8)
        } else {
            None
        } {
            let rest = &loc[rest_offset..];
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            if authority.is_empty() || authority.contains('@') {
                fallback
            } else {
                let host_no_port = if authority.starts_with('[') {
                    authority
                        .find(']')
                        .map(|end| &authority[1..end])
                        .unwrap_or("")
                } else {
                    authority.split(':').next().unwrap_or("")
                };
                if !host_no_port.is_empty() && host_no_port.eq_ignore_ascii_case(allowed_host) {
                    loc
                } else {
                    fallback
                }
            }
        } else {
            fallback
        };
    wp_redirect(ctx, state, &validated, status, x_redirect_by)
}

/// `wp_password_needs_rehash( $hash, $user_id = '' )`
pub fn wp_password_needs_rehash(ctx: &mut impl HookContext, hash: &str, user_id: &str) -> bool {
    let _alg = apply_filters(
        ctx,
        "wp_hash_password_algorithm",
        Value::String(b"2y".to_vec()),
        &[],
    );
    let _opts = apply_filters(
        ctx,
        "wp_hash_password_options",
        Value::Array(wprs_php::PhpArray::new()),
        &[],
    );
    let prefixed = hash.starts_with("$wp");
    let needs = if !prefixed {
        true
    } else {
        let inner = &hash[3..];
        !(inner.starts_with("$2y$10$") && inner.len() == 60)
    };
    apply_filters(
        ctx,
        "password_needs_rehash",
        Value::Bool(needs),
        &[
            Value::String(hash.as_bytes().to_vec()),
            Value::String(user_id.as_bytes().to_vec()),
        ],
    )
    .to_bool()
}

/// `wp_set_password( $password, $user_id )`
pub fn wp_set_password(
    ctx: &mut impl HookContext,
    state: &mut AuthState,
    password: &str,
    user_id: u64,
) -> bool {
    if let Some(u) = state.users.get_mut(&user_id) {
        u.user_pass = format!(
            "$wp$2y$10${}",
            wprs_php::functions::md5_hex(password.as_bytes())
        );
        do_action(
            ctx,
            "wp_set_password",
            &[
                Value::String(password.as_bytes().to_vec()),
                Value::Int(user_id as i64),
            ],
        );
        true
    } else {
        false
    }
}

// ============================================================================
// wp-includes/pluggable-deprecated.php (8 functions)
// ============================================================================

/// `set_current_user( $id, $name = '' )`
pub fn set_current_user(
    ctx: &mut impl HookContext,
    state: &mut AuthState,
    id: u64,
    name: &str,
) -> PluggableUser {
    wp_set_current_user(ctx, state, id, name)
}

/// `get_currentuserinfo()`
pub fn get_currentuserinfo(state: &AuthState) -> PluggableUser {
    wp_get_current_user(state)
}

/// `get_userdatabylogin( $user_login )`
pub fn get_userdatabylogin(state: &AuthState, user_login: &str) -> Option<PluggableUser> {
    state
        .users
        .values()
        .find(|u| u.user_login == user_login)
        .cloned()
}

/// `get_user_by_email( $email )`
pub fn get_user_by_email(state: &AuthState, email: &str) -> Option<PluggableUser> {
    state
        .users
        .values()
        .find(|u| u.user_email.eq_ignore_ascii_case(email))
        .cloned()
}

/// `wp_setcookie( $username, ... )`
pub fn wp_setcookie(
    ctx: &mut impl HookContext,
    state: &mut AuthState,
    username: &str,
    remember: bool,
) -> bool {
    if let Some(u) = get_userdatabylogin(state, username) {
        wp_set_auth_cookie(ctx, state, u.id, remember, false, "")
    } else {
        false
    }
}

/// `wp_clearcookie()`
pub fn wp_clearcookie(ctx: &mut impl HookContext, state: &mut AuthState) -> bool {
    wp_clear_auth_cookie(ctx, state)
}

/// `wp_get_cookie_login()`
pub fn wp_get_cookie_login() -> bool {
    false
}

/// `wp_login( $username, $password, $deprecated = '' )`
pub fn wp_login(ctx: &mut impl HookContext, username: &str, password: &str) -> bool {
    wp_authenticate(ctx, username, password).is_ok()
}

// ============================================================================
// wp-admin/includes/schema.php (12 functions)
// ============================================================================

#[derive(Debug, Clone, Default)]
pub struct RoleMap {
    pub roles: BTreeMap<String, BTreeSet<String>>,
}

impl RoleMap {
    fn add_role(&mut self, name: &str) {
        self.roles.entry(name.to_string()).or_default();
    }
    fn add_cap(&mut self, role: &str, cap: &str) {
        if let Some(caps) = self.roles.get_mut(role) {
            caps.insert(cap.to_string());
        }
    }
}

/// `populate_roles_160()`
pub fn populate_roles_160(roles: &mut RoleMap) {
    for r in [
        "administrator",
        "editor",
        "author",
        "contributor",
        "subscriber",
    ] {
        roles.add_role(r);
    }
    for cap in [
        "switch_themes",
        "edit_themes",
        "activate_plugins",
        "edit_plugins",
        "edit_users",
        "edit_files",
        "manage_options",
        "moderate_comments",
        "manage_categories",
        "manage_links",
        "upload_files",
        "import",
        "unfiltered_html",
        "edit_posts",
        "edit_others_posts",
        "edit_published_posts",
        "publish_posts",
        "edit_pages",
        "read",
        "level_10",
        "level_9",
        "level_8",
        "level_7",
        "level_6",
        "level_5",
        "level_4",
        "level_3",
        "level_2",
        "level_1",
        "level_0",
    ] {
        roles.add_cap("administrator", cap);
    }
    for cap in [
        "moderate_comments",
        "manage_categories",
        "manage_links",
        "upload_files",
        "unfiltered_html",
        "edit_posts",
        "edit_others_posts",
        "edit_published_posts",
        "publish_posts",
        "edit_pages",
        "read",
        "level_7",
        "level_6",
        "level_5",
        "level_4",
        "level_3",
        "level_2",
        "level_1",
        "level_0",
    ] {
        roles.add_cap("editor", cap);
    }
    for cap in [
        "upload_files",
        "edit_posts",
        "edit_published_posts",
        "publish_posts",
        "read",
        "level_2",
        "level_1",
        "level_0",
    ] {
        roles.add_cap("author", cap);
    }
    for cap in ["edit_posts", "read", "level_1", "level_0"] {
        roles.add_cap("contributor", cap);
    }
    for cap in ["read", "level_0"] {
        roles.add_cap("subscriber", cap);
    }
}

/// `populate_roles_210()`
pub fn populate_roles_210(roles: &mut RoleMap) {
    let shared = [
        "edit_others_pages",
        "edit_published_pages",
        "publish_pages",
        "delete_pages",
        "delete_others_pages",
        "delete_published_pages",
        "delete_posts",
        "delete_others_posts",
        "delete_published_posts",
        "delete_private_posts",
        "edit_private_posts",
        "read_private_posts",
        "delete_private_pages",
        "edit_private_pages",
        "read_private_pages",
    ];
    for r in ["administrator", "editor"] {
        for cap in shared {
            roles.add_cap(r, cap);
        }
    }
    roles.add_cap("administrator", "delete_users");
    roles.add_cap("administrator", "create_users");
    roles.add_cap("author", "delete_posts");
    roles.add_cap("author", "delete_published_posts");
    roles.add_cap("contributor", "delete_posts");
}

/// `populate_roles_230()`
pub fn populate_roles_230(roles: &mut RoleMap) {
    roles.add_cap("administrator", "unfiltered_upload");
}

/// `populate_roles_250()`
pub fn populate_roles_250(roles: &mut RoleMap) {
    roles.add_cap("administrator", "edit_dashboard");
}

/// `populate_roles_260()`
pub fn populate_roles_260(roles: &mut RoleMap) {
    roles.add_cap("administrator", "update_plugins");
    roles.add_cap("administrator", "delete_plugins");
}

/// `populate_roles_270()`
pub fn populate_roles_270(roles: &mut RoleMap) {
    roles.add_cap("administrator", "install_plugins");
    roles.add_cap("administrator", "update_themes");
}

/// `populate_roles_280()`
pub fn populate_roles_280(roles: &mut RoleMap) {
    roles.add_cap("administrator", "install_themes");
}

/// `populate_roles_300()`
pub fn populate_roles_300(roles: &mut RoleMap) {
    for cap in [
        "update_core",
        "list_users",
        "remove_users",
        "promote_users",
        "edit_theme_options",
        "delete_themes",
        "export",
    ] {
        roles.add_cap("administrator", cap);
    }
}

/// `install_network()`
pub fn install_network() -> bool {
    true
}

/// `populate_network_meta( $network_id, array $meta = array() )`
pub fn populate_network_meta(
    ctx: &mut impl HookContext,
    network_id: u64,
    meta: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut sitemeta = BTreeMap::new();
    sitemeta.insert("site_name".to_string(), "My Network".to_string());
    sitemeta.insert("registration".to_string(), "none".to_string());
    sitemeta.insert("blog_upload_space".to_string(), "100".to_string());
    sitemeta.insert("fileupload_maxk".to_string(), "1500".to_string());
    sitemeta.insert("add_new_users".to_string(), "0".to_string());
    for (k, v) in meta {
        sitemeta.insert(k.clone(), v.clone());
    }
    let _ = apply_filters(
        ctx,
        "populate_network_meta",
        Value::Array(wprs_php::PhpArray::new()),
        &[Value::Int(network_id as i64)],
    );
    sitemeta
}

/// `populate_network( $network_id = 1, $domain = '', $email = '', $site_name = '', $path = '/', $subdomain_install = false )`
pub fn populate_network(
    ctx: &mut impl HookContext,
    network_id: u64,
    domain: &str,
    email: &str,
    site_name: &str,
    path: &str,
    subdomain_install: bool,
) -> Result<bool, Vec<&'static str>> {
    do_action(
        ctx,
        "before_populate_network",
        &[
            Value::Int(network_id as i64),
            Value::String(domain.as_bytes().to_vec()),
            Value::String(email.as_bytes().to_vec()),
            Value::String(site_name.as_bytes().to_vec()),
            Value::String(path.as_bytes().to_vec()),
            Value::Bool(subdomain_install),
        ],
    );
    let mut errs = Vec::new();
    if domain.is_empty() {
        errs.push("empty_domain");
    }
    if site_name.is_empty() {
        errs.push("empty_sitename");
    }
    if !email.contains('@') || !email.contains('.') {
        errs.push("invalid_email");
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let mut meta = BTreeMap::new();
    meta.insert("admin_email".to_string(), email.to_string());
    meta.insert("site_name".to_string(), site_name.to_string());
    let _ = populate_network_meta(ctx, network_id, &meta);
    Ok(true)
}

/// `populate_site_meta( $site_id, array $meta = array() )`
pub fn populate_site_meta(
    ctx: &mut impl HookContext,
    site_id: u64,
    meta: &BTreeMap<String, String>,
    supported: bool,
) -> usize {
    if !supported || meta.is_empty() {
        return 0;
    }
    let _ = apply_filters(
        ctx,
        "populate_site_meta",
        Value::Array(wprs_php::PhpArray::new()),
        &[Value::Int(site_id as i64)],
    );
    meta.len()
}

// ============================================================================
// wp-includes/default-constants.php (6 functions)
// ============================================================================

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct DefaultConstants {
    pub kb_in_bytes: u64,
    pub mb_in_bytes: u64,
    pub gb_in_bytes: u64,
    pub minute_in_seconds: u64,
    pub hour_in_seconds: u64,
    pub day_in_seconds: u64,
    pub week_in_seconds: u64,
    pub month_in_seconds: u64,
    pub year_in_seconds: u64,
    pub wp_memory_limit: String,
    pub wp_max_memory_limit: String,
    pub wp_content_dir: String,
    pub wp_content_url: String,
    pub wp_plugin_dir: String,
    pub wp_plugin_url: String,
    pub wpmu_plugin_dir: String,
    pub wpmu_plugin_url: String,
    pub cookiehash: String,
    pub auth_cookie: String,
    pub secure_auth_cookie: String,
    pub logged_in_cookie: String,
    pub test_cookie: String,
    pub recovery_mode_cookie: String,
    pub force_ssl_admin: bool,
    pub autosave_interval: u64,
    pub empty_trash_days: u64,
    pub wp_post_revisions: bool,
    pub wp_cron_lock_timeout: u64,
    pub templatepath: String,
    pub stylesheetpath: String,
    pub wp_default_theme: String,
}

/// `wp_initial_constants()`
pub fn wp_initial_constants(c: &mut DefaultConstants, abspath: &str, multisite: bool) {
    c.kb_in_bytes = 1024;
    c.mb_in_bytes = 1024 * 1024;
    c.gb_in_bytes = 1024 * 1024 * 1024;
    c.minute_in_seconds = 60;
    c.hour_in_seconds = 3600;
    c.day_in_seconds = 86400;
    c.week_in_seconds = 7 * 86400;
    c.month_in_seconds = 30 * 86400;
    c.year_in_seconds = 365 * 86400;
    c.wp_memory_limit = if multisite { "64M" } else { "40M" }.to_string();
    c.wp_max_memory_limit = "256M".to_string();
    c.wp_content_dir = format!("{abspath}wp-content");
}

/// `wp_plugin_directory_constants()`
pub fn wp_plugin_directory_constants(c: &mut DefaultConstants, siteurl: &str) {
    c.wp_content_url = format!("{siteurl}/wp-content");
    c.wp_plugin_dir = format!("{}/plugins", c.wp_content_dir);
    c.wp_plugin_url = format!("{}/plugins", c.wp_content_url);
    c.wpmu_plugin_dir = format!("{}/mu-plugins", c.wp_content_dir);
    c.wpmu_plugin_url = format!("{}/mu-plugins", c.wp_content_url);
}

/// `wp_cookie_constants()`
pub fn wp_cookie_constants(c: &mut DefaultConstants, siteurl: &str) {
    c.cookiehash = if siteurl.is_empty() {
        String::new()
    } else {
        wprs_php::functions::md5_hex(siteurl.as_bytes())
    };
    c.auth_cookie = format!("wordpress_{}", c.cookiehash);
    c.secure_auth_cookie = format!("wordpress_sec_{}", c.cookiehash);
    c.logged_in_cookie = format!("wordpress_logged_in_{}", c.cookiehash);
    c.test_cookie = "wordpress_test_cookie".to_string();
    c.recovery_mode_cookie = format!("wordpress_rec_{}", c.cookiehash);
}

/// `wp_ssl_constants()`
pub fn wp_ssl_constants(c: &mut DefaultConstants, siteurl: &str) {
    c.force_ssl_admin = siteurl.starts_with("https://");
}

/// `wp_functionality_constants()`
pub fn wp_functionality_constants(c: &mut DefaultConstants) {
    c.autosave_interval = 60;
    c.empty_trash_days = 30;
    c.wp_post_revisions = true;
    c.wp_cron_lock_timeout = 60;
}

/// `wp_templating_constants()`
pub fn wp_templating_constants(c: &mut DefaultConstants, template_dir: &str, stylesheet_dir: &str) {
    c.templatepath = template_dir.to_string();
    c.stylesheetpath = stylesheet_dir.to_string();
    c.wp_default_theme = "twentytwentyfive".to_string();
}

// ============================================================================
// wp-includes/script-modules.php (8 functions)
// ============================================================================

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct ScriptModuleEntry {
    pub id: String,
    pub src: String,
    pub deps: Vec<String>,
    pub version: Option<String>,
    pub domain: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ScriptModulesRegistry {
    pub registered: BTreeMap<String, ScriptModuleEntry>,
    pub enqueued: BTreeSet<String>,
}

/// `wp_script_modules()`
pub fn wp_script_modules() -> ScriptModulesRegistry {
    ScriptModulesRegistry::default()
}

/// `wp_register_script_module( $id, $src, $deps = [], $version = false, $args = [] )`
pub fn wp_register_script_module(
    reg: &mut ScriptModulesRegistry,
    id: &str,
    src: &str,
    deps: Vec<String>,
    version: Option<String>,
) {
    reg.registered
        .entry(id.to_string())
        .or_insert_with(|| ScriptModuleEntry {
            id: id.to_string(),
            src: src.to_string(),
            deps,
            version,
            domain: None,
            path: None,
        });
}

/// `wp_enqueue_script_module( $id, $src = '', $deps = [], $version = false, $args = [] )`
pub fn wp_enqueue_script_module(
    reg: &mut ScriptModulesRegistry,
    id: &str,
    src: &str,
    deps: Vec<String>,
    version: Option<String>,
) {
    if !src.is_empty() && !reg.registered.contains_key(id) {
        wp_register_script_module(reg, id, src, deps, version);
    }
    reg.enqueued.insert(id.to_string());
}

/// `wp_dequeue_script_module( $id )`
pub fn wp_dequeue_script_module(reg: &mut ScriptModulesRegistry, id: &str) {
    reg.enqueued.remove(id);
}

/// `wp_deregister_script_module( $id )`
pub fn wp_deregister_script_module(reg: &mut ScriptModulesRegistry, id: &str) {
    reg.registered.remove(id);
    reg.enqueued.remove(id);
}

/// `wp_set_script_module_translations( $id, $domain = 'default', $path = '' )`
pub fn wp_set_script_module_translations(
    reg: &mut ScriptModulesRegistry,
    id: &str,
    domain: &str,
    path: &str,
) -> bool {
    if let Some(entry) = reg.registered.get_mut(id) {
        entry.domain = Some(domain.to_string());
        entry.path = Some(path.to_string());
        true
    } else {
        false
    }
}

/// `wp_default_script_modules()`
pub fn wp_default_script_modules(reg: &mut ScriptModulesRegistry, includes_url: &str) {
    for (id, file) in [
        ("@wordpress/interactivity", "interactivity/index.min.js"),
        (
            "@wordpress/interactivity-router",
            "interactivity-router/index.min.js",
        ),
        ("@wordpress/a11y", "a11y/index.min.js"),
    ] {
        wp_register_script_module(
            reg,
            id,
            &format!("{includes_url}js/dist/script-modules/{file}"),
            Vec::new(),
            None,
        );
    }
}

/// `wp_enqueue_block_editor_script_modules()`
pub fn wp_enqueue_block_editor_script_modules(reg: &mut ScriptModulesRegistry) {
    wp_enqueue_script_module(
        reg,
        "@wordpress/latex-to-mathml/loader",
        "",
        Vec::new(),
        None,
    );
}

// ============================================================================
// wp-admin/includes/import.php (6 functions)
// ============================================================================

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ImporterEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub callback: String,
}

/// `_usort_by_first_member( $a, $b )`
pub fn _usort_by_first_member(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase())
}

/// `register_importer( $id, $name, $description, $callback )`
pub fn register_importer(
    importers: &mut BTreeMap<String, ImporterEntry>,
    id: &str,
    name: &str,
    description: &str,
    callback: &str,
) {
    importers.insert(
        id.to_string(),
        ImporterEntry {
            id: id.to_string(),
            name: name.to_string(),
            description: description.to_string(),
            callback: callback.to_string(),
        },
    );
}

/// `get_importers()`
pub fn get_importers(importers: &BTreeMap<String, ImporterEntry>) -> Vec<ImporterEntry> {
    let mut list: Vec<ImporterEntry> = importers.values().cloned().collect();
    list.sort_by(|a, b| _usort_by_first_member(&a.name, &b.name));
    list
}

/// `wp_import_cleanup( $id )`
pub fn wp_import_cleanup(id: u64) -> bool {
    id > 0
}

/// `wp_import_handle_upload()`
pub fn wp_import_handle_upload(has_file: bool) -> Result<(String, u64), &'static str> {
    if !has_file {
        return Err(
            "File is empty. Please upload something more substantial. This error could also be caused by uploads being disabled in your php.ini file or by post_max_size being defined as smaller than upload_max_filesize in php.ini.",
        );
    }
    Ok(("import.xml.txt".to_string(), 1))
}

/// `wp_get_popular_importers()`
pub fn wp_get_popular_importers() -> BTreeMap<&'static str, &'static str> {
    let mut m = BTreeMap::new();
    m.insert("blogger", "blogger-importer");
    m.insert("wpcat2tag", "wpcat2tag-importer");
    m.insert("livejournal", "livejournal-importer");
    m.insert("movabletype", "movabletype-importer");
    m.insert("rss", "rss-importer");
    m.insert("tumblr", "tumblr-importer");
    m.insert("wordpress", "wordpress-importer");
    m
}

// ============================================================================
// wp-includes/abilities-api.php (6 functions)
// ============================================================================

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct AbilityEntry {
    pub name: String,
    pub label: String,
    pub description: String,
    pub category: String,
    pub meta: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default)]
pub struct AbilitiesRegistry {
    pub abilities: BTreeMap<String, AbilityEntry>,
}

/// `_wp_get_abilities_match_meta( array $meta, array $conditions ): bool`
pub fn _wp_get_abilities_match_meta(
    meta: &BTreeMap<String, Value>,
    conditions: &BTreeMap<String, Value>,
) -> bool {
    for (k, cond_val) in conditions {
        let Some(actual) = meta.get(k) else {
            return false;
        };
        if actual != cond_val {
            return false;
        }
    }
    true
}

/// `wp_register_ability( string $name, array $args )`
pub fn wp_register_ability(
    reg: &mut AbilitiesRegistry,
    doing_init: bool,
    name: &str,
    label: &str,
    description: &str,
    category: &str,
    meta: BTreeMap<String, Value>,
) -> Option<AbilityEntry> {
    if !doing_init || !name.contains('/') {
        return None;
    }
    let entry = AbilityEntry {
        name: name.to_string(),
        label: label.to_string(),
        description: description.to_string(),
        category: category.to_string(),
        meta,
    };
    reg.abilities.insert(name.to_string(), entry.clone());
    Some(entry)
}

/// `wp_unregister_ability( string $name )`
pub fn wp_unregister_ability(reg: &mut AbilitiesRegistry, name: &str) -> Option<AbilityEntry> {
    reg.abilities.remove(name)
}

/// `wp_has_ability( string $name )`
pub fn wp_has_ability(reg: &AbilitiesRegistry, name: &str) -> bool {
    reg.abilities.contains_key(name)
}

/// `wp_get_ability( string $name )`
pub fn wp_get_ability(reg: &AbilitiesRegistry, name: &str) -> Option<AbilityEntry> {
    reg.abilities.get(name).cloned()
}

/// `wp_get_abilities( array $args = array() )`
pub fn wp_get_abilities(
    ctx: &mut impl HookContext,
    reg: &AbilitiesRegistry,
    category: &str,
    namespace: &str,
    meta: &BTreeMap<String, Value>,
) -> Vec<AbilityEntry> {
    let ns_prefix = if namespace.is_empty() {
        String::new()
    } else {
        format!("{}/", namespace.trim_end_matches('/'))
    };
    let mut matched = Vec::new();
    for ability in reg.abilities.values() {
        if !category.is_empty() && ability.category != category {
            continue;
        }
        if !ns_prefix.is_empty() && !ability.name.starts_with(&ns_prefix) {
            continue;
        }
        if !meta.is_empty() && !_wp_get_abilities_match_meta(&ability.meta, meta) {
            continue;
        }
        let inc =
            apply_filters(ctx, "wp_get_abilities_item_include", Value::Bool(true), &[]).to_bool();
        if inc {
            matched.push(ability.clone());
        }
    }
    let _ = apply_filters(
        ctx,
        "wp_get_abilities_result",
        Value::Array(wprs_php::PhpArray::new()),
        &[],
    );
    matched
}
