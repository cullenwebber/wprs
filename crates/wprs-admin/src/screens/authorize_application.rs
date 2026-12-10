//! wp-admin/authorize-application.php: Application Passwords authorization
//! screen, request validation (`wp_is_authorize_application_password_request_valid`,
//! `wp_is_authorize_application_redirect_url_valid`), Basic Auth detection
//! (`wp_is_site_protected_by_basic_auth`) and `wp_is_uuid()`.
use super::options::{self, Request};
use super::page::{self, Admin, lossy};
use super::routes::Screen;
use super::screens;
use super::site_health;
use super::terms::check_admin_referer;
use super::{Result, require_unhooked, unsupported};
use crate::{Ctx, login};
use wprs_feeds::Response;
use wprs_php::{Key, Value};

pub(crate) const SCREENS: &[Screen] = &[Screen::get_post("authorize-application.php", handle)];

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn is_empty_bytes(bytes: &[u8]) -> bool {
    bytes.is_empty() || bytes == b"0"
}

fn non_empty_request(request: &Request, name: &str) -> Option<Vec<u8>> {
    request.request_slashed(name).filter(|v| !is_empty_bytes(v))
}

/// wp-includes/functions.php::wp_is_uuid( $uuid, $version = null ).
pub(crate) fn wp_is_uuid(uuid: &[u8], version: Option<u8>) -> bool {
    if uuid.len() != 36 {
        return false;
    }
    if uuid[8] != b'-' || uuid[13] != b'-' || uuid[18] != b'-' || uuid[23] != b'-' {
        return false;
    }
    for (i, &b) in uuid.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            continue;
        }
        if !matches!(b, b'0'..=b'9' | b'a'..=b'f') {
            return false;
        }
    }
    match version {
        None => true,
        Some(4) => uuid[14] == b'4' && matches!(uuid[19], b'8' | b'9' | b'a' | b'b'),
        Some(_) => false,
    }
}

/// RFC 2396 §3.1 scheme prefix: `/^[a-zA-Z][a-zA-Z0-9+.-]*:/`.
fn has_valid_scheme_prefix(url: &[u8]) -> bool {
    let Some(&first) = url.first() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    for &b in &url[1..] {
        if b == b':' {
            return true;
        }
        if !(b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-')) {
            return false;
        }
    }
    false
}

/// Pure scheme/host validation for `wp_is_authorize_application_redirect_url_valid()`.
fn validate_redirect_url_pure(url: &[u8]) -> std::result::Result<(), &'static str> {
    if is_empty_bytes(url) {
        return Ok(());
    }
    if !has_valid_scheme_prefix(url) {
        return Err("Invalid URL format.");
    }
    let scheme = match wprs_formatting::url_parse::wp_parse_url(url, 0) {
        Value::String(s) if !is_empty_bytes(&s) => s,
        _ => return Err("Invalid URL format."),
    };
    let host = match wprs_formatting::url_parse::wp_parse_url(url, 1) {
        Value::String(h) if !is_empty_bytes(&h) => h,
        _ => return Err("Invalid URL format."),
    };
    let scheme_lower = scheme.to_ascii_lowercase();
    if scheme_lower == b"javascript" || scheme_lower == b"data" {
        return Err("Invalid URL format.");
    }
    let host_lower = host.to_ascii_lowercase();
    let is_loopback = host_lower == b"127.0.0.1" || host_lower == b"[::1]";
    let is_local = false;
    if scheme_lower == b"http" && !is_local && !is_loopback {
        return Err("The URL must be served over a secure connection.");
    }
    Ok(())
}

/// wp-admin/includes/user.php::wp_is_authorize_application_redirect_url_valid().
pub(crate) fn validate_redirect_url(
    ctx: &mut Ctx,
    url: &[u8],
) -> Result<std::result::Result<(), &'static str>> {
    if is_empty_bytes(url) {
        return Ok(Ok(()));
    }
    if !has_valid_scheme_prefix(url) {
        return Ok(Err("Invalid URL format."));
    }
    require_unhooked(
        ctx,
        "wp_authorize_application_redirect_url_invalid_protocols",
    )?;
    if std::env::var_os("WP_ENVIRONMENT_TYPE").is_some() {
        return unsupported("WP_ENVIRONMENT_TYPE from the environment");
    }
    Ok(validate_redirect_url_pure(url))
}

/// wp-admin/includes/user.php::wp_is_authorize_application_password_request_valid().
fn validate_request(
    ctx: &mut Ctx,
    app_id: Option<&[u8]>,
    success_url: Option<&[u8]>,
    reject_url: Option<&[u8]>,
) -> Result<Vec<&'static str>> {
    let mut errors = Vec::new();
    if let Some(url) = success_url
        && let Err(msg) = validate_redirect_url(ctx, url)?
    {
        errors.push(msg);
    }
    if let Some(url) = reject_url
        && let Err(msg) = validate_redirect_url(ctx, url)?
    {
        errors.push(msg);
    }
    if let Some(id) = app_id
        && !is_empty_bytes(id)
        && !wp_is_uuid(id, None)
    {
        errors.push("The application ID must be a UUID.");
    }
    require_unhooked(ctx, "wp_authorize_application_password_request_errors")?;
    Ok(errors)
}

/// wp-includes/load.php::wp_is_site_protected_by_basic_auth().
pub(crate) fn is_site_protected_by_basic_auth(ctx: &mut Ctx) -> Result<bool> {
    require_unhooked(ctx, "wp_is_site_protected_by_basic_auth")?;
    let protected = site_health::basic_auth_credentials(ctx).is_some_and(|(user, pass)| {
        !is_empty_bytes(user.as_bytes()) || !is_empty_bytes(pass.as_bytes())
    });
    Ok(protected)
}

/// _default_wp_die_handler() with optional `link_url` and `link_text`.
fn die_with_link(
    ctx: &mut Ctx,
    admin: &Admin,
    message: &str,
    title: &str,
    status: u16,
    link_url: Option<&[u8]>,
    link_text: Option<&str>,
) -> Result<Response> {
    let mut response = screens::die(ctx, admin, message, Some(title), status)?;
    if let (Some(url), Some(text)) = (link_url, link_text) {
        let escaped = page::esc_url(ctx, url)?;
        let body = lossy(&response.body).replace(
            "</div></body>",
            &format!("</div>\n<p><a href='{escaped}'>{text}</a></p></body>"),
        );
        response.body = body.into_bytes();
    }
    Ok(response)
}

fn handle(ctx: &mut Ctx, pagenow: &'static str, query: &str) -> Result<Response> {
    let request = Request::parse(ctx, query)?;
    let admin = match screens::bootstrap(ctx, pagenow, query)? {
        Ok(admin) => admin,
        Err(response) => return Ok(response),
    };

    // No-JS POST handler: runs before availability checks in reference PHP.
    if let Some(Value::String(action)) = request.post.get(&key("action"))
        && action == b"authorize_application_password"
    {
        if let Some(ays) = check_admin_referer(
            ctx,
            &admin,
            &request,
            "authorize_application_password",
            "_wpnonce",
        )? {
            return Ok(ays);
        }
        if request.post.get(&key("reject")).is_some() {
            let reject_url = match request.post.get(&key("reject_url")) {
                Some(Value::String(u)) if !is_empty_bytes(u) => {
                    if let Err(msg) = validate_redirect_url(ctx, u)? {
                        let message =
                            format!("The Authorize Application request is not allowed. {msg}");
                        return die_with_link(
                            ctx,
                            &admin,
                            &message,
                            "Cannot Authorize Application",
                            500,
                            None,
                            None,
                        );
                    }
                    u.clone()
                }
                _ => login::admin_url(ctx, "", "admin")?,
            };
            let headers = page::response_headers(ctx, &admin)?;
            return login::redirect(ctx, headers, reject_url, 302);
        }
        if request.post.get(&key("approve")).is_some() {
            return unsupported(
                "authorize-application.php approve (application password creation)",
            );
        }
    }

    let _app_name = non_empty_request(&request, "app_name").unwrap_or_default();
    let app_id = non_empty_request(&request, "app_id");
    let success_url = non_empty_request(&request, "success_url");
    let reject_url = if let Some(url) = non_empty_request(&request, "reject_url") {
        Some(url)
    } else if let Some(ref s_url) = success_url {
        Some(login::add_query_arg(
            ctx,
            &[("success", Value::String(b"false".to_vec()))],
            s_url,
        )?)
    } else {
        None
    };

    let errors = validate_request(
        ctx,
        app_id.as_deref(),
        success_url.as_deref(),
        reject_url.as_deref(),
    )?;
    if !errors.is_empty() {
        let message = format!(
            "The Authorize Application request is not allowed. {}",
            errors.join(" ")
        );
        return die_with_link(
            ctx,
            &admin,
            &message,
            "Cannot Authorize Application",
            500,
            None,
            None,
        );
    }

    let back_url = match reject_url.as_deref() {
        Some(url) => {
            login::add_query_arg(ctx, &[("error", Value::String(b"disabled".to_vec()))], url)?
        }
        None => login::admin_url(ctx, "", "admin")?,
    };

    if is_site_protected_by_basic_auth(ctx)? {
        return die_with_link(
            ctx,
            &admin,
            "Your website appears to use Basic Authentication, which is not currently compatible with application passwords.",
            "Cannot Authorize Application",
            501,
            Some(&back_url),
            Some("Go Back"),
        );
    }

    require_unhooked(ctx, "wp_is_application_passwords_available")?;
    require_unhooked(ctx, "wp_is_application_passwords_available_for_user")?;
    if std::env::var_os("WP_ENVIRONMENT_TYPE").is_some() {
        return unsupported("WP_ENVIRONMENT_TYPE from the environment");
    }

    // Over plain HTTP outside a 'local' environment,
    // wp_is_application_passwords_available() is false.
    let _ = options::unslash;
    die_with_link(
        ctx,
        &admin,
        "Application passwords are not available.",
        "Cannot Authorize Application",
        501,
        Some(&back_url),
        Some("Go Back"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_validation() {
        assert!(wp_is_uuid(b"550e8400-e29b-41d4-a716-446655440000", None));
        assert!(wp_is_uuid(b"550e8400-e29b-41d4-a716-446655440000", Some(4)));
        assert!(wp_is_uuid(b"550e8400-e29b-11d4-a716-446655440000", None));
        assert!(!wp_is_uuid(
            b"550e8400-e29b-11d4-a716-446655440000",
            Some(4)
        ));
        assert!(!wp_is_uuid(b"550E8400-E29B-41D4-A716-446655440000", None));
        assert!(!wp_is_uuid(b"not-a-uuid", None));
        assert!(!wp_is_uuid(b"", None));
    }

    #[test]
    fn scheme_prefix_validation() {
        assert!(has_valid_scheme_prefix(b"https://example.com"));
        assert!(has_valid_scheme_prefix(b"my+app-1.0://cb"));
        assert!(!has_valid_scheme_prefix(b"123://example.com"));
        assert!(!has_valid_scheme_prefix(b"/relative/path"));
        assert!(!has_valid_scheme_prefix(b"example.com"));
    }

    #[test]
    fn redirect_url_rejects_uppercase_and_plaintext_http() {
        assert_eq!(
            validate_redirect_url_pure(b"HTTP://example.com/callback"),
            Err("The URL must be served over a secure connection.")
        );
        assert_eq!(
            validate_redirect_url_pure(b"HtTp://example.com/callback"),
            Err("The URL must be served over a secure connection.")
        );
        assert_eq!(
            validate_redirect_url_pure(b"http://example.com/callback"),
            Err("The URL must be served over a secure connection.")
        );
        assert_eq!(
            validate_redirect_url_pure(b"JAVASCRIPT://example.com/%0aalert(1)"),
            Err("Invalid URL format.")
        );
        assert_eq!(
            validate_redirect_url_pure(b"https://example.com/callback"),
            Ok(())
        );
        assert_eq!(
            validate_redirect_url_pure(b"HTTP://127.0.0.1/callback"),
            Ok(())
        );
    }
}
