//! Port of the 14 remaining functions in `wp-includes/pluggable.php`:
//! `wp_set_current_user`, `wp_get_current_user`, `is_user_logged_in`,
//! `wp_authenticate`, `wp_logout`, `wp_set_auth_cookie`, `wp_clear_auth_cookie`,
//! `auth_redirect`, `wp_redirect`, `wp_sanitize_redirect`, `_wp_sanitize_utf8_in_redirect`,
//! `wp_safe_redirect`, `wp_password_needs_rehash`, `wp_set_password`.

use crate::pluggable::hash_password;
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_php::{Value, pcre};

fn deep_replace_str(needles: &[&str], input: &str) -> String {
    let mut s = input.to_string();
    loop {
        let mut changed = false;
        for needle in needles {
            if s.contains(needle) {
                s = s.replace(needle, "");
                changed = true;
            }
        }
        if !changed {
            return s;
        }
    }
}

/// Result of `wp_redirect()` / `wp_safe_redirect()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedirectResult {
    pub location: String,
    pub status: i64,
    pub x_redirect_by: Option<String>,
}

/// `pluggable.php::_wp_sanitize_utf8_in_redirect( $matches )`
pub fn sanitize_utf8_in_redirect(matched: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(matched.len() * 3);
    for &b in matched {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(b),
            b' ' => out.push(b'+'),
            other => {
                out.extend_from_slice(format!("%{other:02X}").as_bytes());
            }
        }
    }
    out
}

/// `pluggable.php::wp_sanitize_redirect( $location )`
pub fn wp_sanitize_redirect(location: &str) -> String {
    let spaced = location.replace(' ', "%20");
    let utf8_re = b"/((?:[\\xC2-\\xDF][\\x80-\\xBF]|\\xE0[\\xA0-\\xBF][\\x80-\\xBF]|[\\xE1-\\xEC][\\x80-\\xBF]{2}|\\xED[\\x80-\\x9F][\\x80-\\xBF]|[\\xEE-\\xEF][\\x80-\\xBF]{2}|\\xF0[\\x90-\\xBF][\\x80-\\xBF]{2}|[\\xF1-\\xF3][\\x80-\\xBF]{3}|\\xF4[\\x80-\\x8F][\\x80-\\xBF]{2}){1,40})/";
    let encoded = pcre::preg_replace_callback(utf8_re, spaced.as_bytes(), None, |subj, g, out| {
        if let Some((s, e)) = g[0] {
            out.extend_from_slice(&sanitize_utf8_in_redirect(&subj[s..e]));
        }
    })
    .map(|(b, _)| b)
    .unwrap_or_else(|_| spaced.into_bytes());

    let filtered = pcre::preg_replace(
        b"|[^a-z0-9-~+_.?#=&;,/:%!*\\[\\]()@]|i",
        b"",
        &encoded,
        None,
    )
    .map(|(b, _)| b)
    .unwrap_or(encoded);

    // wp_kses_no_null
    let no_null: Vec<u8> = filtered.into_iter().filter(|&b| b != 0).collect();
    let s = String::from_utf8_lossy(&no_null);
    deep_replace_str(&["%0d", "%0a", "%0D", "%0A"], &s)
}

/// `pluggable.php::wp_redirect( $location, $status = 302, $x_redirect_by = 'WordPress' )`
pub fn wp_redirect<C: HookContext>(
    ctx: &mut C,
    location: &str,
    status: i64,
    x_redirect_by: Option<&str>,
) -> Result<Option<RedirectResult>, String> {
    let loc_val = apply_filters(
        ctx,
        "wp_redirect",
        Value::String(location.as_bytes().to_vec()),
        &[Value::Int(status)],
    );
    let status_val = apply_filters(
        ctx,
        "wp_redirect_status",
        Value::Int(status),
        std::slice::from_ref(&loc_val),
    );
    let loc_str = String::from_utf8_lossy(&loc_val.to_string_bytes()).into_owned();
    let final_status = status_val.to_int();

    if loc_str.is_empty() || loc_str == "0" || !loc_val.to_bool() {
        return Ok(None);
    }
    if !(300..=399).contains(&final_status) {
        return Err("HTTP redirect status code must be a redirection code, 3xx.".to_string());
    }

    let sanitized = wp_sanitize_redirect(&loc_str);
    let xrb_in = match x_redirect_by {
        Some(s) => Value::String(s.as_bytes().to_vec()),
        None => Value::Bool(false),
    };
    let xrb_out = apply_filters(
        ctx,
        "x_redirect_by",
        xrb_in,
        &[
            Value::Int(final_status),
            Value::String(sanitized.as_bytes().to_vec()),
        ],
    );
    let xrb_str = match xrb_out {
        Value::String(b) => Some(String::from_utf8_lossy(&b).into_owned()),
        _ => None,
    };

    Ok(Some(RedirectResult {
        location: sanitized,
        status: final_status,
        x_redirect_by: xrb_str,
    }))
}

/// `pluggable.php::wp_safe_redirect( $location, $status = 302, $x_redirect_by = 'WordPress' )`
pub fn wp_safe_redirect<C: HookContext>(
    ctx: &mut C,
    location: &str,
    status: i64,
    x_redirect_by: Option<&str>,
    admin_url: &str,
    site_host: &str,
) -> Result<Option<RedirectResult>, String> {
    let sanitized = wp_sanitize_redirect(location);
    let fb_val = apply_filters(
        ctx,
        "wp_safe_redirect_fallback",
        Value::String(admin_url.as_bytes().to_vec()),
        &[Value::Int(status)],
    );
    let fallback = String::from_utf8_lossy(&fb_val.to_string_bytes()).into_owned();
    let validated = validate_redirect_host(&sanitized, &fallback, site_host);
    wp_redirect(ctx, &validated, status, x_redirect_by)
}

fn validate_redirect_host(location: &str, fallback: &str, site_host: &str) -> String {
    let trimmed = location.trim();
    if trimmed.is_empty()
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
        || trimmed.contains('\\')
    {
        return fallback.to_string();
    }
    if trimmed.starts_with('/') {
        // Reject scheme-relative `//host` or `/\host`.
        if trimmed.starts_with("//") || trimmed.starts_with("/\\") {
            return fallback.to_string();
        }
        return trimmed.to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest_offset) = if lower.starts_with("http://") {
        Some(7)
    } else if lower.starts_with("https://") {
        Some(8)
    } else {
        None
    } {
        let rest = &trimmed[rest_offset..];
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        // Reject userinfo (`@`) to prevent `https://site_host:80@evil.com` host confusion.
        if authority.is_empty() || authority.contains('@') {
            return fallback.to_string();
        }
        let host = if authority.starts_with('[') {
            let Some(close) = authority.find(']') else {
                return fallback.to_string();
            };
            &authority[1..close]
        } else {
            authority.split(':').next().unwrap_or("")
        };
        if !host.is_empty() && host.eq_ignore_ascii_case(site_host) {
            return trimmed.to_string();
        }
        return fallback.to_string();
    }
    // Reject any other scheme (e.g. `javascript:`, `data:`, `https:evil.com`, `ftp://`).
    let first_seg = trimmed.split(['/', '?', '#']).next().unwrap_or("");
    if first_seg.contains(':') {
        return fallback.to_string();
    }
    trimmed.to_string()
}

/// `pluggable.php::wp_password_needs_rehash( $hash, $user_id = '' )`
pub fn wp_password_needs_rehash<C: HookContext>(
    ctx: &mut C,
    hash: &str,
    user_id: &str,
    custom_hasher: bool,
) -> bool {
    if custom_hasher {
        return false;
    }
    let algorithm = apply_filters(
        ctx,
        "wp_hash_password_algorithm",
        Value::String(b"2y".to_vec()),
        &[],
    );
    let alg_str = String::from_utf8_lossy(&algorithm.to_string_bytes()).into_owned();
    let _options = apply_filters(
        ctx,
        "wp_hash_password_options",
        Value::Array(wprs_php::PhpArray::new()),
        &[algorithm],
    );

    let prefixed = hash.starts_with("$wp");
    let needs_rehash = if alg_str == "2y" && !prefixed {
        true
    } else {
        let to_check = if prefixed { &hash[3..] } else { hash };
        // Default PHP PASSWORD_BCRYPT (`2y`) cost is 10 (`$2y$10$...`, 60 chars).
        !(to_check.len() == 60 && to_check.starts_with("$2y$10$"))
    };

    apply_filters(
        ctx,
        "password_needs_rehash",
        Value::Bool(needs_rehash),
        &[
            Value::String(hash.as_bytes().to_vec()),
            Value::String(user_id.as_bytes().to_vec()),
        ],
    )
    .to_bool()
}

/// `pluggable.php::is_user_logged_in()`
pub fn is_user_logged_in(current_user_id: u64) -> bool {
    current_user_id > 0
}

/// `pluggable.php::wp_get_current_user()`
pub fn wp_get_current_user(current_user_id: u64) -> u64 {
    current_user_id
}

/// `pluggable.php::wp_set_current_user( $id, $name = '' )`
pub fn wp_set_current_user<C: HookContext>(
    ctx: &mut C,
    current_user_id: &mut u64,
    new_id: u64,
) -> u64 {
    if *current_user_id == new_id {
        return new_id;
    }
    *current_user_id = new_id;
    do_action(ctx, "set_current_user", &[]);
    new_id
}

/// `pluggable.php::wp_authenticate( $username, $password )`
pub fn wp_authenticate<C: HookContext>(
    ctx: &mut C,
    username: &str,
    password: &str,
) -> Result<Value, String> {
    let user = apply_filters(
        ctx,
        "authenticate",
        Value::Null,
        &[
            Value::String(username.as_bytes().to_vec()),
            Value::String(password.as_bytes().to_vec()),
        ],
    );
    if matches!(user, Value::Null | Value::Bool(false)) {
        do_action(
            ctx,
            "wp_login_failed",
            &[Value::String(username.as_bytes().to_vec())],
        );
        return Err("authentication_failed".to_string());
    }
    Ok(user)
}

/// `pluggable.php::wp_set_auth_cookie( $user_id, $remember = false, $secure = '', $token = '' )`
pub fn wp_set_auth_cookie<C: HookContext>(ctx: &mut C, user_id: u64, remember: bool, token: &str) {
    let expiration = if remember { 14 * 86400 } else { 2 * 86400 };
    do_action(
        ctx,
        "set_auth_cookie",
        &[
            Value::String(token.as_bytes().to_vec()),
            Value::Int(expiration),
            Value::Int(expiration),
            Value::Int(user_id as i64),
            Value::String(b"auth".to_vec()),
            Value::String(token.as_bytes().to_vec()),
        ],
    );
    do_action(
        ctx,
        "set_logged_in_cookie",
        &[
            Value::String(token.as_bytes().to_vec()),
            Value::Int(expiration),
            Value::Int(expiration),
            Value::Int(user_id as i64),
            Value::String(b"logged_in".to_vec()),
            Value::String(token.as_bytes().to_vec()),
        ],
    );
}

/// `pluggable.php::wp_clear_auth_cookie()`
pub fn wp_clear_auth_cookie<C: HookContext>(ctx: &mut C) {
    do_action(ctx, "clear_auth_cookie", &[]);
}

/// `pluggable.php::wp_logout()`
pub fn wp_logout<C: HookContext>(ctx: &mut C, current_user_id: &mut u64) {
    let uid = *current_user_id;
    wp_clear_auth_cookie(ctx);
    wp_set_current_user(ctx, current_user_id, 0);
    do_action(ctx, "wp_logout", &[Value::Int(uid as i64)]);
}

/// `pluggable.php::auth_redirect()`
pub fn auth_redirect<C: HookContext>(
    ctx: &mut C,
    current_user_id: u64,
    login_url: &str,
) -> Result<Option<RedirectResult>, String> {
    if is_user_logged_in(current_user_id) {
        do_action(ctx, "auth_redirect", &[Value::Int(current_user_id as i64)]);
        return Ok(None);
    }
    wp_redirect(ctx, login_url, 302, Some("WordPress"))
}

/// `pluggable.php::wp_set_password( $password, $user_id )`
pub fn wp_set_password<C: HookContext>(
    ctx: &mut C,
    password: &str,
    user_id: u64,
) -> Result<String, String> {
    let hash_bytes = hash_password(password.as_bytes()).map_err(|e| e.to_string())?;
    let hash = String::from_utf8_lossy(&hash_bytes).into_owned();
    do_action(
        ctx,
        "wp_set_password",
        &[
            Value::String(password.as_bytes().to_vec()),
            Value::Int(user_id as i64),
        ],
    );
    Ok(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_redirect_host_blocks_open_redirect_bypasses() {
        let fb = "https://example.com/wp-admin/";
        assert_eq!(
            validate_redirect_host("https://example.com:80@evil.com/phish", fb, "example.com"),
            fb
        );
        assert_eq!(validate_redirect_host("/\\evil.com", fb, "example.com"), fb);
        assert_eq!(
            validate_redirect_host("//evil.com/path", fb, "example.com"),
            fb
        );
        assert_eq!(
            validate_redirect_host("javascript:alert(1)", fb, "example.com"),
            fb
        );
        assert_eq!(
            validate_redirect_host("https://example.com/ok?a=1", fb, "example.com"),
            "https://example.com/ok?a=1"
        );
        assert_eq!(
            validate_redirect_host("/wp-admin/edit.php", fb, "example.com"),
            "/wp-admin/edit.php"
        );
    }
}
