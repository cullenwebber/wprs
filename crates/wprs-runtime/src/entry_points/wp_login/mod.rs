//! wp-login.php GET screens for anonymous visitors: the login form (with the
//! loggedout, interim-login, registration-disabled and updated messages), the
//! lost-password form, the check-email confirmation, the disabled-registration
//! redirect and the log-out confirmation page (check_admin_referer failure
//! through wp_nonce_ays and _default_wp_die_handler).
//!
//! Core callbacks on login_head, login_init and login_footer are emitted in
//! their registered priority order. Plugin callbacks on hooks whose arguments
//! are objects or whose output interleaves with the page are refused, as are
//! POST, logged-in cookies, password reset/confirm/postpass actions, language
//! switching and constants that change cookie paths, SSL or script loading.
use crate::Ctx;
use wprs_feeds::Response;

mod confirm_action;
pub mod register;
mod reset;
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value};
use wprs_scripts::{ConcatSettings, Dependencies};

type Result<T> = std::result::Result<T, String>;

fn unsupported<T>(part: &str) -> Result<T> {
    Err(format!("wp-login.php behavior is not implemented: {part}"))
}

/// Conservative superset of `wp_is_json_request()` / `wp_is_xml_request()` on
/// the Accept header (wp-includes/load.php). The XML list is matched exactly as
/// PHP's case-sensitive `str_contains`; any "json" (any case) is refused because
/// the PHP media-type regex is broader than a substring test. Browser Accept
/// headers (`text/html,application/xhtml+xml,application/xml;q=0.9,...`) match
/// neither, as in PHP.
fn accept_may_select_json_or_xml(accept: &[u8]) -> bool {
    const XML: [&[u8]; 6] = [
        b"text/xml",
        b"application/rss+xml",
        b"application/atom+xml",
        b"application/rdf+xml",
        b"text/xml+oembed",
        b"application/xml+oembed",
    ];
    let contains = |needle: &[u8]| accept.windows(needle.len()).any(|w| w == needle);
    XML.iter().any(|t| contains(t)) || accept.to_ascii_lowercase().windows(4).any(|w| w == b"json")
}

#[cfg(test)]
mod accept_tests {
    use super::accept_may_select_json_or_xml as f;

    #[test]
    fn browser_accept_headers_are_html() {
        assert!(!f(
            b"text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
        ));
        assert!(!f(b"text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7"));
        assert!(!f(b"*/*"));
    }

    #[test]
    fn json_and_wp_xml_types_are_refused() {
        assert!(f(b"application/json"));
        assert!(f(b"application/ld+json"));
        assert!(f(b"text/xml"));
        assert!(f(b"application/rss+xml"));
        assert!(f(b"application/xml+oembed"));
    }

    #[test]
    fn sanitize_redirect_handles_spaces_utf8_and_crlf() {
        assert_eq!(
            super::sanitize_redirect(b"https://example.com/hello world?a=1%0d%0ab=2"),
            b"https://example.com/hello%20world?a=1b=2"
        );
        assert_eq!(
            super::sanitize_redirect("https://example.com/café".as_bytes()),
            b"https://example.com/caf%C3%A9"
        );
        assert_eq!(
            super::validate_redirect_sanitized(" /日本語 ".as_bytes()),
            Some(b"/%E6%97%A5%E6%9C%AC%E8%AA%9E".to_vec())
        );
    }

    #[test]
    fn form_parsers_handle_extra_and_array_fields() {
        use wprs_php::{Key, Value};
        let parsed = super::parse_form_urlencoded_flat(
            b"log=admin&pwd=secret&extra_ext=1&arr[]=one&arr[]=two",
        );
        assert_eq!(
            parsed.get(&Key::from_bytes(b"log".to_vec())),
            Some(&Value::String(b"admin".to_vec()))
        );
        assert_eq!(
            parsed.get(&Key::from_bytes(b"extra_ext".to_vec())),
            Some(&Value::String(b"1".to_vec()))
        );

        let body = b"--B123\r\nContent-Disposition: form-data; name=\"comment\"\r\n\r\nHello world\r\n--B123\r\nContent-Disposition: form-data; name=\"comment_post_ID\"\r\n\r\n42\r\n--B123--\r\n";
        let mp =
            super::parse_multipart_form_fields(body, Some(b"multipart/form-data; boundary=B123"));
        assert_eq!(
            mp.get(&Key::from_bytes(b"comment".to_vec())),
            Some(&Value::String(b"Hello world".to_vec()))
        );
        assert_eq!(
            mp.get(&Key::from_bytes(b"comment_post_ID".to_vec())),
            Some(&Value::String(b"42".to_vec()))
        );
    }
}

fn text(value: &[u8]) -> Value {
    Value::String(value.to_vec())
}
pub(crate) fn s(value: &str) -> Value {
    Value::String(value.as_bytes().to_vec())
}
fn lossy(value: &[u8]) -> String {
    String::from_utf8_lossy(value).into_owned()
}

fn bytes(value: Value, _what: &str) -> Result<Vec<u8>> {
    match value {
        Value::String(b) => Ok(b),
        Value::Null | Value::Bool(false) => Ok(Vec::new()),
        Value::Bool(true) => Ok(b"1".to_vec()),
        Value::Int(i) => Ok(i.to_string().into_bytes()),
        Value::Float(f) => Ok(f.to_string().into_bytes()),
        _ => Ok(Vec::new()),
    }
}

fn require_unhooked(ctx: &mut Ctx, hook: &str) -> Result<()> {
    if ctx.hooks().has(hook, None, None).to_bool() {
        return unsupported(&format!("{hook} callbacks"));
    }
    Ok(())
}

fn option(ctx: &mut Ctx, name: &str) -> Result<Value> {
    wprs_options::get(ctx, name, None).map_err(|e| e.to_string())
}

pub(crate) fn option_bytes(ctx: &mut Ctx, name: &str) -> Result<Vec<u8>> {
    let value = option(ctx, name)?;
    bytes(value, name)
}

pub fn filter(ctx: &mut Ctx, hook: &str, value: &[u8], args: &[Value]) -> Result<Vec<u8>> {
    bytes(apply_filters(ctx, hook, text(value), args), hook)
}

pub(crate) fn esc_attr(ctx: &mut Ctx, value: &[u8]) -> Result<Vec<u8>> {
    wprs_feeds::content::esc_attr(ctx, value).map_err(|e| e.to_string())
}
pub(crate) fn esc_url(ctx: &mut Ctx, value: &[u8]) -> Result<Vec<u8>> {
    wprs_feeds::content::esc_url(ctx, value).map_err(|e| e.to_string())
}
pub(crate) fn esc_html(ctx: &mut Ctx, value: &[u8]) -> Result<Vec<u8>> {
    match wprs_formatting::escaping::esc_html(ctx, value) {
        Ok(v) => bytes(v, "esc_html"),
        Err(e) => Err(e.to_string()),
    }
}

/// get_bloginfo( $show, 'display' ) for an option-backed field.
pub(crate) fn bloginfo_display(ctx: &mut Ctx, show: &str, option_name: &str) -> Result<Vec<u8>> {
    let raw = option_bytes(ctx, option_name)?;
    filter(ctx, "bloginfo", &raw, &[s(show)])
}

/// get_bloginfo( 'charset' ).
fn charset(ctx: &mut Ctx) -> Result<Vec<u8>> {
    let charset = option_bytes(ctx, "blog_charset")?;
    Ok(if charset.is_empty() {
        b"UTF-8".to_vec()
    } else {
        charset
    })
}

/// set_url_scheme for a plain-HTTP request: is_ssl() and force_ssl_admin()
/// are false (HTTPS site URLs and FORCE_SSL_ADMIN are refused up front).
const PHP_WS: &[u8] = b" \t\n\r\0\x0B";

/// trim() with PHP's default character list (no form feed).
fn php_trim(bytes: &[u8]) -> &[u8] {
    let bytes = php_ltrim(bytes);
    let end = bytes
        .iter()
        .rposition(|b| !PHP_WS.contains(b))
        .map_or(0, |i| i + 1);
    &bytes[..end]
}

fn php_ltrim(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !PHP_WS.contains(b))
        .unwrap_or(bytes.len());
    &bytes[start..]
}

/// `$path && is_string( $path )`: the empty string and "0" add nothing.
fn has_path(path: &str) -> bool {
    !path.is_empty() && path != "0"
}

pub(crate) fn set_url_scheme(ctx: &mut Ctx, url: &[u8], scheme: Option<&str>) -> Result<Vec<u8>> {
    let trimmed = php_trim(url);
    let effective = match scheme {
        Some("relative") => "relative",
        Some("https") => "https",
        Some("http") => "http",
        Some("login" | "login_post" | "admin")
            if ctx.force_ssl_admin() || ctx.is_ssl() || trimmed.starts_with(b"https://") =>
        {
            "https"
        }
        _ if ctx.is_ssl() || trimmed.starts_with(b"https://") => "https",
        _ => "http",
    };
    let mut url = trimmed.to_vec();
    if url.starts_with(b"//") {
        let prefix: &[u8] = if effective == "https" {
            b"https:"
        } else {
            b"http:"
        };
        url = [prefix, &url].concat();
    }
    let scheme_end = url
        .iter()
        .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .filter(|at| *at > 0 && url[*at..].starts_with(b"://"));
    let url = match (effective, scheme_end) {
        ("relative", at) => {
            // ltrim( preg_replace( '#^\w+://[^/]*#', '', $url ) )
            let rest = match at {
                Some(at) => {
                    let rest = &url[at + 3..];
                    &rest[rest.iter().position(|b| *b == b'/').unwrap_or(rest.len())..]
                }
                None => &url[..],
            };
            let path = php_ltrim(rest);
            if path.first() == Some(&b'/') {
                let trimmed = path
                    .iter()
                    .position(|b| !b"/ \t\n\r\0\x0B".contains(b))
                    .map_or(&[][..], |i| &path[i..]);
                [b"/".as_slice(), trimmed].concat()
            } else {
                path.to_vec()
            }
        }
        (_, Some(at)) => [effective.as_bytes(), &url[at..]].concat(),
        (_, None) => url,
    };
    let original = scheme.map_or(Value::Null, s);
    filter(ctx, "set_url_scheme", &url, &[s(effective), original])
}

/// get_site_url( null, $path, $scheme ).
pub fn site_url(ctx: &mut Ctx, path: &str, scheme: Option<&str>) -> Result<Vec<u8>> {
    let configured = option_bytes(ctx, "siteurl")?;
    let mut url = set_url_scheme(ctx, &configured, scheme)?;
    let rewritten_path: std::borrow::Cow<'_, str> = if let Some(slug) = ctx
        .plugin_extensions
        .security_policy
        .as_ref()
        .and_then(|p| p.custom_login_slug.as_deref())
    {
        let trimmed = path.trim_start_matches('/');
        if trimmed == "wp-login.php" || trimmed.starts_with("wp-login.php?") {
            std::borrow::Cow::Owned(format!("{slug}{}", &trimmed["wp-login.php".len()..]))
        } else {
            std::borrow::Cow::Borrowed(path)
        }
    } else {
        std::borrow::Cow::Borrowed(path)
    };
    if has_path(rewritten_path.as_ref()) {
        url.push(b'/');
        url.extend(rewritten_path.trim_start_matches('/').as_bytes());
    }
    let scheme_value = scheme.map_or(Value::Null, s);
    filter(
        ctx,
        "site_url",
        &url,
        &[s(rewritten_path.as_ref()), scheme_value, Value::Null],
    )
}

/// get_admin_url( null, $path, $scheme ).
pub fn admin_url(ctx: &mut Ctx, path: &str, scheme: &str) -> Result<Vec<u8>> {
    let mut url = site_url(ctx, "wp-admin/", Some(scheme))?;
    if has_path(path) {
        url.extend(path.trim_start_matches('/').as_bytes());
    }
    filter(ctx, "admin_url", &url, &[s(path), Value::Null, s(scheme)])
}

/// includes_url( $path ).
pub(crate) fn includes_url(ctx: &mut Ctx, path: &str) -> Result<Vec<u8>> {
    includes_url_scheme(ctx, path, None)
}

/// includes_url( $path, $scheme ).
pub(crate) fn includes_url_scheme(
    ctx: &mut Ctx,
    path: &str,
    scheme: Option<&str>,
) -> Result<Vec<u8>> {
    let mut url = site_url(ctx, "/wp-includes/", scheme)?;
    if has_path(path) {
        url.extend(path.trim_start_matches('/').as_bytes());
    }
    filter(
        ctx,
        "includes_url",
        &url,
        &[s(path), scheme.map_or(Value::Null, s)],
    )
}

/// content_url( $path ); WP_CONTENT_URL is the siteurl option plus /wp-content.
pub(crate) fn content_url(ctx: &mut Ctx, path: &str) -> Result<Vec<u8>> {
    let mut base = option_bytes(ctx, "siteurl")?;
    base.extend_from_slice(b"/wp-content");
    let mut url = set_url_scheme(ctx, &base, None)?;
    if has_path(path) {
        url.push(b'/');
        url.extend(path.trim_start_matches('/').as_bytes());
    }
    filter(ctx, "content_url", &url, &[s(path)])
}

/// get_template_directory_uri(): the default theme root under wp-content.
fn template_directory_uri(ctx: &mut Ctx) -> Result<Vec<u8>> {
    let stored = option_bytes(ctx, "template")?;
    let template = filter(ctx, "template", &stored, &[])?;
    let encoded = wprs_formatting::query_arg::rawurlencode(&template);
    let encoded = String::from_utf8_lossy(&encoded).replace("%2F", "/");
    let root = content_url(ctx, "themes")?;
    let siteurl = option_bytes(ctx, "siteurl")?;
    let root = filter(
        ctx,
        "theme_root_uri",
        &root,
        &[
            Value::String(siteurl),
            Value::String(encoded.clone().into_bytes()),
        ],
    )?;
    let uri = [root.as_slice(), b"/", encoded.as_bytes()].concat();
    filter(
        ctx,
        "template_directory_uri",
        &uri,
        &[s(&encoded), Value::String(root)],
    )
}

/// get_parent_theme_file_uri( $file ).
pub(crate) fn get_parent_theme_file_uri(ctx: &mut Ctx, file: &str) -> Result<Vec<u8>> {
    let file = file.trim_start_matches('/');
    let mut url = template_directory_uri(ctx)?;
    if !file.is_empty() && file != "0" {
        url.push(b'/');
        url.extend_from_slice(file.as_bytes());
    }
    filter(ctx, "parent_theme_file_uri", &url, &[s(file)])
}

/// get_theme_file_uri( $file ), checking the active child theme directory
/// before falling back to the parent theme.
pub(crate) fn get_theme_file_uri(ctx: &mut Ctx, file: &str) -> Result<Vec<u8>> {
    let (template, stylesheet) = (
        option_bytes(ctx, "template")?,
        option_bytes(ctx, "stylesheet")?,
    );
    let file = file.trim_start_matches('/');
    let use_child = template != stylesheet
        && !file.is_empty()
        && file != "0"
        && INSTALL_ROOT.get().is_some_and(|root| {
            root.join("wp-content")
                .join("themes")
                .join(lossy(&stylesheet))
                .join(file)
                .exists()
        });
    let mut url = if use_child {
        let sheet = filter(ctx, "stylesheet", &stylesheet, &[])?;
        let encoded = wprs_formatting::query_arg::rawurlencode(&sheet);
        let encoded = String::from_utf8_lossy(&encoded).replace("%2F", "/");
        let root = content_url(ctx, "themes")?;
        let siteurl = option_bytes(ctx, "siteurl")?;
        let root = filter(
            ctx,
            "theme_root_uri",
            &root,
            &[
                Value::String(siteurl),
                Value::String(encoded.clone().into_bytes()),
            ],
        )?;
        let uri = [root.as_slice(), b"/", encoded.as_bytes()].concat();
        filter(
            ctx,
            "stylesheet_directory_uri",
            &uri,
            &[s(&encoded), Value::String(root)],
        )?
    } else {
        template_directory_uri(ctx)?
    };
    if !file.is_empty() && file != "0" {
        url.push(b'/');
        url.extend_from_slice(file.as_bytes());
    }
    filter(ctx, "theme_file_uri", &url, &[s(file)])
}

/// network_site_url( $path, $scheme ) on a single site.
pub(crate) fn network_site_url(ctx: &mut Ctx, path: &str, scheme: Option<&str>) -> Result<Vec<u8>> {
    site_url(ctx, path, scheme)
}

/// network_home_url( $path, $scheme ) on a single site.
pub(crate) fn network_home_url(ctx: &mut Ctx, path: &str, scheme: Option<&str>) -> Result<Vec<u8>> {
    get_home_url(ctx, path, scheme)
}

/// user_admin_url( $path, $scheme ) on a single site.
pub(crate) fn user_admin_url(ctx: &mut Ctx, path: &str, scheme: &str) -> Result<Vec<u8>> {
    let mut url = network_site_url(ctx, "wp-admin/user/", Some(scheme))?;
    if has_path(path) {
        url.extend(path.trim_start_matches('/').as_bytes());
    }
    filter(ctx, "user_admin_url", &url, &[s(path), s(scheme)])
}

/// self_admin_url( $path, $scheme ) outside the network and user admins.
pub(crate) fn self_admin_url(ctx: &mut Ctx, path: &str, scheme: &str) -> Result<Vec<u8>> {
    let url = admin_url(ctx, path, scheme)?;
    filter(ctx, "self_admin_url", &url, &[s(path), s(scheme)])
}

/// get_home_url( null, $path, $scheme ) for a plain-HTTP request.
pub(crate) fn get_home_url(ctx: &mut Ctx, path: &str, scheme: Option<&str>) -> Result<Vec<u8>> {
    let configured = option_bytes(ctx, "home")?;
    let effective = match scheme {
        Some(listed @ ("http" | "https" | "relative")) => listed.to_string(),
        _ => {
            let parsed = wprs_formatting::url_parse::wp_parse_url(&configured, 0);
            match parsed {
                Value::String(scheme) if scheme == b"https" => "https".to_string(),
                Value::String(scheme) if scheme == b"http" => "http".to_string(),
                _ => if ctx.is_ssl() { "https" } else { "http" }.to_string(),
            }
        }
    };
    let mut url = set_url_scheme(ctx, &configured, Some(&effective))?;
    if has_path(path) {
        url.push(b'/');
        url.extend(path.trim_start_matches('/').as_bytes());
    }
    filter(
        ctx,
        "home_url",
        &url,
        &[s(path), scheme.map_or(Value::Null, s), Value::Null],
    )
}

pub fn home_url(ctx: &mut Ctx, path: &str) -> Result<Vec<u8>> {
    wprs_feeds::links::home_url(ctx, path.as_bytes(), Value::Null).map_err(|e| e.to_string())
}

pub fn add_query_arg(ctx: &mut Ctx, args: &[(&str, Value)], url: &[u8]) -> Result<Vec<u8>> {
    let args: Vec<(Vec<u8>, Value)> = args
        .iter()
        .map(|(k, v)| (k.as_bytes().to_vec(), v.clone()))
        .collect();
    wprs_formatting::query_arg::add_query_arg(ctx, &args, url).map_err(|e| e.0.to_string())
}

/// get_home_url( null, $path, 'relative' ).
pub(crate) fn home_url_relative(ctx: &mut Ctx, path: &str) -> Result<Vec<u8>> {
    let configured = option_bytes(ctx, "home")?;
    let mut url = set_url_scheme(ctx, &configured, Some("relative"))?;
    if !path.is_empty() {
        url.push(b'/');
        url.extend(path.trim_start_matches('/').as_bytes());
    }
    filter(
        ctx,
        "home_url",
        &url,
        &[s(path), s("relative"), Value::Null],
    )
}

/// wp_login_url() without a redirect or reauth.
pub fn wp_login_url(ctx: &mut Ctx) -> Result<Vec<u8>> {
    let url = site_url(ctx, "wp-login.php", Some("login"))?;
    filter(ctx, "login_url", &url, &[s(""), Value::Bool(false)])
}

/// wp_lostpassword_url() without a redirect.
pub(crate) fn wp_lostpassword_url(ctx: &mut Ctx) -> Result<Vec<u8>> {
    let base = site_url(ctx, "wp-login.php", Some("login"))?;
    let url = add_query_arg(ctx, &[("action", s("lostpassword"))], &base)?;
    filter(ctx, "lostpassword_url", &url, &[s("")])
}

/// wp_logout_url( $redirect ).
pub(crate) fn wp_logout_url(ctx: &mut Ctx, redirect: &[u8]) -> Result<Vec<u8>> {
    let mut args: Vec<(&str, Value)> = Vec::new();
    if !redirect.is_empty() && redirect != b"0" {
        args.push((
            "redirect_to",
            text(&wprs_formatting::query_arg::urlencode(redirect)),
        ));
    }
    let base = site_url(ctx, "wp-login.php?action=logout", Some("login"))?;
    let url = add_query_arg(ctx, &args, &base)?;
    // wp_nonce_url( $logout_url, 'log-out' ).
    let url = wprs_formatting::query_arg::replace_all(&url, b"&amp;", b"&");
    let nonce = nonce(ctx, "log-out")?;
    let url = add_query_arg(ctx, &[("_wpnonce", text(&nonce))], &url)?;
    let url = esc_html(ctx, &url)?;
    filter(ctx, "logout_url", &url, &[text(redirect)])
}

/// wp_create_nonce( $action ) for the current user (`ctx.current_user`, 0
/// when anonymous). wp_get_session_token() reads the logged-in cookie without
/// validating it, so a stale cookie's token still enters the nonce.
fn nonce(ctx: &mut Ctx, action: &str) -> Result<Vec<u8>> {
    let siteurl = option_bytes(ctx, "siteurl")?;
    let names = wprs_auth::cookie::CookieNames::new(&siteurl);
    let token = wprs_auth::cookie::session_token(
        ctx.cookies
            .iter()
            .find(|(name, _)| *name == names.logged_in.as_bytes())
            .map(|(_, value)| value.as_slice()),
    );
    wprs_auth::cookie::wp_create_nonce(ctx, &s(action), ctx.current_user, &token)
        .map_err(|e| e.to_string())
}

/// The first step of wp_validate_redirect(): wp_sanitize_redirect( trim(
/// $location, " \t\n\r\0\x08\x0B" ) ).
pub(crate) fn validate_redirect_sanitized(location: &[u8]) -> Option<Vec<u8>> {
    let strip = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 8 | 0x0b);
    let start = location
        .iter()
        .position(|b| !strip(b))
        .unwrap_or(location.len());
    let end = location
        .iter()
        .rposition(|b| !strip(b))
        .map_or(start, |e| e + 1);
    Some(sanitize_redirect(&location[start..end.max(start)]))
}

/// wp_sanitize_redirect() for both ASCII and UTF-8 multibyte locations:
/// percent-encodes high bytes, converts spaces to `%20`, keeps WordPress's
/// safe URL character set, and recursively strips `%0d`/`%0a`.
pub(crate) fn sanitize_redirect(location: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(location.len());
    for &b in location {
        match b {
            b' ' => out.extend_from_slice(b"%20"),
            b if b.is_ascii_alphanumeric() || b"-~+_.?#=&;,/:%!*[]()@".contains(&b) => out.push(b),
            b if b >= 0x80 => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push(b'%');
                out.push(HEX[(b >> 4) as usize]);
                out.push(HEX[(b & 0x0f) as usize]);
            }
            _ => {}
        }
    }
    // _deep_replace( array( '%0d', '%0a', '%0D', '%0A' ) ).
    loop {
        let before = out.len();
        let mut next = Vec::with_capacity(out.len());
        let mut i = 0;
        while i < out.len() {
            if out[i] == b'%'
                && matches!(out.get(i + 1), Some(b'0'))
                && matches!(out.get(i + 2), Some(b'd' | b'a' | b'D' | b'A'))
            {
                i += 3;
            } else {
                next.push(out[i]);
                i += 1;
            }
        }
        out = next;
        if out.len() == before {
            return out;
        }
    }
}

/// The WP_Error the login screens build: codes in insertion order, each with
/// its messages and optional 'message' severity data.
#[derive(Default)]
pub(crate) struct WpError {
    pub(crate) errors: Vec<(std::borrow::Cow<'static, str>, Vec<Vec<u8>>, bool)>,
}
impl WpError {
    fn add(&mut self, code: &'static str, message: Vec<u8>, is_message: bool) {
        self.add_owned(std::borrow::Cow::Borrowed(code), message, is_message);
    }
    pub(crate) fn add_owned(
        &mut self,
        code: std::borrow::Cow<'static, str>,
        message: Vec<u8>,
        is_message: bool,
    ) {
        match self.errors.iter_mut().find(|(c, _, _)| *c == code) {
            Some(entry) => {
                entry.1.push(message);
                if is_message {
                    entry.2 = true;
                }
            }
            None => self.errors.push((code, vec![message], is_message)),
        }
    }
    fn code(&self) -> Option<&str> {
        self.errors.first().map(|(c, _, _)| c.as_ref())
    }
    pub(crate) fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }
    pub(crate) fn to_value(&self) -> Value {
        let mut errs = PhpArray::new();
        for (code, messages, _) in &self.errors {
            let mut list = PhpArray::new();
            for (i, m) in messages.iter().enumerate() {
                list.insert(Key::Int(i as i64), Value::String(m.clone()));
            }
            errs.insert(
                Key::from_bytes(code.as_bytes().to_vec()),
                Value::Array(list),
            );
        }
        let mut props = PhpArray::new();
        props.insert(Key::from_bytes(b"errors".to_vec()), Value::Array(errs));
        props.insert(
            Key::from_bytes(b"error_data".to_vec()),
            Value::Array(PhpArray::new()),
        );
        Value::Object {
            class: "WP_Error".into(),
            properties: props,
        }
    }
    pub(crate) fn from_value(value: Value, fallback: Self) -> Self {
        let Value::Object {
            class, properties, ..
        } = value
        else {
            return fallback;
        };
        if !class.eq_ignore_ascii_case("WP_Error") {
            return fallback;
        }
        let mut out = Self::default();
        if let Some(Value::Array(errs)) = properties.get(&Key::from_bytes(b"errors".to_vec())) {
            for (k, v) in errs.iter() {
                let code = match k {
                    Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    Key::Int(i) => i.to_string(),
                };
                if let Value::Array(msgs) = v {
                    for (_, m) in msgs.iter() {
                        out.add_owned(
                            std::borrow::Cow::Owned(code.clone()),
                            m.to_string_bytes(),
                            false,
                        );
                    }
                }
            }
        }
        out
    }
}

/// user.php::get_password_reset_key( $user ): Ok(None) when
/// allow_password_reset refuses (the WP_Error), else the plain key after the
/// hashed key is stored in user_activation_key.
pub(crate) fn get_password_reset_key(
    ctx: &mut Ctx,
    user_id: u64,
    user_login: &[u8],
) -> Result<Option<Vec<u8>>> {
    do_action(
        ctx,
        "retrieve_password",
        &[Value::String(user_login.to_vec())],
    );
    // wp_is_password_reset_allowed_for_user(): single site, so only the filter.
    if !apply_filters(
        ctx,
        "allow_password_reset",
        Value::Bool(true),
        &[Value::Int(user_id as i64)],
    )
    .to_bool()
    {
        return Ok(None);
    }
    let key = wprs_auth::pluggable::generate_password(20).map_err(|e| e.to_string())?;
    let key = key.into_bytes();
    do_action(
        ctx,
        "retrieve_password_key",
        &[
            Value::String(user_login.to_vec()),
            Value::String(key.clone()),
        ],
    );
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let hashed = [
        now.to_string().into_bytes(),
        b":".to_vec(),
        wprs_auth::fast_hash::wp_fast_hash(&key),
    ]
    .concat();
    wprs_model::user::update_activation_key(ctx, user_id, &hashed).map_err(|e| e.to_string())?;
    Ok(Some(key))
}

/// user.php::retrieve_password( $user_login ) outside wp-login.php (the
/// users.php reset action): true when the reset email was sent.
pub(crate) fn retrieve_password(ctx: &mut Ctx, user_login: &[u8]) -> Result<bool> {
    Ok(Login::retrieve_password_for(ctx, user_login)?.is_none())
}

/// user.php::retrieve_password( $user_login ) returning the first error
/// message on failure (for wp_ajax_send_password_reset).
pub(crate) fn retrieve_password_error(ctx: &mut Ctx, user_login: &[u8]) -> Result<Option<String>> {
    match Login::retrieve_password_for(ctx, user_login)? {
        None => Ok(None),
        Some(err) => {
            let msg = err
                .errors
                .first()
                .and_then(|(_, msgs, _)| msgs.first())
                .map(|m| String::from_utf8_lossy(m).into_owned())
                .unwrap_or_default();
            Ok(Some(msg))
        }
    }
}

/// wp-login.php's Register link: the 'register' filter of
/// <a class="wp-login-register" href="esc_url( wp_registration_url() )">.
pub(crate) fn tr(ctx: &mut Ctx, text: &str) -> Result<String> {
    wprs_feeds::i18n::translate(ctx, text).map_err(|e| e.to_string())
}

fn registration_link(ctx: &mut Ctx) -> Result<Vec<u8>> {
    let url = site_url(ctx, "wp-login.php?action=register", Some("login"))?;
    let url = filter(ctx, "register_url", &url, &[])?;
    let url = esc_url(ctx, &url)?;
    let lbl_register = tr(ctx, "Register")?;
    let link = [
        b"<a class=\"wp-login-register\" href=\"".as_slice(),
        &url,
        b"\">",
        lbl_register.as_bytes(),
        b"</a>",
    ]
    .concat();
    filter(ctx, "register", &link, &[])
}

/// wp_get_admin_notice without custom attributes or dismissal.
fn admin_notice(
    message: &[u8],
    kind: &str,
    id: &str,
    classes: &[&str],
    paragraph_wrap: bool,
) -> Result<Vec<u8>> {
    let id = if id.is_empty() {
        String::new()
    } else {
        format!("id=\"{id}\" ")
    };
    let mut class = format!("notice notice-{kind}");
    if !classes.is_empty() {
        class.push(' ');
        class.push_str(&classes.join(" "));
    }
    let body = if paragraph_wrap {
        [b"<p>".as_slice(), message, b"</p>"].concat()
    } else {
        message.to_vec()
    };
    Ok([
        format!("<div {id}class=\"{class}\">").as_bytes(),
        &body,
        b"</div>",
    ]
    .concat())
}

/// The anonymous request's page state (the wp-login.php globals).
pub(crate) struct Login {
    action: String,
    interim_login: bool,
    interim_success: bool,
    /// $login_link_separator ('login_link_separator' filter of " | ").
    separator: Vec<u8>,
    get: PhpArray,
    /// $_GET after wp_magic_quotes, without the POST fields of $_REQUEST.
    query_get: PhpArray,
    scripts: Dependencies,
    styles: Dependencies,
    settings: Option<ConcatSettings>,
    out: Vec<u8>,
    post: PhpArray,
    failures: Vec<crate::login_post::Failure>,
    shake: bool,
}

impl Login {
    fn w(&mut self, value: &str) {
        self.out.extend(value.as_bytes());
    }
    /// The nav paragraphs' tail: with users_can_register, the separator and
    /// the Register link.
    fn register_nav(&mut self, ctx: &mut Ctx) -> Result<()> {
        if option(ctx, "users_can_register")?.to_bool() {
            let separator = esc_html(ctx, &self.separator.clone())?;
            self.wb(&separator);
            let link = registration_link(ctx)?;
            self.wb(&link);
        }
        Ok(())
    }
    fn wb(&mut self, value: &[u8]) {
        self.out.extend(value);
    }
    fn get(&self, name: &str) -> Option<&Value> {
        self.get.get(&Key::from_bytes(name.as_bytes().to_vec()))
    }
    fn get_string(&self, name: &str) -> Option<Vec<u8>> {
        match self.get(name) {
            Some(Value::String(v)) => Some(v.clone()),
            _ => None,
        }
    }

    fn settings(&mut self, ctx: &mut Ctx) -> Result<ConcatSettings> {
        if let Some(settings) = self.settings {
            return Ok(settings);
        }
        // CONCATENATE_SCRIPTS defaults to true once login_init has fired.
        let concatenate = ctx.hooks().did_action("login_init") > 0;
        let settings =
            wprs_scripts::script_concat_settings(ctx, concatenate).map_err(|e| e.to_string())?;
        self.settings = Some(settings);
        Ok(settings)
    }

    fn inline_script(&mut self, ctx: &mut Ctx, data: &str) -> Result<()> {
        let tag = wprs_scripts::wp_get_inline_script_tag(ctx, data, Vec::new())
            .map_err(|e| e.to_string())?;
        self.wb(&tag);
        Ok(())
    }

    /// wp_robots() with the default filters plus $extra (in order).
    fn robots(&mut self, ctx: &mut Ctx, extra: &str) -> Result<()> {
        let public = option(ctx, "blog_public")?.to_bool();
        let mut directives: Vec<(&str, Option<&str>)> = Vec::new();
        let set =
            |d: &mut Vec<(&str, Option<&str>)>, k: &'static str, v: Option<&'static str>| match d
                .iter_mut()
                .find(|(key, _)| *key == k)
            {
                Some(entry) => entry.1 = v,
                None => d.push((k, v)),
            };
        if !public {
            // wp_robots_noindex → wp_robots_no_robots.
            set(&mut directives, "noindex", None);
            set(&mut directives, "nofollow", None);
        }
        if public {
            set(&mut directives, "max-image-preview", Some("large"));
        }
        match extra {
            "sensitive" => {
                set(&mut directives, "noindex", None);
                set(&mut directives, "noarchive", None);
            }
            "no_robots" => {
                set(&mut directives, "noindex", None);
                if public {
                    set(&mut directives, "follow", None);
                } else {
                    set(&mut directives, "nofollow", None);
                }
            }
            _ => unreachable!(),
        }
        let joined: Vec<String> = directives
            .iter()
            .map(|(k, v)| v.map_or_else(|| (*k).to_string(), |v| format!("{k}:{v}")))
            .collect();
        let content = esc_attr(ctx, joined.join(", ").as_bytes())?;
        self.w("<meta name='robots' content='");
        self.wb(&content);
        self.w("' />\n");
        Ok(())
    }

    /// login_header().
    fn header(
        &mut self,
        ctx: &mut Ctx,
        title: &str,
        message: &[u8],
        errors: &WpError,
    ) -> Result<()> {
        self.shake = matches!(
            errors.code(),
            Some(
                "empty_password"
                    | "empty_email"
                    | "invalid_email"
                    | "invalidcombo"
                    | "empty_username"
                    | "invalid_username"
                    | "incorrect_password"
                    | "retrieve_password_email_failure"
            )
        );
        let site_name = bloginfo_display(ctx, "name", "blogname")?;
        let title_tpl = wprs_feeds::i18n::translate(ctx, "%1$s &lsaquo; %2$s &#8212; WPRS")
            .map_err(|e| e.to_string())?;
        let login_title = wprs_feeds::i18n::sprintf_str(
            &title_tpl,
            &[title, &String::from_utf8_lossy(&site_name)],
        )
        .into_bytes();
        let login_title = filter(ctx, "login_title", &login_title, &[s(title)])?;
        let html_type = bloginfo_display(ctx, "html_type", "html_type")?;
        let charset_raw = charset(ctx)?;
        let charset = filter(ctx, "bloginfo", &charset_raw, &[s("charset")])?;
        let lang_attrs =
            wprs_feeds::i18n::language_attributes(ctx, "html").map_err(|e| e.to_string())?;
        self.w("<!DOCTYPE html>\n\t<html ");
        self.wb(&lang_attrs);
        self.w(">\n\t<head>\n\t<meta http-equiv=\"Content-Type\" content=\"");
        self.wb(&html_type);
        self.w("; charset=");
        self.wb(&charset);
        self.w("\" />\n\t<title>");
        self.wb(&login_title);
        self.w("</title>\n\t");
        self.styles.enqueue("login").map_err(|e| e.to_string())?;
        if errors.code() == Some("loggedout") {
            let script = wprs_scripts::wp_remove_surrounding_empty_script_tags(
                "\t\t<script>if(\"sessionStorage\" in window){try{for(var key in sessionStorage){if(key.indexOf(\"wp-autosave-\")!=-1){sessionStorage.removeItem(key)}}}catch(e){}};</script>\n\t\t",
            )
            .map_err(|e| e.to_string())?;
            self.inline_script(ctx, &script)?;
        }
        do_action(ctx, "login_enqueue_scripts", &[]);
        // login_head: wp_robots (1), wp_resource_hints (8),
        // wp_print_head_scripts (9), print_admin_styles (9),
        // wp_strict_cross_origin_referrer (10), wp_login_viewport_meta (10),
        // wp_site_icon (99).
        self.robots(ctx, "sensitive")?;
        let settings = self.settings(ctx)?;
        let mut out = Vec::new();
        wprs_scripts::wp_print_head_scripts(ctx, &mut self.scripts, &settings, &mut out)
            .map_err(|e| e.to_string())?;
        wprs_scripts::print_admin_styles(ctx, &mut self.styles, &settings, &mut out)
            .map_err(|e| e.to_string())?;
        self.wb(&out);
        self.w("\t<meta name='referrer' content='strict-origin-when-cross-origin' />\n");
        self.w("\t\t<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\" />\n\t\t");
        let site_icon_id = option(ctx, "site_icon")?.to_int();
        if site_icon_id > 0 {
            use wprs_query::QueryContext;
            let prefix = ctx.table_prefix();
            if let Ok(rows) = ctx.query_rows(&format!(
                "SELECT meta_value FROM {prefix}postmeta WHERE post_id = {site_icon_id} AND meta_key = '_wp_attached_file' ORDER BY meta_id LIMIT 1"
            )) && let Some(file) = rows
                .first()
                .and_then(|r| wprs_query::wp_query::post_field(r, "meta_value"))
                .filter(|v| !v.is_empty())
                && let Ok(uploads) = content_url(ctx, "uploads")
            {
                let mut icon_url = uploads;
                icon_url.push(b'/');
                icon_url.extend_from_slice(file);
                if let Ok(escaped) = esc_url(ctx, &icon_url) {
                    self.w("<link rel=\"icon\" href=\"");
                    self.wb(&escaped);
                    self.w("\" sizes=\"32x32\" />\n\t\t");
                }
            }
        }
        let default_header_url =
            wprs_feeds::i18n::translate(ctx, "https://wprs.dev/").map_err(|e| e.to_string())?;
        let default_header_text =
            wprs_feeds::i18n::translate(ctx, "Powered by WPRS").map_err(|e| e.to_string())?;
        let header_url = filter(ctx, "login_headerurl", default_header_url.as_bytes(), &[])?;
        let header_text = filter(ctx, "login_headertext", default_header_text.as_bytes(), &[])?;
        let mut classes = vec![
            format!("login-action-{}", self.action),
            "wp-core-ui".into(),
            "admin-color-modern".into(),
        ];
        if wprs_feeds::i18n::is_rtl(ctx).map_err(|e| e.to_string())? {
            classes.push("rtl".into());
        }
        if self.interim_login {
            classes.push("interim-login".into());
            self.w("\t<style>html{background-color: transparent;}</style>\n\t\t");
            if self.interim_success {
                classes.push("interim-login-success".into());
            }
        }
        let locale_slug = wprs_feeds::i18n::site_locale(ctx)
            .map_err(|e| e.to_string())?
            .to_ascii_lowercase()
            .replace('_', "-");
        classes.push(format!("locale-{locale_slug}"));
        let classes = esc_attr(ctx, classes.join(" ").as_bytes())?;
        self.w("</head>\n\t<body class=\"login no-js ");
        self.wb(&classes);
        self.w("\">\n\t");
        self.inline_script(
            ctx,
            "document.body.className = document.body.className.replace('no-js','js');",
        )?;
        self.w("\n\t");
        do_action(ctx, "login_header", &[]);
        if !title.is_empty() {
            self.w("\t\t\t\t<h1 class=\"screen-reader-text\">");
            self.w(title);
            self.w("</h1>\n\t\t\t");
        }
        let header_url = esc_url(ctx, &header_url)?;
        self.w(
            "<div id=\"login\">\n\t\t<h1 role=\"presentation\" class=\"wp-login-logo\"><a href=\"",
        );
        self.wb(&header_url);
        self.w("\">");
        self.wb(&header_text);
        self.w("</a></h1>\n\t");
        let message = filter(ctx, "login_message", message, &[])?;
        if !message.is_empty() && message != b"0" {
            self.wb(&message);
            self.w("\n");
        }
        if errors.has_errors() {
            let mut error_list: Vec<Vec<u8>> = Vec::new();
            let mut messages = Vec::new();
            for (_, list, is_message) in &errors.errors {
                for message in list {
                    if *is_message {
                        messages.extend(b"<p>");
                        messages.extend(message);
                        messages.extend(b"</p>");
                    } else {
                        error_list.push(message.clone());
                    }
                }
            }
            // wp_admin_notice() passes the markup through wp_kses_post; the
            // core messages here are already post-safe and unchanged by it.
            if !error_list.is_empty() {
                let errors = if error_list.len() > 1 {
                    let items: Vec<u8> = error_list
                        .iter()
                        .flat_map(|item| [b"<li>".as_slice(), item, b"</li>"].concat())
                        .collect();
                    [
                        b"<ul class=\"login-error-list\">".as_slice(),
                        &items,
                        b"</ul>",
                    ]
                    .concat()
                } else {
                    [b"<p>".as_slice(), &error_list[0], b"</p>"].concat()
                };
                let notice = admin_notice(&errors, "error", "login_error", &[], false)?;
                self.wb(&notice);
            }
            if !messages.is_empty() {
                let notice = admin_notice(&messages, "info", "login-message", &["message"], false)?;
                self.wb(&notice);
            }
        }
        Ok(())
    }

    /// login_footer( $input_id ).
    fn footer(&mut self, ctx: &mut Ctx, input_id: &str) -> Result<()> {
        if !self.interim_login {
            let home = home_url(ctx, "/")?;
            let home = esc_url(ctx, &home)?;
            let name = bloginfo_display(ctx, "title", "blogname")?;
            let go_to_tpl = wprs_feeds::i18n::translate_context(ctx, "&larr; Go to %s", "site")
                .map_err(|e| e.to_string())?;
            let go_to =
                wprs_feeds::i18n::sprintf_str(&go_to_tpl, &[&String::from_utf8_lossy(&name)]);
            let link = [
                b"<a href=\"".as_slice(),
                &home,
                b"\">",
                go_to.as_bytes(),
                b"</a>",
            ]
            .concat();
            let link = filter(ctx, "login_site_html_link", &link, &[])?;
            self.w("\t\t<p id=\"backtoblog\">\n\t\t\t");
            self.wb(&link);
            self.w("\t\t</p>\n\t\t");
            self.privacy_policy_link(ctx)?;
        }
        self.w("\t</div>\n\t");
        if !self.interim_login
            && apply_filters(
                ctx,
                "login_display_language_dropdown",
                Value::Bool(true),
                &[],
            )
            .to_bool()
        {
            let languages = get_available_languages(ctx)?;
            if !languages.is_empty() {
                self.language_switcher(ctx, languages)?;
            }
            self.w("\t");
        }
        self.w("\n\t");
        if !input_id.is_empty() {
            let script = wprs_scripts::wp_remove_surrounding_empty_script_tags(&format!(
                "\t\t<script>\n\t\ttry{{document.getElementById('{input_id}').focus();}}catch(e){{}}\n\t\tif(typeof wpOnload==='function')wpOnload();\n\t\t</script>\n\t\t"
            ))
            .map_err(|e| e.to_string())?;
            self.inline_script(ctx, &script)?;
        }
        self.login_footer_action(ctx)?;
        self.w("\t</body>\n\t</html>\n\t");
        Ok(())
    }

    /// login_footer()'s language switcher form for the installed languages.
    fn language_switcher(&mut self, ctx: &mut Ctx, languages: Vec<Vec<u8>>) -> Result<()> {
        let lang_lbl = wprs_feeds::i18n::translate(ctx, "Language").map_err(|e| e.to_string())?;
        self.w("\t\t\t<div class=\"language-switcher\">\n\t\t\t\t<form id=\"language-switcher\" method=\"get\">\n\n\t\t\t\t\t<label for=\"language-switcher-locales\">\n\t\t\t\t\t\t");
        self.w(&lang_lbl);
        self.w("<span class=\"dashicons dashicons-translation\" aria-hidden=\"true\"></span>\n\t\t\t\t\t</label>\n\n\t\t\t\t\t");
        let selected = determine_locale(ctx)?;
        require_unhooked(ctx, "login_language_dropdown_args")?;
        let dropdown = wp_dropdown_languages(ctx, &languages, &selected)?;
        self.wb(&dropdown);
        self.w("\n\t\t\t\t\t");
        // $interim_login is false here: the switcher is only shown without it.
        self.w("\n\t\t\t\t\t");
        let redirect_to = self
            .query_get
            .get(&Key::from_bytes(b"redirect_to".to_vec()))
            .cloned();
        match redirect_to {
            Some(Value::String(v)) if !v.is_empty() => {
                let url = sanitize_url(ctx, &v)?;
                self.w("\t\t\t\t\t\t<input type=\"hidden\" name=\"redirect_to\" value=\"");
                self.wb(&url);
                self.w("\" />\n\t\t\t\t\t");
            }
            _ => {}
        }
        self.w("\n\t\t\t\t\t");
        let action = self
            .query_get
            .get(&Key::from_bytes(b"action".to_vec()))
            .cloned();
        match action {
            Some(Value::String(v)) if !v.is_empty() => {
                let action = esc_attr(ctx, &v)?;
                self.w("\t\t\t\t\t\t<input type=\"hidden\" name=\"action\" value=\"");
                self.wb(&action);
                self.w("\" />\n\t\t\t\t\t");
            }
            _ => {}
        }
        let change_raw = wprs_feeds::i18n::translate(ctx, "Change").map_err(|e| e.to_string())?;
        let change_attr = esc_attr(ctx, change_raw.as_bytes())?;
        self.w("\n\t\t\t\t\t\t<input type=\"submit\" class=\"button\" value=\"");
        self.wb(&change_attr);
        self.w("\">\n\n\t\t\t\t\t</form>\n\t\t\t\t</div>\n\t\t");
        Ok(())
    }

    /// do_action( 'login_footer' ): wp_print_footer_scripts (20).
    fn login_footer_action(&mut self, ctx: &mut Ctx) -> Result<()> {
        do_action(ctx, "login_footer", &[]);
        if self.shake {
            self.inline_script(
                ctx,
                "document.querySelector('form').classList.add('shake');",
            )?;
        }
        let settings = self.settings(ctx)?;
        let mut out = Vec::new();
        wprs_scripts::wp_print_footer_scripts(
            ctx,
            &mut self.scripts,
            &mut self.styles,
            &settings,
            &mut out,
        )
        .map_err(|e| e.to_string())?;
        self.wb(&out);
        Ok(())
    }

    /// the_privacy_policy_link( '<div class="privacy-policy-page-link">', '</div>' ).
    fn privacy_policy_link(&mut self, ctx: &mut Ctx) -> Result<()> {
        use wprs_theme::classic::{general, ob_get_clean, ob_start};

        ob_start(ctx);
        let result = general::the_privacy_policy_link(
            ctx,
            "<div class=\"privacy-policy-page-link\">",
            "</div>",
        );
        let link = ob_get_clean(ctx).expect("login privacy policy output buffer");
        result.map_err(|e| e.to_string())?;
        self.wb(&link);
        Ok(())
    }

    /// The 'login' action for GET or failed/interim POST requests.
    fn login(&mut self, ctx: &mut Ctx, headers: &mut Vec<(String, String)>) -> Result<()> {
        let customize_login = self.get("customize-login").is_some();
        let redirect_to = match self.get("redirect_to") {
            Some(Value::String(v)) => v.clone(),
            _ => admin_url(ctx, "", "admin")?,
        };
        if self.interim_success {
            let log_in_title =
                wprs_feeds::i18n::translate(ctx, "Log In").map_err(|e| e.to_string())?;
            let msg = tr(ctx, "You have logged in successfully.")?;
            let notice = admin_notice(msg.as_bytes(), "info", "", &["message"], true)?;
            self.header(ctx, &log_in_title, &notice, &WpError::default())?;
            return self.footer(ctx, "");
        }
        // wp_signon() with empty credentials yields empty_username and
        // empty_password, which an empty $_POST replaces by an empty WP_Error.
        let mut errors = WpError::default();
        if !self.post.is_empty()
            && !self.get("loggedout").is_some_and(Value::to_bool)
            && !self.get("reauth").is_some_and(Value::to_bool)
        {
            for failure in std::mem::take(&mut self.failures) {
                errors.add(failure.code, failure.message, false);
            }
        }
        if self.interim_login {
            errors.add(
                "expired",
                tr(
                    ctx,
                    "Your session has expired. Please log in to continue where you left off.",
                )?
                .into_bytes(),
                true,
            );
        } else if self.get("loggedout").is_some_and(|v| v.to_bool()) {
            errors.add(
                "loggedout",
                tr(ctx, "You are now logged out.")?.into_bytes(),
                true,
            );
        } else if self.get_string("registration").as_deref() == Some(b"disabled") {
            let err_prefix = tr(ctx, "Error:")?;
            let msg = tr(ctx, "User registration is currently not allowed.")?;
            errors.add(
                "registerdisabled",
                format!("<strong>{err_prefix}</strong> {msg}").into_bytes(),
                false,
            );
        } else if redirect_to
            .windows(b"about.php?updated".len())
            .any(|w| w == b"about.php?updated")
        {
            errors.add(
                "updated",
                tr(
                    ctx,
                    "<strong>You have successfully updated WPRS!</strong> Please log back in to see what&#8217;s new.",
                )?
                .into_bytes(),
                true,
            );
        } else if self.get_string("redirect_to").is_some_and(|r| {
            let needle = b"wp-admin/authorize-application.php";
            r.windows(needle.len()).any(|w| w == needle)
        }) {
            errors.add(
                "authorize_application",
                tr(ctx, "Please log in to authorize the application.")?.into_bytes(),
                true,
            );
        }
        if self.get("reauth").is_some_and(|v| v.to_bool()) {
            clear_auth_cookies(ctx, headers)?;
        }
        let log_in_title = wprs_feeds::i18n::translate(ctx, "Log In").map_err(|e| e.to_string())?;
        self.header(ctx, &log_in_title, b"", &errors)?;
        let has_errors = errors.has_errors();
        let mut aria = "";
        if has_errors {
            aria = " aria-describedby=\"login_error\"";
        }
        if has_errors && errors.errors[0].2 {
            aria = " aria-describedby=\"login-message\"";
        }
        self.scripts
            .enqueue("user-profile")
            .map_err(|e| e.to_string())?;
        self.scripts
            .enqueue("wp-tooltip")
            .map_err(|e| e.to_string())?;
        let action = site_url(ctx, "wp-login.php", Some("login_post"))?;
        let action = esc_url(ctx, &action)?;
        let lbl_user = wprs_feeds::i18n::translate(ctx, "Username or Email Address")
            .map_err(|e| e.to_string())?;
        let lbl_pass = wprs_feeds::i18n::translate(ctx, "Password").map_err(|e| e.to_string())?;
        let lbl_show_pw =
            wprs_feeds::i18n::translate(ctx, "Show password").map_err(|e| e.to_string())?;
        let lbl_show_pw_attr = esc_attr(ctx, lbl_show_pw.as_bytes())?;
        let lbl_remember =
            wprs_feeds::i18n::translate(ctx, "Remember Me").map_err(|e| e.to_string())?;
        let lbl_help = wprs_feeds::i18n::translate(ctx, "Help").map_err(|e| e.to_string())?;
        let lbl_help_text = wprs_feeds::i18n::translate(
            ctx,
            "Selecting \"Remember Me\" increases the length of time until you&#8217;re asked to log in again on this device. To keep your account secure, use this option only on your personal devices.",
        )
        .map_err(|e| e.to_string())?;
        let lbl_log_in_attr = esc_attr(ctx, log_in_title.as_bytes())?;
        self.w("\n\t\t<form name=\"loginform\" id=\"loginform\" action=\"");
        self.wb(&action);
        self.w("\" method=\"post\">\n\t\t\t<p>\n\t\t\t\t<label for=\"user_login\">");
        self.w(&lbl_user);
        self.w("</label>\n\t\t\t\t<input type=\"text\" name=\"log\" id=\"user_login\"");
        self.w(aria);
        self.w(" class=\"input ltr\" value=\"");
        let user_login = if matches!(errors.code(), Some("incorrect_password" | "empty_password")) {
            self.post
                .get(&Key::from_bytes(b"log".to_vec()))
                .cloned()
                .unwrap_or(Value::String(Vec::new()))
        } else {
            Value::String(Vec::new())
        };
        let user_login = bytes(user_login, "login field")?;
        self.wb(&esc_attr(ctx, &user_login)?);
        self.w("\" size=\"20\" autocapitalize=\"off\" autocomplete=\"username\" required=\"required\" />\n\t\t\t</p>\n\n\t\t\t<div class=\"user-pass-wrap\">\n\t\t\t\t<label for=\"user_pass\">");
        self.w(&lbl_pass);
        self.w("</label>\n\t\t\t\t<div class=\"wp-pwd\">\n\t\t\t\t\t<input type=\"password\" name=\"pwd\" id=\"user_pass\"");
        self.w(aria);
        self.w(" class=\"input password-input ltr\" value=\"\" size=\"20\" autocomplete=\"current-password\" spellcheck=\"false\" required=\"required\" />\n\t\t\t\t\t<button type=\"button\" class=\"button button-secondary wp-hide-pw hide-if-no-js\" data-toggle=\"0\" aria-label=\"");
        self.wb(&lbl_show_pw_attr);
        self.w("\">\n\t\t\t\t\t\t<span class=\"dashicons dashicons-visibility\" aria-hidden=\"true\"></span>\n\t\t\t\t\t</button>\n\t\t\t\t</div>\n\t\t\t</div>\n\t\t\t");
        do_action(ctx, "login_form", &[]);
        let help = filter(
            ctx,
            "login_remember_me_help_text",
            lbl_help_text.as_bytes(),
            &[],
        )?;
        self.w("\t\t\t<p class=\"forgetmenot\">\n\t\t\t\t<input name=\"rememberme\" type=\"checkbox\" id=\"rememberme\" value=\"forever\" ");
        if self
            .post
            .get(&Key::from_bytes(b"rememberme".to_vec()))
            .is_some_and(Value::to_bool)
        {
            self.w(" checked='checked'");
        }
        self.w(" />\n\t\t\t\t<label for=\"rememberme\">");
        self.w(&lbl_remember);
        self.w("</label>\n\t\t\t\t");
        let toggletip = toggletip(ctx, &help, "rememberme-help-toggletip", &lbl_help)?;
        self.wb(&toggletip);
        self.w("\t\t\t</p>\n\t\t\t<p class=\"submit\">\n\t\t\t\t<input type=\"submit\" name=\"wp-submit\" id=\"wp-submit\" class=\"button button-primary button-large\" value=\"");
        self.wb(&lbl_log_in_attr);
        self.w("\" />\n\t\t\t\t");
        if self.interim_login {
            self.w("\t\t\t\t\t<input type=\"hidden\" name=\"interim-login\" value=\"1\" />\n\t\t\t\t\t");
        } else {
            let redirect = esc_attr(ctx, &redirect_to)?;
            self.w("\t\t\t\t\t<input type=\"hidden\" name=\"redirect_to\" value=\"");
            self.wb(&redirect);
            self.w("\" />\n\t\t\t\t\t");
        }
        if customize_login {
            self.w("\t\t\t\t\t<input type=\"hidden\" name=\"customize-login\" value=\"1\" />\n\t\t\t\t\t");
        }
        self.w("\t\t\t\t<input type=\"hidden\" name=\"testcookie\" value=\"1\" />\n\t\t\t</p>\n\t\t</form>\n\n\t\t");
        if !self.interim_login {
            self.w("\t\t\t<p id=\"nav\">\n\t\t\t\t");
            if option(ctx, "users_can_register")?.to_bool() {
                let link = registration_link(ctx)?;
                self.wb(&link);
                let separator = esc_html(ctx, &self.separator.clone())?;
                self.wb(&separator);
            }
            let lost = wp_lostpassword_url(ctx)?;
            let lost = esc_url(ctx, &lost)?;
            let lbl_lost = wprs_feeds::i18n::translate(ctx, "Lost your password?")
                .map_err(|e| e.to_string())?;
            let link = [
                b"<a class=\"wp-login-lost-password\" href=\"".as_slice(),
                &lost,
                b"\">",
                lbl_lost.as_bytes(),
                b"</a>",
            ]
            .concat();
            let link = filter(ctx, "lost_password_html_link", &link, &[])?;
            self.wb(&link);
            self.w("\t\t\t</p>\n\t\t\t");
        }
        let mut script = String::from("function wp_attempt_focus() {setTimeout( function() {try {");
        if !user_login.is_empty() && user_login != b"0" {
            script.push_str("d = document.getElementById( \"user_pass\" ); d.value = \"\";");
        } else {
            script.push_str("d = document.getElementById( \"user_login\" );");
            if errors.code() == Some("invalid_username") {
                script.push_str("d.value = \"\";");
            }
        }
        script.push_str("d.focus(); d.select();} catch( er ) {}}, 200);}\n");
        if apply_filters(ctx, "enable_login_autofocus", Value::Bool(true), &[]).to_bool() {
            script.push_str("wp_attempt_focus();\n");
        }
        script.push_str("if ( typeof wpOnload === 'function' ) { wpOnload() }");
        self.inline_script(ctx, &script)?;
        if self.interim_login {
            let script = wprs_scripts::wp_remove_surrounding_empty_script_tags(
                "\t\t\t<script>\n\t\t\t( function() {\n\t\t\t\ttry {\n\t\t\t\t\tvar i, links = document.getElementsByTagName( 'a' );\n\t\t\t\t\tfor ( i in links ) {\n\t\t\t\t\t\tif ( links[i].href ) {\n\t\t\t\t\t\t\tlinks[i].target = '_blank';\n\t\t\t\t\t\t}\n\t\t\t\t\t}\n\t\t\t\t} catch( er ) {}\n\t\t\t}());\n\t\t\t</script>\n\t\t\t",
            )
            .map_err(|e| e.to_string())?;
            self.inline_script(ctx, &script)?;
        }
        self.footer(ctx, "")
    }

    /// The 'lostpassword' / 'retrievepassword' action on GET.
    fn lost_password(&mut self, ctx: &mut Ctx, mut errors: WpError) -> Result<()> {
        let mut user_login = Vec::new();
        if ctx.method == "POST"
            && let Some(Value::String(v)) = self.post.get(&Key::from_bytes(b"user_login".to_vec()))
        {
            user_login = v.clone();
        }
        match self.get_string("error").as_deref() {
            Some(b"invalidkey") => errors.add(
                "invalidkey",
                tr(
                    ctx,
                    "<strong>Error:</strong> Your password reset link appears to be invalid. Please request a new link below.",
                )?
                .into_bytes(),
                false,
            ),
            Some(b"expiredkey") => errors.add(
                "expiredkey",
                tr(
                    ctx,
                    "<strong>Error:</strong> Your password reset link has expired. Please request a new link below.",
                )?
                .into_bytes(),
                false,
            ),
            _ => {}
        }
        let requested = match self.get("redirect_to") {
            Some(Value::String(v)) if !v.is_empty() && v != b"0" => v.clone(),
            _ => Vec::new(),
        };
        let redirect_to = filter(ctx, "lostpassword_redirect", &requested, &[])?;
        do_action(ctx, "lost_password", &[]);
        let notice_text = tr(
            ctx,
            "Please enter your username or email address. You will receive an email message with instructions on how to reset your password.",
        )?;
        let notice = admin_notice(notice_text.as_bytes(), "info", "", &["message"], true)?;
        let title_lost = tr(ctx, "Lost Password")?;
        self.header(ctx, &title_lost, &notice, &errors)?;
        let action = site_url(ctx, "wp-login.php?action=lostpassword", Some("login_post"))?;
        let action = esc_url(ctx, &action)?;
        let lbl_user = tr(ctx, "Username or Email Address")?;
        let lbl_submit_raw = tr(ctx, "Get New Password")?;
        let lbl_submit = esc_attr(ctx, lbl_submit_raw.as_bytes())?;
        let lbl_login = tr(ctx, "Log in")?;
        self.w("\n\t\t<form name=\"lostpasswordform\" id=\"lostpasswordform\" action=\"");
        self.wb(&action);
        self.w("\" method=\"post\">\n\t\t\t<p>\n\t\t\t\t<label for=\"user_login\">");
        self.w(&lbl_user);
        self.w("</label>\n\t\t\t\t<input type=\"text\" name=\"user_login\" id=\"user_login\" class=\"input ltr\" value=\"");
        let value = esc_attr(ctx, &user_login)?;
        self.wb(&value);
        self.w("\" size=\"20\" autocapitalize=\"off\" autocomplete=\"username\" required=\"required\" />\n\t\t\t</p>\n\t\t\t");
        do_action(ctx, "lostpassword_form", &[]);
        let redirect = esc_attr(ctx, &redirect_to)?;
        self.w("\t\t\t<input type=\"hidden\" name=\"redirect_to\" value=\"");
        self.wb(&redirect);
        self.w("\" />\n\t\t\t<p class=\"submit\">\n\t\t\t\t<input type=\"submit\" name=\"wp-submit\" id=\"wp-submit\" class=\"button button-primary button-large\" value=\"");
        self.wb(&lbl_submit);
        self.w("\" />\n\t\t\t</p>\n\t\t</form>\n\n\t\t<p id=\"nav\">\n\t\t\t<a class=\"wp-login-log-in\" href=\"");
        let login = wp_login_url(ctx)?;
        let login = esc_url(ctx, &login)?;
        self.wb(&login);
        self.w("\">");
        self.w(&lbl_login);
        self.w("</a>\n\t\t\t");
        self.register_nav(ctx)?;
        self.w("\t\t</p>\n\t\t");
        self.footer(ctx, "user_login")
    }

    /// user.php::retrieve_password() for a lost-password POST. Ok(None) is
    /// success (wp-login.php then redirects); otherwise the errors to show.
    fn retrieve_password(&mut self, ctx: &mut Ctx) -> Result<Option<WpError>> {
        let raw = match self.post.get(&Key::from_bytes(b"user_login".to_vec())) {
            Some(Value::String(v)) if !v.is_empty() && v != b"0" => v.clone(),
            Some(Value::String(_)) | None => Vec::new(),
            Some(_) => Vec::new(),
        };
        Self::retrieve_password_for(ctx, &raw)
    }

    /// retrieve_password( $user_login ) with the login (or $_POST's) given.
    pub(crate) fn retrieve_password_for(ctx: &mut Ctx, raw: &[u8]) -> Result<Option<WpError>> {
        require_unhooked(ctx, "random_password")?;
        let mut errors = WpError::default();
        let user_login = wprs_auth::pluggable::php_trim(raw).to_vec();
        let mut user_id = None;
        if user_login.is_empty() || user_login == b"0" {
            errors.add(
                "empty_username",
                tr(
                    ctx,
                    "<strong>Error:</strong> Please enter a username or email address.",
                )?
                .into_bytes(),
                false,
            );
        } else if user_login
            .iter()
            .position(|b| *b == b'@')
            .is_some_and(|at| at > 0)
        {
            use wprs_query::QueryContext;
            let escaped = String::from_utf8(wprs_db::esc_sql(&user_login))
                .map_err(|_| "non-UTF-8 lost-password email".to_string())?;
            let prefix = ctx.table_prefix();
            let rows = ctx
                .query_rows(&format!(
                    "SELECT ID FROM {prefix}users WHERE user_email = '{escaped}' LIMIT 1"
                ))
                .map_err(|e| e.to_string())?;
            user_id = rows
                .first()
                .and_then(|row| wprs_query::wp_query::post_field(row, "ID"))
                .map(|id| Value::String(id.to_vec()).to_int() as u64);
            if user_id.is_none() {
                use wprs_auth::cookie::SessionStore;
                user_id = ctx
                    .user_by_login(&user_login)
                    .map_err(|e| e.to_string())?
                    .map(|u| u.id);
            }
            if user_id.is_none() {
                errors.add(
                    "invalid_email",
                    tr(
                        ctx,
                        "<strong>Error:</strong> There is no account with that username or email address.",
                    )?
                    .into_bytes(),
                    false,
                );
            }
        } else {
            use wprs_auth::cookie::SessionStore;
            user_id = ctx
                .user_by_login(&user_login)
                .map_err(|e| e.to_string())?
                .map(|u| u.id);
        }
        let user_val = match user_id {
            Some(uid) => {
                let mut properties = PhpArray::new();
                properties.insert(Key::from_bytes(b"ID".to_vec()), Value::Int(uid as i64));
                Value::Object {
                    class: "WP_User".into(),
                    properties,
                }
            }
            None => Value::Bool(false),
        };
        let err_val = errors.to_value();
        let filtered_user = apply_filters(
            ctx,
            "lostpassword_user_data",
            user_val,
            std::slice::from_ref(&err_val),
        );
        user_id = match &filtered_user {
            Value::Object {
                class, properties, ..
            } if class.eq_ignore_ascii_case("WP_User") => properties
                .get(&Key::from_bytes(b"ID".to_vec()))
                .map(|v| v.to_int().max(0) as u64)
                .filter(|&id| id > 0),
            Value::Bool(false) | Value::Null => None,
            _ => user_id,
        };
        do_action(
            ctx,
            "lostpassword_post",
            &[err_val.clone(), filtered_user.clone()],
        );
        let filtered_err = apply_filters(
            ctx,
            "lostpassword_errors",
            err_val,
            std::slice::from_ref(&filtered_user),
        );
        errors = WpError::from_value(filtered_err, errors);
        if errors.has_errors() {
            return Ok(Some(errors));
        }
        let Some(user_id) = user_id else {
            errors.add(
                "invalidcombo",
                tr(
                    ctx,
                    "<strong>Error:</strong> There is no account with that username or email address.",
                )?
                .into_bytes(),
                false,
            );
            return Ok(Some(errors));
        };
        let user_object = || {
            let mut properties = PhpArray::new();
            properties.insert(Key::from_bytes(b"ID".to_vec()), Value::Int(user_id as i64));
            Value::Object {
                class: "WP_User".into(),
                properties,
            }
        };
        let row = {
            use wprs_query::QueryContext;
            let prefix = ctx.table_prefix();
            ctx.query_rows(&format!(
                "SELECT user_login, user_email FROM {prefix}users WHERE ID = {user_id} LIMIT 1"
            ))
            .map_err(|e| e.to_string())?
            .into_iter()
            .next()
            .ok_or("lost-password user row")?
        };
        let column = |name| {
            wprs_query::wp_query::post_field(&row, name)
                .unwrap_or_default()
                .to_vec()
        };
        let user_login = column("user_login");
        let user_email = column("user_email");
        do_action(
            ctx,
            "retreive_password",
            &[Value::String(user_login.clone())],
        );
        if !apply_filters(
            ctx,
            "send_retrieve_password_email",
            Value::Bool(true),
            &[Value::String(user_login.clone()), user_object()],
        )
        .to_bool()
        {
            return Ok(None);
        }

        // get_password_reset_key().
        let Some(key) = get_password_reset_key(ctx, user_id, &user_login)? else {
            errors.add(
                "no_password_reset",
                b"Password reset is not allowed for this user".to_vec(),
                false,
            );
            return Ok(Some(errors));
        };
        ctx.cache.flush();

        let user_locale = {
            use wprs_query::QueryContext;
            let prefix = ctx.table_prefix();
            ctx.query_rows(&format!(
                "SELECT meta_value FROM {prefix}usermeta WHERE user_id = {user_id} AND meta_key = 'locale' ORDER BY umeta_id LIMIT 1"
            ))
            .map_err(|e| e.to_string())?
            .first()
            .and_then(|r| wprs_query::wp_query::post_field(r, "meta_value").map(<[u8]>::to_vec))
            .unwrap_or_default()
        };
        let locale = sanitize_locale(&user_locale);
        let blogname = option_bytes(ctx, "blogname")?;
        let site_name =
            wprs_mail::notify::wp_specialchars_decode(&blogname, wprs_mail::notify::Quotes::Both);
        let mut message =
            b"Someone has requested a password reset for the following account:\r\n\r\n".to_vec();
        message.extend_from_slice(b"Site Name: ");
        message.extend_from_slice(&site_name);
        message.extend_from_slice(b"\r\n\r\nUsername: ");
        message.extend_from_slice(&user_login);
        message.extend_from_slice(
            b"\r\n\r\nIf this was a mistake, ignore this email and nothing will happen.\r\n\r\n",
        );
        message.extend_from_slice(b"To reset your password, visit the following address:\r\n\r\n");
        let path = format!(
            "wp-login.php?login={}&key={}&action=rp",
            wprs_mail::notify::rawurlencode(&user_login),
            lossy(&key)
        );
        let url = site_url(ctx, &path, Some("login"))?;
        message.extend_from_slice(&url);
        message.extend_from_slice(format!("&wp_lang={locale}\r\n\r\n").as_bytes());
        // Only for a logged-out requester (! is_user_logged_in()).
        if ctx.current_user == 0
            && let Some(ip) = ctx.request_ip.clone().filter(|ip| !ip.is_empty())
        {
            message.extend_from_slice(
                format!("This password reset request originated from the IP address {ip}.\r\n")
                    .as_bytes(),
            );
        }
        let title = [b"[".as_slice(), &site_name, b"] Password Reset"].concat();
        let title = filter(
            ctx,
            "retrieve_password_title",
            &title,
            &[Value::String(user_login.clone()), user_object()],
        )?;
        let message = apply_filters(
            ctx,
            "retrieve_password_message",
            Value::String(message),
            &[
                Value::String(key.clone()),
                Value::String(user_login.clone()),
                user_object(),
            ],
        );
        if !message.to_bool() {
            return Ok(None);
        }
        let mut defaults = PhpArray::new();
        defaults.insert(Key::from_bytes(b"to".to_vec()), Value::String(user_email));
        defaults.insert(Key::from_bytes(b"subject".to_vec()), Value::String(title));
        defaults.insert(Key::from_bytes(b"message".to_vec()), message);
        defaults.insert(
            Key::from_bytes(b"headers".to_vec()),
            Value::String(Vec::new()),
        );
        let filtered = apply_filters(
            ctx,
            "retrieve_password_notification_email",
            Value::Array(defaults.clone()),
            &[
                Value::String(key.clone()),
                Value::String(user_login.clone()),
                user_object(),
            ],
        );
        let mut email = defaults;
        if let Value::Array(filtered) = filtered {
            for (name, value) in filtered.iter() {
                email.insert(name.clone(), value.clone());
            }
        }
        let values: Vec<Value> = email.iter().map(|(_, v)| v.clone()).collect();
        let subject = match &values[1] {
            Value::String(v) => Value::String(wprs_mail::notify::wp_specialchars_decode(
                v,
                wprs_mail::notify::Quotes::None,
            )),
            other => other.clone(),
        };
        let sent = wprs_mail::wp_mail(
            ctx,
            values[0].clone(),
            subject,
            values[2].clone(),
            values[3].clone(),
            Value::Array(PhpArray::new()),
        )
        .map_err(|e| e.to_string())?;
        if !sent.to_bool() {
            let err_msg = tr(
                ctx,
                "<strong>Error:</strong> The email could not be sent. Your site may not be correctly configured to send emails. <a href=\"https://wprs.dev/\">Get support for resetting your password</a>.",
            )?;
            errors.add(
                "retrieve_password_email_failure",
                err_msg.into_bytes(),
                false,
            );
            return Ok(Some(errors));
        }
        Ok(None)
    }

    /// The 'checkemail' action.
    fn check_email(&mut self, ctx: &mut Ctx) -> Result<()> {
        let mut errors = WpError::default();
        let login = wp_login_url(ctx)?;
        let login = esc_url(ctx, &login)?;
        let login_str = lossy(&login);
        match self.get_string("checkemail").as_deref() {
            Some(b"confirm") => {
                let tpl = tr(
                    ctx,
                    "Check your email for the confirmation link, then visit the <a href=\"%s\">login page</a>.",
                )?;
                errors.add(
                    "confirm",
                    tpl.replacen("%s", &login_str, 1).into_bytes(),
                    true,
                );
            }
            Some(b"registered") => {
                let tpl = tr(
                    ctx,
                    "Registration complete. Please check your email, then visit the <a href=\"%s\">login page</a>.",
                )?;
                errors.add(
                    "registered",
                    tpl.replacen("%s", &login_str, 1).into_bytes(),
                    true,
                );
            }
            Some(_) | None => {}
        }
        let title_check = tr(ctx, "Check your email")?;
        self.header(ctx, &title_check, b"", &errors)?;
        self.footer(ctx, "")
    }

    /// The 'confirm_admin_email' GET screen for logged-in administrators.
    fn confirm_admin_email_screen(&mut self, ctx: &mut Ctx, redirect_to: &[u8]) -> Result<()> {
        let title = tr(ctx, "Administration email verification")?;
        self.header(ctx, &title, b"", &WpError::default())?;
        let action = site_url(
            ctx,
            "wp-login.php?action=confirm_admin_email",
            Some("login_post"),
        )?;
        let action_esc = esc_url(ctx, &action)?;
        let admin_email = option_bytes(ctx, "admin_email")?;
        let admin_email_esc = esc_html(ctx, &admin_email)?;
        let redirect_esc = esc_attr(ctx, redirect_to)?;
        let remind_nonce = nonce(ctx, "remind_me_later")?;
        let login_base = site_url(ctx, "wp-login.php", Some("login"))?;
        let remind_url = add_query_arg(
            ctx,
            &[
                ("action", s("confirm_admin_email")),
                ("remind_me_later", text(&remind_nonce)),
                (
                    "redirect_to",
                    text(&wprs_formatting::query_arg::urlencode(redirect_to)),
                ),
            ],
            &login_base,
        )?;
        let remind_esc = esc_url(ctx, &remind_url)?;
        let update_url = admin_url(ctx, "options-general.php", "admin")?;
        let update_esc = esc_url(ctx, &update_url)?;
        let confirm_nonce = nonce(ctx, "confirm_admin_email")?;
        let heading = tr(ctx, "Administration email verification")?;
        let prompt = tr(
            ctx,
            "Please verify that the administration email for this website is still correct.",
        )?;
        let lbl_update = tr(ctx, "Update")?;
        let lbl_correct_raw = tr(ctx, "The email is correct")?;
        let lbl_correct = esc_attr(ctx, lbl_correct_raw.as_bytes())?;
        let lbl_remind = tr(ctx, "Remind me later")?;
        self.w("\n\t\t<form class=\"admin-email-confirm-form\" name=\"admin-email-confirm-form\" action=\"");
        self.wb(&action_esc);
        self.w("\" method=\"post\">\n\t\t\t<input type=\"hidden\" name=\"redirect_to\" value=\"");
        self.wb(&redirect_esc);
        self.w("\" />\n\t\t\t<input type=\"hidden\" name=\"_wpnonce\" value=\"");
        self.wb(&esc_attr(ctx, &confirm_nonce)?);
        self.w("\" />\n\t\t\t<h1 class=\"admin-email__heading\">");
        self.w(&heading);
        self.w("</h1>\n\t\t\t<p class=\"admin-email__details\">");
        self.w(&prompt);
        self.w("</p>\n\t\t\t<p class=\"admin-email__details\"><strong>");
        self.wb(&admin_email_esc);
        self.w("</strong></p>\n\t\t\t<div class=\"admin-email__actions\">\n\t\t\t\t<div class=\"admin-email__actions-primary\">\n\t\t\t\t\t<a class=\"button button-large\" href=\"");
        self.wb(&update_esc);
        self.w("\">");
        self.w(&lbl_update);
        self.w("</a>\n\t\t\t\t\t<input type=\"submit\" name=\"correct-admin-email\" id=\"correct-admin-email\" class=\"button button-primary button-large\" value=\"");
        self.wb(&lbl_correct);
        self.w("\" />\n\t\t\t\t</div>\n\t\t\t\t<div class=\"admin-email__actions-secondary\">\n\t\t\t\t\t<a href=\"");
        self.wb(&remind_esc);
        self.w("\">");
        self.w(&lbl_remind);
        self.w("</a>\n\t\t\t\t</div>\n\t\t\t</div>\n\t\t</form>\n\t\t");
        self.footer(ctx, "")
    }
}

/// The WordPress installation directory (`serve --root`), whose
/// `wp-content/languages` is WP_LANG_DIR.
pub static INSTALL_ROOT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// php's basename( $path, $suffix ) for a file name without directories.
fn strip_suffix<'a>(name: &'a [u8], suffix: &[u8]) -> &'a [u8] {
    if name.len() > suffix.len() && name.ends_with(suffix) {
        &name[..name.len() - suffix.len()]
    } else {
        name
    }
}

/// glob( $path . '*' . $suffix ): sorted names in WP_LANG_DIR with the suffix.
fn glob_language_files(dir: &std::path::Path, suffix: &[u8]) -> Result<Vec<Vec<u8>>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("reading WP_LANG_DIR: {e}")),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("reading WP_LANG_DIR: {e}"))?;
        let name = wprs_php::os_str_to_bytes(&entry.file_name());
        if !name.starts_with(b".") && name.ends_with(suffix) {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// l10n.php::get_available_languages() for WP_LANG_DIR, through
/// WP_Textdomain_Registry::get_language_files_from_path.
pub(crate) fn get_available_languages(ctx: &mut Ctx) -> Result<Vec<Vec<u8>>> {
    require_unhooked(ctx, "pre_get_language_files_from_path")?;
    require_unhooked(ctx, "get_available_languages")?;
    let Some(root) = INSTALL_ROOT.get() else {
        return Ok(Vec::new());
    };
    let dir = root.join("wp-content").join("languages");
    let mut files = glob_language_files(&dir, b".mo")?;
    files.extend(glob_language_files(&dir, b".l10n.php")?);
    let mut languages: Vec<Vec<u8>> = Vec::new();
    for file in &files {
        let name = strip_suffix(strip_suffix(file, b".mo"), b".l10n.php");
        if !name.starts_with(b"continents-cities")
            && !name.starts_with(b"ms-")
            && !name.starts_with(b"admin-")
            && !languages.iter().any(|l| l == name)
        {
            languages.push(name.to_vec());
        }
    }
    Ok(languages)
}

/// Sanitize a locale string to WordPress's `[A-Za-z0-9_-]` subset, falling back
/// to `"en_US"` when empty.
fn sanitize_locale(raw: &[u8]) -> String {
    let cleaned: String = raw
        .iter()
        .copied()
        .filter(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
        .map(char::from)
        .collect();
    if cleaned.is_empty() {
        String::from("en_US")
    } else {
        cleaned
    }
}

/// l10n.php::determine_locale() on wp-login.php without wp_lang (refused in
/// serve) and with the default site locale (WPLANG empty; refused otherwise).
fn determine_locale(ctx: &mut Ctx) -> Result<Vec<u8>> {
    require_unhooked(ctx, "pre_determine_locale")?;
    require_unhooked(ctx, "locale")?;
    require_unhooked(ctx, "determine_locale")?;
    let wplang = option_bytes(ctx, "WPLANG")?;
    if wplang.is_empty() {
        Ok(b"en_US".to_vec())
    } else {
        Ok(wplang)
    }
}

/// formatting.php::sanitize_url( $url ): esc_url( $url, null, 'db' ).
pub(crate) fn sanitize_url(ctx: &mut Ctx, url: &[u8]) -> Result<Vec<u8>> {
    let value = wprs_formatting::url::esc_url(ctx, text(url), Value::Null, s("db"))
        .map_err(|e| e.to_string())?;
    bytes(value, "sanitize_url")
}

/// general-template.php::selected( $selected, $current, false ) for strings.
fn selected_attr(selected: &[u8], current: &[u8]) -> &'static str {
    if selected == current {
        " selected='selected'"
    } else {
        ""
    }
}

/// l10n.php::wp_dropdown_languages() with login_footer's arguments:
/// id language-switcher-locales, name wp_lang, show_available_translations
/// false, explicit_option_en_us true and echo.
fn wp_dropdown_languages(ctx: &mut Ctx, languages: &[Vec<u8>], selected: &[u8]) -> Result<Vec<u8>> {
    // translation-install.php::wp_get_available_translations().
    let translations = if ctx.installing {
        PhpArray::new()
    } else {
        match wprs_options::site_transients::get(ctx, "available_translations")
            .map_err(|e| e.to_string())?
        {
            Value::Array(array) => array,
            // wprs never contacts wordpress.org (SPEC §6.21); when the site
            // transient is absent or malformed, fall back to an empty array.
            _ => PhpArray::new(),
        }
    };
    let mut structure: Vec<Vec<u8>> = Vec::new();
    // show_option_en_us with explicit_option_en_us.
    structure.push(
        [
            b"<option value=\"en_US\" lang=\"en\" data-installed=\"1\"".as_slice(),
            selected_attr(b"", selected).as_bytes(),
            b">English (United States)</option>",
        ]
        .concat(),
    );
    for locale in languages {
        let (language, native_name, lang) = match translations.get(&Key::from_bytes(locale.clone()))
        {
            Some(Value::Array(translation)) => {
                let get = |name: &str| translation.get(&Key::from_bytes(name.as_bytes().to_vec()));
                let language = match get("language") {
                    Some(Value::String(v)) => v.clone(),
                    _ => locale.clone(),
                };
                let native_name = match get("native_name") {
                    Some(Value::String(v)) => v.clone(),
                    _ => locale.clone(),
                };
                // current( $translation['iso'] ).
                let lang = match get("iso") {
                    Some(Value::Array(iso)) => match iso.iter().next() {
                        Some((_, Value::String(v))) => v.clone(),
                        _ => Vec::new(),
                    },
                    _ => Vec::new(),
                };
                (language, native_name, lang)
            }
            _ => (locale.clone(), locale.clone(), Vec::new()),
        };
        let value = esc_attr(ctx, &language)?;
        let lang = esc_attr(ctx, &lang)?;
        let name = esc_html(ctx, &native_name)?;
        structure.push(
            [
                b"<option value=\"".as_slice(),
                &value,
                b"\" lang=\"",
                &lang,
                b"\"",
                selected_attr(&language, selected).as_bytes(),
                b" data-installed=\"1\">",
                &name,
                b"</option>",
            ]
            .concat(),
        );
    }
    let mut output = b"<select name=\"wp_lang\" id=\"language-switcher-locales\">".to_vec();
    output.extend(structure.join(&b"\n"[..]));
    output.extend_from_slice(b"</select>");
    Ok(output)
}

/// wp_get_toggletip( $content, array( 'id' => $id, 'label' => $label ) ).
fn toggletip(ctx: &mut Ctx, content: &[u8], id: &str, label: &str) -> Result<Vec<u8>> {
    use wprs_html::tag_processor::{AttributeValue, Query, TagProcessor};
    let content = content.trim_ascii();
    if content.is_empty() {
        return Ok(Vec::new());
    }
    let mut processor =
        TagProcessor::new(b"<button type=\"button\"><span></span></button>".to_vec());
    let button = Query {
        tag_name: Some(b"button".to_vec()),
        ..Default::default()
    };
    if !processor.next_tag(Some(&button)) {
        return Ok(Vec::new());
    }
    if processor.get_attribute(b"aria-label").is_none() {
        processor.set_attribute(
            b"aria-label",
            AttributeValue::Text(label.as_bytes().to_vec()),
        );
    }
    processor.add_class(b"wp-tooltip__toggle");
    processor.set_attribute(
        b"popovertarget",
        AttributeValue::Text(id.as_bytes().to_vec()),
    );
    processor.set_attribute(b"aria-haspopup", AttributeValue::Text(b"dialog".to_vec()));
    let span = Query {
        tag_name: Some(b"span".to_vec()),
        ..Default::default()
    };
    if processor.next_tag(Some(&span)) {
        processor.set_attribute(
            b"class",
            AttributeValue::Text(b"dashicons dashicons-editor-help".to_vec()),
        );
        processor.set_attribute(b"aria-hidden", AttributeValue::Text(b"true".to_vec()));
    }
    let button = processor.get_updated_html();
    let classes = esc_attr(ctx, b"wp-tooltip wp-is-toggletip")?;
    let id = esc_attr(ctx, id.as_bytes())?;
    let label = esc_attr(ctx, label.as_bytes())?;
    let content = esc_html(ctx, content)?;
    let close_raw = wprs_feeds::i18n::translate(ctx, "Close").map_err(|e| e.to_string())?;
    let close = esc_attr(ctx, close_raw.as_bytes())?;
    Ok([
        b"<span class=\"".as_slice(),
        &classes,
        b"\">\n\t\t\t\t",
        &button,
        b"\n\t\t\t\t<span popover=\"auto\" id=\"",
        &id,
        b"\" class=\"wp-tooltip__bubble\" role=\"dialog\" aria-label=\"",
        &label,
        b"\" tabindex=\"-1\" autofocus><span id=\"",
        &id,
        b"-text\" class=\"wp-tooltip__text\">",
        &content,
        b"</span><button type=\"button\" class=\"wp-tooltip__close\" popovertarget=\"",
        &id,
        b"\" popovertargetaction=\"hide\" aria-label=\"",
        &close,
        b"\"><span class=\"dashicons dashicons-no-alt\" aria-hidden=\"true\"></span></button></span></span>",
    ]
    .concat())
}

/// add_magic_quotes( $_GET ) from wp_magic_quotes(): addslashes on every
/// string value, recursively.
pub fn add_magic_quotes(array: PhpArray) -> PhpArray {
    let mut slashed = PhpArray::new();
    for (key, value) in array.iter() {
        let value = match value {
            Value::String(v) => {
                let mut out = Vec::with_capacity(v.len());
                for b in v {
                    match b {
                        b'\'' | b'"' | b'\\' => out.extend([b'\\', *b]),
                        0 => out.extend(b"\\0"),
                        _ => out.push(*b),
                    }
                }
                Value::String(out)
            }
            Value::Array(inner) => Value::Array(add_magic_quotes(inner.clone())),
            other => other.clone(),
        };
        slashed.insert(key.clone(), value);
    }
    slashed
}

/// Hooks whose callbacks take objects or interleave output with the page.
const UNHOOKED: &[&str] = &[
    "login_head",
    "login_enqueue_scripts",
    "login_header",
    "login_footer",
    "login_form",
    "lostpassword_form",
    "lost_password",
    "login_body_class",
    "login_headertitle",
    "login_errors",
    "login_messages",
    "login_redirect",
    "shake_error_codes",
    "wp_login_errors",
    "wp_admin_notice",
    "wp_admin_notice_args",
    "wp_admin_notice_markup",
    "wp_error_added",
    "authenticate",
    "wp_authenticate",
    "secure_signon_cookie",
    "wp_login_failed",
    "locale",
    "determine_locale",
    "language_attributes",
    "nocache_headers",
    "wp_robots",
    "wp_resource_hints",
    "logout_redirect",
    "wp_die_handler",
];

/// Parses `application/x-www-form-urlencoded` bytes into a flat `PhpArray`.
/// Uses `wprs_php::functions::parse_str` first; if that returns `None` (for
/// example because a browser extension injected an array-valued field like
/// `extra[]=1`), falls back to parsing scalar `key=value` pairs and skipping
/// bracketed array keys so everyday form submissions never fail with 501.
pub(crate) fn parse_form_urlencoded_flat(body: &[u8]) -> PhpArray {
    if let Some(parsed) = wprs_php::functions::parse_str(body) {
        return parsed;
    }
    let mut out = PhpArray::new();
    for pair in body.split(|&b| b == b'&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_k, raw_v) = match pair.iter().position(|&b| b == b'=') {
            Some(eq) => (&pair[..eq], &pair[eq + 1..]),
            None => (pair, &b""[..]),
        };
        let key = wprs_php::functions::urldecode(raw_k);
        if key.is_empty() || key.contains(&b'[') {
            continue;
        }
        let val = wprs_php::functions::urldecode(raw_v);
        out.insert(Key::from_bytes(key), Value::String(val));
    }
    out
}

/// Extracts simple non-file text fields from a `multipart/form-data` request
/// body into a `PhpArray`.
pub(crate) fn parse_multipart_form_fields(body: &[u8], content_type: Option<&[u8]>) -> PhpArray {
    let mut out = PhpArray::new();
    let Some(ct) = content_type else {
        return out;
    };
    let ct_str = String::from_utf8_lossy(ct);
    let Some(boundary) = ct_str.split(';').skip(1).find_map(|param| {
        let trimmed = param.trim();
        let (k, v) = trimmed.split_once('=')?;
        if k.trim().eq_ignore_ascii_case("boundary") {
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(v);
            (!v.is_empty()).then(|| v.as_bytes().to_vec())
        } else {
            None
        }
    }) else {
        return out;
    };
    let mut delim = Vec::with_capacity(boundary.len() + 2);
    delim.extend_from_slice(b"--");
    delim.extend_from_slice(&boundary);
    const MAX_MULTIPART_FIELDS: usize = 1000;
    let mut pos = 0;
    let mut field_count = 0usize;
    while let Some(rel) = body[pos..].windows(delim.len()).position(|w| w == delim) {
        if field_count >= MAX_MULTIPART_FIELDS {
            break;
        }
        field_count += 1;
        let start = pos + rel + delim.len();
        if body[start..].starts_with(b"--") {
            break;
        }
        let part_start = if body[start..].starts_with(b"\r\n") {
            start + 2
        } else if body[start..].starts_with(b"\n") {
            start + 1
        } else {
            start
        };
        let Some(next_rel) = body[part_start..]
            .windows(delim.len())
            .position(|w| w == delim)
        else {
            break;
        };
        let mut part = &body[part_start..part_start + next_rel];
        if let Some(stripped) = part.strip_suffix(b"\r\n") {
            part = stripped;
        } else if let Some(stripped) = part.strip_suffix(b"\n") {
            part = stripped;
        }
        let header_split = part
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|p| (p, p + 4))
            .or_else(|| {
                part.windows(2)
                    .position(|w| w == b"\n\n")
                    .map(|p| (p, p + 2))
            });
        if let Some((hdr_end, val_start)) = header_split {
            let hdrs = String::from_utf8_lossy(&part[..hdr_end]);
            let val = &part[val_start..];
            for line in hdrs.lines() {
                let lower = line.to_ascii_lowercase();
                if lower.starts_with("content-disposition:") {
                    let has_filename = lower.contains("filename=");
                    if !has_filename && let Some(idx) = lower.find("name=\"") {
                        let rest = &line[idx + 6..];
                        if let Some(end_q) = rest.find('"') {
                            let name = &rest[..end_q];
                            if !name.is_empty() && !name.contains('[') {
                                out.insert(
                                    Key::from_bytes(name.as_bytes().to_vec()),
                                    Value::String(val.to_vec()),
                                );
                            }
                        }
                    }
                }
            }
        }
        pos = part_start + next_rel;
    }
    out
}

/// wp-login.php GET and POST handler.
pub fn serve(ctx: &mut Ctx, query: &str) -> Result<Option<Response>> {
    if !matches!(ctx.method.as_str(), "GET" | "POST") {
        return Ok(None);
    }
    if let Some(constant) = ctx.unported_login_constant {
        return unsupported(&format!("the {constant} constant"));
    }
    // Only refuse non-HTML JSON/XML API clients; browsers that include
    // `text/html` in their Accept header always receive HTML.
    if ctx.accept.as_ref().is_some_and(|accept| {
        accept_may_select_json_or_xml(accept)
            && !accept
                .to_ascii_lowercase()
                .windows(9)
                .any(|w| w == b"text/html")
    }) {
        return unsupported("JSON or XML Accept headers");
    }
    let get = parse_form_urlencoded_flat(query.as_bytes());
    let raw_post = if ctx.method == "POST" {
        let ct = ctx
            .rest_body
            .1
            .as_ref()
            .and_then(|v| {
                v.split(|b| *b == b';')
                    .next()
                    .map(|v| v.trim_ascii().to_ascii_lowercase())
            })
            .unwrap_or_default();
        if ctx.rest_body.0.is_empty() {
            PhpArray::new()
        } else if ct == b"application/x-www-form-urlencoded" || ct.is_empty() {
            parse_form_urlencoded_flat(&ctx.rest_body.0)
        } else if ct.starts_with(b"multipart/") {
            parse_multipart_form_fields(&ctx.rest_body.0, ctx.rest_body.1.as_deref())
        } else {
            return unsupported("non-form POST login");
        }
    } else {
        PhpArray::new()
    };
    let post = add_magic_quotes(raw_post.clone());
    let mut get = add_magic_quotes(get);
    let query_get = get.clone();
    for (key, value) in post.iter() {
        get.insert(key.clone(), value.clone());
    }

    for hook in UNHOOKED {
        require_unhooked(ctx, hook)?;
    }
    for name in ["siteurl", "home"] {
        let val = option_bytes(ctx, name)?;
        if !(val.starts_with(b"http://") || val.starts_with(b"https://")) {
            return unsupported("non-HTTP(S) site URLs");
        }
    }
    let html_type = {
        let val = option_bytes(ctx, "html_type")?;
        if val.is_empty() {
            b"text/html".to_vec()
        } else if val != b"text/html" {
            return unsupported("non-HTML html_type");
        } else {
            val
        }
    };
    let key = |name: &str| Key::from_bytes(name.as_bytes().to_vec());
    // Gracefully accept any `wp_lang` value: emit the cookie for `en_US`,
    // otherwise proceed with the default locale instead of returning 501.
    let wp_lang = matches!(
        get.get(&key("wp_lang")),
        Some(Value::String(lang)) if lang == b"en_US"
    );
    let mut action = match get.get(&key("action")) {
        Some(Value::String(a)) => lossy(a),
        _ => "login".to_string(),
    };
    if get.get(&key("key")).is_some() {
        action = "resetpass".into();
    }
    if get.get(&key("checkemail")).is_some() {
        action = "checkemail".into();
    }
    const DEFAULT_ACTIONS: &[&str] = &[
        "confirm_admin_email",
        "postpass",
        "logout",
        "lostpassword",
        "retrievepassword",
        "resetpass",
        "rp",
        "register",
        "checkemail",
        "confirmaction",
        "login",
        "entered_recovery_mode",
    ];
    if !DEFAULT_ACTIONS.contains(&action.as_str()) {
        if ctx
            .hooks()
            .has(&format!("login_form_{action}"), None, None)
            .to_bool()
        {
            return unsupported("custom login_form_ actions");
        }
        action = "login".into();
    }
    if action == "entered_recovery_mode" {
        action = "login".into();
    }

    let charset = charset(ctx)?;
    let mut headers: Vec<(String, String)> = vec![
        ("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()),
        (
            "Cache-Control".into(),
            "no-cache, must-revalidate, max-age=0, no-store, private".into(),
        ),
        (
            "Content-Type".into(),
            format!("{}; charset={}", lossy(&html_type), lossy(&charset)),
        ),
    ];
    // TEST_COOKIE for COOKIEPATH and, when different, SITECOOKIEPATH.
    let scheme_len = |url: &[u8]| -> usize {
        if url.starts_with(b"https://") {
            8
        } else if url.starts_with(b"http://") {
            7
        } else {
            0
        }
    };
    let cookie_path = |url: Vec<u8>| -> Vec<u8> {
        let url = [url.as_slice(), b"/"].concat();
        let off = scheme_len(&url);
        let host_end = url[off..]
            .iter()
            .position(|b| *b == b'/')
            .map_or(url.len(), |p| p + off);
        url[host_end..].to_vec()
    };
    let home = option_bytes(ctx, "home")?;
    let siteurl = option_bytes(ctx, "siteurl")?;
    let secure_cookie = ctx.is_ssl() || siteurl.starts_with(b"https://");
    let cookie_path_home = cookie_path(home);
    let site_cookie_path = cookie_path(siteurl);
    for path in std::iter::once(&cookie_path_home)
        .chain((site_cookie_path != cookie_path_home).then_some(&site_cookie_path))
    {
        let secure_attr = if secure_cookie { "; Secure" } else { "" };
        headers.push((
            "Set-Cookie".into(),
            format!(
                "wordpress_test_cookie=WP%20Cookie%20check; path={}{secure_attr}; HttpOnly",
                lossy(path)
            ),
        ));
    }
    if wp_lang {
        headers.push((
            "Set-Cookie".into(),
            format!("wp_lang=en_US; path={}; HttpOnly", lossy(&cookie_path_home)),
        ));
    }
    do_action(ctx, "login_init", &[]);
    // login_init: send_frame_options_header, wp_admin_headers.
    headers.push(("X-Frame-Options".into(), "SAMEORIGIN".into()));
    headers.push((
        "Content-Security-Policy".into(),
        "frame-ancestors 'self';".into(),
    ));
    let policy = filter(
        ctx,
        "admin_referrer_policy",
        b"strict-origin-when-cross-origin",
        &[],
    )?;
    headers.push(("Referrer-Policy".into(), lossy(&policy)));
    do_action(ctx, &format!("login_form_{action}"), &[]);
    let interim_login = get.get(&key("interim-login")).is_some();
    let separator = filter(ctx, "login_link_separator", b" | ", &[])?;

    if action == "register" && !option(ctx, "users_can_register")?.to_bool() {
        let location = site_url(ctx, "wp-login.php?registration=disabled", None)?;
        return redirect(ctx, headers, location, 302).map(Some);
    }
    if action == "logout" {
        return logout(ctx, &get, headers).map(Some);
    }
    if action == "postpass" {
        return postpass(ctx, &raw_post, headers, &cookie_path_home, secure_cookie).map(Some);
    }
    let mut confirm_admin_redirect: Option<Vec<u8>> = None;
    if action == "confirm_admin_email" {
        let (user_id, token) = resolve_current_user(ctx)?;
        ctx.current_user = user_id;
        let admin = admin_url(ctx, "", "admin")?;
        let requested = match get.get(&key("redirect_to")) {
            Some(Value::String(v)) if !v.is_empty() && v != b"0" => v.clone(),
            _ => admin.clone(),
        };
        let target = crate::login_post::safe_redirect(ctx, &requested, &admin)?;
        if user_id == 0 {
            let login_base = wp_login_url(ctx)?;
            let location = add_query_arg(
                ctx,
                &[(
                    "redirect_to",
                    text(&wprs_formatting::query_arg::urlencode(&target)),
                )],
                &login_base,
            )?;
            return redirect(ctx, headers, location, 302).map(Some);
        }
        let can_manage =
            wprs_auth::capabilities::user_can(ctx, user_id as i64, b"manage_options", &[])
                .map_err(|e| e.to_string())?;
        if !can_manage {
            return redirect(ctx, headers, target, 302).map(Some);
        }
        if let Some(remind_param) = get.get(&key("remind_me_later")) {
            let valid = match remind_param {
                Value::String(n) => wprs_auth::cookie::wp_verify_nonce(
                    ctx,
                    n,
                    &s("remind_me_later"),
                    user_id,
                    &token,
                )
                .map_err(|e| e.to_string())?
                .is_some(),
                _ => false,
            };
            if !valid {
                let title = tr(ctx, "WordPress &rsaquo; Error")?;
                let msg = tr(ctx, "The link you followed has expired.")?;
                let body = format!("<div class=\"wp-die-message\">{msg}</div>");
                return die_page(ctx, title.as_bytes(), body.as_bytes(), 403, headers).map(Some);
            }
            let now = wprs_auth::cookie::AuthContext::now(ctx);
            let lifespan = now.saturating_add(3 * 86400);
            let _ = wprs_options::update(
                ctx,
                "admin_email_lifespan",
                Value::Int(lifespan),
                &Value::Null,
            );
            return redirect(ctx, headers, target, 302).map(Some);
        }
        if ctx.method == "POST" {
            let nonce_val = post
                .get(&key("_wpnonce"))
                .or_else(|| get.get(&key("_wpnonce")));
            let valid = match nonce_val {
                Some(Value::String(n)) => wprs_auth::cookie::wp_verify_nonce(
                    ctx,
                    n,
                    &s("confirm_admin_email"),
                    user_id,
                    &token,
                )
                .map_err(|e| e.to_string())?
                .is_some(),
                _ => false,
            };
            if !valid {
                let title = tr(ctx, "WordPress &rsaquo; Error")?;
                let msg = tr(ctx, "The link you followed has expired.")?;
                let body = format!("<div class=\"wp-die-message\">{msg}</div>");
                return die_page(ctx, title.as_bytes(), body.as_bytes(), 403, headers).map(Some);
            }
            let interval = apply_filters(
                ctx,
                "admin_email_check_interval",
                Value::Int(6 * 30 * 86400),
                &[],
            )
            .to_int()
            .max(86400);
            let now = wprs_auth::cookie::AuthContext::now(ctx);
            let lifespan = now.saturating_add(interval);
            let _ = wprs_options::update(
                ctx,
                "admin_email_lifespan",
                Value::Int(lifespan),
                &Value::Null,
            );
            return redirect(ctx, headers, target, 302).map(Some);
        }
        confirm_admin_redirect = Some(target);
    }

    let mut reset_state = None;
    if matches!(action.as_str(), "resetpass" | "rp") {
        match reset::prepare(ctx, &query_get, &post, &mut headers, secure_cookie)? {
            reset::Prepared::Respond(response) => return Ok(Some(response)),
            reset::Prepared::Page(state) => reset_state = Some(state),
        }
    }
    let mut failures = Vec::new();
    let mut interim_success = false;
    if ctx.method == "POST" && action == "login" {
        match crate::login_post::authenticate(ctx, &raw_post, &post, &get)? {
            crate::login_post::Outcome::Failure(errors) => failures = errors,
            crate::login_post::Outcome::CookieError {
                user,
                remember,
                errors,
            } => {
                crate::login_post::issue(ctx, &user, remember, &mut headers)?;
                failures = errors;
            }
            crate::login_post::Outcome::InterimSuccess { user, remember } => {
                crate::login_post::issue(ctx, &user, remember, &mut headers)?;
                interim_success = true;
            }
            crate::login_post::Outcome::Success {
                user,
                location,
                remember,
            } => {
                // Build all redirect headers before the first persistent write.
                let mut response = redirect(ctx, headers, location, 302)?;
                crate::login_post::issue(ctx, &user, remember, &mut response.headers)?;
                return Ok(Some(response));
            }
        }
    }
    let user_id = get.get(&key("user_id")).map_or(0, Value::to_int);
    let site = site_url(ctx, "", None)?;
    let version = {
        use wprs_feeds::FeedContext;
        ctx.version().to_string()
    };
    let zxcvbn_src = includes_url(ctx, "/js/zxcvbn.min.js")?;
    let ajax_url = admin_url(ctx, "admin-ajax.php", "relative")?;
    let reset_nonce = nonce(ctx, &format!("reset-password-for-{user_id}"))?;
    let mut scripts = wprs_scripts::defaults::scripts(&wprs_scripts::defaults::ScriptData {
        base_url: lossy(&site),
        version: version.clone(),
        zxcvbn_src: lossy(&zxcvbn_src),
        ajax_url: lossy(&ajax_url),
        user_id,
        reset_password_nonce: lossy(&reset_nonce),
        site_cookie_path: lossy(&site_cookie_path),
        current_user: ctx.current_user,
        time: wprs_auth::cookie::AuthContext::now(ctx),
        secure: false,
    })
    .map_err(|e| e.to_string())?;
    scripts.locale = wprs_feeds::i18n::site_locale(ctx).map_err(|e| e.to_string())?;
    scripts.languages_dir = {
        use wprs_feeds::FeedContext;
        ctx.languages_dir()
    };
    let is_rtl = wprs_feeds::i18n::is_rtl(ctx).map_err(|e| e.to_string())?;
    if is_rtl {
        scripts.replace_inline_script(
            "wp-i18n",
            "wp.i18n.setLocaleData( { 'text direction\\u0004ltr': [ 'rtl' ] } );",
            true,
        );
    }
    if scripts.locale != "en_US" {
        let tx = |ctx: &mut Ctx, s: &str, c: &str| -> Result<wprs_scripts::L10n> {
            Ok(wprs_scripts::L10n::Text(
                wprs_feeds::i18n::translate_context(ctx, s, c).map_err(|e| e.to_string())?,
            ))
        };
        let pws = vec![
            (
                "unknown".into(),
                tx(ctx, "Password strength unknown", "password strength")?,
            ),
            ("short".into(), tx(ctx, "Very weak", "password strength")?),
            ("bad".into(), tx(ctx, "Weak", "password strength")?),
            ("good".into(), tx(ctx, "Medium", "password strength")?),
            ("strong".into(), tx(ctx, "Strong", "password strength")?),
            ("mismatch".into(), tx(ctx, "Mismatch", "password mismatch")?),
        ];
        scripts
            .replace_localize("password-strength-meter", "pwsL10n", pws)
            .map_err(|e| e.to_string())?;
    }
    let styles = wprs_scripts::defaults::styles(&lossy(&site), &version, is_rtl);
    let mut page = Login {
        action: action.clone(),
        interim_login,
        interim_success,
        separator,
        get,
        query_get,
        scripts,
        styles,
        settings: None,
        out: Vec::new(),
        post: raw_post,
        failures,
        shake: false,
    };
    match action.as_str() {
        "confirm_admin_email" => {
            let target = confirm_admin_redirect.unwrap_or_default();
            page.confirm_admin_email_screen(ctx, &target)?;
        }
        "lostpassword" | "retrievepassword" => {
            let mut errors = WpError::default();
            if ctx.method == "POST" {
                // WPRS Security "generic login errors": an unknown account
                // gets the same redirect as a sent reset mail.
                let generic = ctx
                    .plugin_extensions
                    .security_policy
                    .as_ref()
                    .is_some_and(|p| p.generic_login_errors);
                let failed = page.retrieve_password(ctx)?.filter(|failed| {
                    !(generic
                        && failed.errors.iter().all(|(code, ..)| {
                            matches!(code.as_ref(), "invalid_email" | "invalidcombo")
                        }))
                });
                match failed {
                    Some(failed) => errors = failed,
                    None => {
                        // $_REQUEST['redirect_to']: POST wins over GET.
                        let requested =
                            [page.post.get(&key("redirect_to")), page.get("redirect_to")]
                                .into_iter()
                                .flatten()
                                .next()
                                .cloned();
                        let location = match requested {
                            Some(Value::String(v)) if !v.is_empty() && v != b"0" => v,
                            _ => b"wp-login.php?checkemail=confirm".to_vec(),
                        };
                        let admin = admin_url(ctx, "", "admin")?;
                        let location = crate::login_post::safe_redirect(ctx, &location, &admin)?;
                        return redirect(ctx, headers, location, 302).map(Some);
                    }
                }
            }
            page.lost_password(ctx, errors)?
        }
        "register" => {
            // is_string( $_POST[...] ), then wp_unslash().
            let field = |name: &str| match page.post.get(&key(name)) {
                Some(Value::String(v)) if ctx.method == "POST" => {
                    wprs_formatting::comment::stripslashes(v)
                }
                _ => Vec::new(),
            };
            let (user_login, user_email) = (field("user_login"), field("user_email"));
            let mut errors = WpError::default();
            if ctx.method == "POST" {
                match register::register_new_user(ctx, &user_login, &user_email)? {
                    register::Registered::Errors(failed) => errors = failed,
                    register::Registered::User(_) => {
                        let location = match page.post.get(&key("redirect_to")) {
                            Some(Value::String(v)) if !v.is_empty() && v != b"0" => v.clone(),
                            _ => b"wp-login.php?checkemail=registered".to_vec(),
                        };
                        let admin = admin_url(ctx, "", "admin")?;
                        let location = crate::login_post::safe_redirect(ctx, &location, &admin)?;
                        return redirect(ctx, headers, location, 302).map(Some);
                    }
                }
            }
            page.register(ctx, &user_login, &user_email, errors)?
        }
        "confirmaction" => {
            if let Some(response) = page.confirm_action(ctx, headers.clone())? {
                return Ok(Some(response));
            }
        }
        "checkemail" => page.check_email(ctx)?,
        "resetpass" | "rp" => page.reset_password(ctx, reset_state.take().ok_or("reset state")?)?,
        _ => page.login(ctx, &mut headers)?,
    }
    Ok(Some(Response {
        status: 200,
        headers,
        body: page.out,
    }))
}

/// wp_clear_auth_cookie for the default single-site cookie paths/names.
fn clear_auth_cookies(ctx: &mut Ctx, headers: &mut Vec<(String, String)>) -> Result<()> {
    do_action(ctx, "clear_auth_cookie", &[]);
    if !apply_filters(
        ctx,
        "send_auth_cookies",
        Value::Bool(true),
        &[Value::Int(0), Value::Int(0), Value::Int(0), s(""), s("")],
    )
    .to_bool()
    {
        return Ok(());
    }
    let home = option_bytes(ctx, "home")?;
    let site = option_bytes(ctx, "siteurl")?;
    let path = |url: &[u8]| -> Vec<u8> {
        let off = if url.starts_with(b"https://") {
            8
        } else if url.starts_with(b"http://") {
            7
        } else {
            0
        };
        let end = url[off..]
            .iter()
            .position(|b| *b == b'/')
            .map_or(url.len(), |i| i + off);
        let tail = &url[end..];
        if tail.ends_with(b"/") {
            tail.to_vec()
        } else {
            [tail, b"/"].concat()
        }
    };
    let (names, home_path, site_path, admin_path, plugins_path) = if ctx.is_multisite {
        let net_url = crate::admin::multisite_ops::network_site_url(ctx, "");
        let names = wprs_auth::cookie::CookieNames::new(net_url.trim_end_matches('/').as_bytes());
        let mut net_path = if ctx.network_path.starts_with('/') {
            ctx.network_path.clone()
        } else {
            format!("/{}", ctx.network_path)
        };
        if !net_path.ends_with('/') {
            net_path.push('/');
        }
        let sp = net_path.into_bytes();
        let site_url_path = path(&site);
        let admin_path = if !ctx.subdomain_install || site_url_path.as_slice() != b"/" {
            sp.clone()
        } else {
            [sp.as_slice(), b"wp-admin"].concat()
        };
        let plugins_path = [sp.as_slice(), b"wp-content/plugins"].concat();
        (names, sp.clone(), sp, admin_path, plugins_path)
    } else {
        let home_path = path(&home);
        let site_path = path(&site);
        let admin_path = [site_path.as_slice(), b"wp-admin"].concat();
        let plugins_path = [site_path.as_slice(), b"wp-content/plugins"].concat();
        let names = wprs_auth::cookie::CookieNames::new(&site);
        (names, home_path, site_path, admin_path, plugins_path)
    };
    let settings = format!("wp-settings-{}", ctx.current_user);
    let settings_time = format!("wp-settings-time-{}", ctx.current_user);
    let user = format!("wordpressuser_{}", names.hash);
    let pass = format!("wordpresspass_{}", names.hash);
    let postpass = format!("wp-postpass_{}", names.hash);
    let pairs = [
        (names.auth.as_str(), admin_path.as_slice()),
        (names.secure_auth.as_str(), admin_path.as_slice()),
        (names.auth.as_str(), plugins_path.as_slice()),
        (names.secure_auth.as_str(), plugins_path.as_slice()),
        (names.logged_in.as_str(), home_path.as_slice()),
        (names.logged_in.as_str(), site_path.as_slice()),
        (settings.as_str(), site_path.as_slice()),
        (settings_time.as_str(), site_path.as_slice()),
        (names.auth.as_str(), home_path.as_slice()),
        (names.auth.as_str(), site_path.as_slice()),
        (names.secure_auth.as_str(), home_path.as_slice()),
        (names.secure_auth.as_str(), site_path.as_slice()),
        (user.as_str(), home_path.as_slice()),
        (pass.as_str(), home_path.as_slice()),
        (user.as_str(), site_path.as_slice()),
        (pass.as_str(), site_path.as_slice()),
        (postpass.as_str(), home_path.as_slice()),
    ];
    let expires = std::time::SystemTime::now() - std::time::Duration::from_secs(31536000);
    let expires = httpdate::fmt_http_date(expires);
    for (name, path) in pairs {
        headers.push((
            "Set-Cookie".into(),
            format!(
                "{name}=%20; expires={expires}; Max-Age=0; path={}",
                lossy(path)
            ),
        ));
    }
    Ok(())
}

/// Resolves the logged-in user ID and session token from request cookies.
fn resolve_current_user(ctx: &mut Ctx) -> Result<(u64, Vec<u8>)> {
    let siteurl = option_bytes(ctx, "siteurl")?;
    let names = wprs_auth::cookie::CookieNames::new(&siteurl);
    let cookie = |ctx: &Ctx, name: &str| {
        ctx.cookies
            .iter()
            .find(|(n, _)| n == name.as_bytes())
            .map(|(_, v)| v.clone())
    };
    let is_https = ctx.is_ssl() || siteurl.starts_with(b"https://");
    let (auth_cookie, auth_scheme) = if is_https {
        if let Some(sec) = cookie(ctx, &names.secure_auth) {
            (Some(sec), "secure_auth")
        } else {
            (cookie(ctx, &names.auth), "auth")
        }
    } else {
        (cookie(ctx, &names.auth), "auth")
    };
    let logged_in = cookie(ctx, &names.logged_in);
    let (user_id, _) = wprs_auth::cookie::determine_current_user_grace_scheme(
        ctx,
        auth_cookie.as_deref(),
        auth_scheme,
        logged_in.as_deref(),
        false,
        false,
    )
    .map_err(|e| e.to_string())?;
    let token = if user_id == 0 {
        Vec::new()
    } else {
        wprs_auth::cookie::session_token(logged_in.as_deref())
    };
    Ok((user_id, token))
}

/// The 'postpass' action: hash `$_POST['post_password']`, set the
/// `wp-postpass_<COOKIEHASH>` cookie, and redirect back to `Referer` or home.
fn postpass(
    ctx: &mut Ctx,
    raw_post: &PhpArray,
    mut headers: Vec<(String, String)>,
    cookie_path_home: &[u8],
    secure_cookie: bool,
) -> Result<Response> {
    let key = Key::from_bytes(b"post_password".to_vec());
    let referer = ctx.http_referer.clone();
    if ctx.method == "POST"
        && let Some(Value::String(pw)) = raw_post.get(&key)
    {
        let hash = wprs_auth::pluggable::hash_password(pw).map_err(|e| e.to_string())?;
        let now = wprs_auth::cookie::AuthContext::now(ctx);
        let expire = apply_filters(
            ctx,
            "post_password_expires",
            Value::Int(now + 10 * 86400),
            &[],
        )
        .to_int();
        let siteurl = option_bytes(ctx, "siteurl")?;
        let names = wprs_auth::cookie::CookieNames::new(&siteurl);
        let cookie_name = format!("wp-postpass_{}", names.hash);
        let encoded = wprs_scripts::rawurlencode(&lossy(&hash));
        let cookie_secure = secure_cookie
            || referer
                .as_deref()
                .is_some_and(|r| r.starts_with(b"https://"));
        let mut cookie = format!("{cookie_name}={encoded}");
        if expire > 0 {
            let max_age = (expire - now).max(0);
            let date = httpdate::fmt_http_date(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(expire as u64),
            );
            cookie.push_str(&format!("; expires={date}; Max-Age={max_age}"));
        }
        let secure_attr = if cookie_secure { "; Secure" } else { "" };
        cookie.push_str(&format!(
            "; path={}{secure_attr}; HttpOnly",
            lossy(cookie_path_home)
        ));
        headers.push(("Set-Cookie".into(), cookie));
    }
    let home = home_url(ctx, "/")?;
    let target = match referer {
        Some(ref r) if !r.is_empty() => crate::login_post::safe_redirect(ctx, r, &home)?,
        _ => home,
    };
    redirect(ctx, headers, target, 302)
}

/// wp_logout() and the logout redirect for a verified log-out nonce.
fn wp_logout(
    ctx: &mut Ctx,
    get: &PhpArray,
    mut headers: Vec<(String, String)>,
    user_id: u64,
    token: &[u8],
) -> Result<Response> {
    // get_user_locale( $user ): the user's locale meta, else en_US.
    let user_locale = if user_id != 0 {
        use wprs_query::QueryContext;
        let prefix = ctx.table_prefix();
        let rows = ctx
            .query_rows(&format!(
                "SELECT meta_value FROM {prefix}usermeta WHERE user_id = {user_id} AND meta_key = 'locale' ORDER BY umeta_id LIMIT 1"
            ))
            .map_err(|e| e.to_string())?;
        rows.first()
            .and_then(|row| row.first())
            .and_then(|(_, v)| v.as_deref())
            .map(sanitize_locale)
            .unwrap_or_else(|| String::from("en_US"))
    } else {
        String::from("en_US")
    };
    // wp_destroy_current_session().
    if !token.is_empty() && token != b"0" {
        wprs_auth::sessions::destroy(ctx, user_id, token).map_err(|e| e.to_string())?;
    }
    clear_auth_cookies(ctx, &mut headers)?;
    ctx.current_user = 0;
    do_action(ctx, "wp_logout", &[Value::Int(user_id as i64)]);
    let key = |name: &str| Key::from_bytes(name.as_bytes().to_vec());
    let login = wp_login_url(ctx)?;
    let default_redirect = add_query_arg(
        ctx,
        &[("loggedout", s("true")), ("wp_lang", s(&user_locale))],
        &login,
    )?;
    let requested = match get.get(&key("redirect_to")) {
        Some(Value::String(r)) if !r.is_empty() && r != b"0" => r.clone(),
        _ => default_redirect.clone(),
    };
    let redirect_to = crate::login_post::safe_redirect(ctx, &requested, &default_redirect)?;
    redirect(ctx, headers, redirect_to, 302)
}

/// wp_redirect( $location, $status ).
pub fn redirect(
    ctx: &mut Ctx,
    mut headers: Vec<(String, String)>,
    location: Vec<u8>,
    status: i64,
) -> Result<Response> {
    let filtered = filter(ctx, "wp_redirect", &location, &[Value::Int(status)])?;
    let status = apply_filters(
        ctx,
        "wp_redirect_status",
        Value::Int(status),
        &[text(&filtered)],
    )
    .to_int();
    let status = if (300..400).contains(&status) {
        status
    } else {
        302
    };
    let filtered = sanitize_redirect(&filtered);
    let filtered = if filtered.is_empty() {
        home_url(ctx, "/")?
    } else {
        filtered
    };
    let by = apply_filters(
        ctx,
        "x_redirect_by",
        s("WPRS"),
        &[Value::Int(status), text(&filtered)],
    );
    if let Value::String(by) = by {
        headers.push(("X-Redirect-By".into(), lossy(&by)));
    }
    headers.push(("Location".into(), lossy(&filtered)));
    Ok(Response {
        status: status as u16,
        headers,
        body: Vec::new(),
    })
}

/// The 'logout' action: check_admin_referer( 'log-out' ) fails without a
/// valid nonce, so wp_nonce_ays() renders the confirmation through wp_die().
fn logout(ctx: &mut Ctx, get: &PhpArray, headers: Vec<(String, String)>) -> Result<Response> {
    let key = |name: &str| Key::from_bytes(name.as_bytes().to_vec());
    let (user_id, token) = resolve_current_user(ctx)?;
    ctx.current_user = user_id;
    let result = match get.get(&key("_wpnonce")) {
        Some(Value::String(n)) => {
            wprs_auth::cookie::wp_verify_nonce(ctx, n, &s("log-out"), user_id, &token)
                .map_err(|e| e.to_string())?
        }
        _ => None,
    };
    do_action(
        ctx,
        "check_admin_referer",
        &[s("log-out"), result.map_or(Value::Bool(false), Value::Int)],
    );
    if result.is_some() {
        return wp_logout(ctx, get, headers, user_id, &token);
    }
    let redirect_to = match get.get(&key("redirect_to")) {
        Some(Value::String(r)) => r.clone(),
        _ => Vec::new(),
    };
    let name = option_bytes(ctx, "blogname")?;
    let name_str = lossy(&name);
    let title = tr(ctx, "You are attempting to log out of %s")?
        .replacen("%s", &name_str, 1)
        .into_bytes();
    let logout_url = wp_logout_url(ctx, &redirect_to)?;
    let logout_str = lossy(&logout_url);
    let ask = tr(ctx, "Do you really want to <a href=\"%s\">log out</a>?")?.replacen(
        "%s",
        &logout_str,
        1,
    );
    let message = [title.as_slice(), b"</p><p>", ask.as_bytes()].concat();
    let body = [
        b"<div class=\"wp-die-message\">".as_slice(),
        &message,
        b"</div>",
    ]
    .concat();
    die_page(ctx, &title, &body, 403, headers)
}

/// _default_wp_die_handler( $message, $title, array( 'response' => $status ) )
/// outside the admin: `$body` is the processed message (wrapped in its
/// wp-die-message div, with any links already appended).
pub(crate) fn die_page(
    ctx: &mut Ctx,
    title: &[u8],
    body: &[u8],
    status: i64,
    mut headers: Vec<(String, String)>,
) -> Result<Response> {
    headers.retain(|(name, _)| {
        !name.eq_ignore_ascii_case("Content-Type")
            && !name.eq_ignore_ascii_case("Expires")
            && !name.eq_ignore_ascii_case("Cache-Control")
    });
    headers.push(("Content-Type".into(), "text/html; charset=UTF-8".into()));
    headers.push(("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()));
    headers.push((
        "Cache-Control".into(),
        "no-cache, must-revalidate, max-age=0, no-store, private".into(),
    ));
    let mut page = Login {
        action: "logout".into(),
        interim_login: false,
        interim_success: false,
        // The log-out confirmation has no nav links.
        separator: Vec::new(),
        get: PhpArray::new(),
        query_get: PhpArray::new(),
        scripts: Dependencies::new(wprs_scripts::Kind::Scripts, "", "", &[]),
        styles: Dependencies::new(wprs_scripts::Kind::Styles, "", "", &[]),
        settings: None,
        out: Vec::new(),
        post: PhpArray::new(),
        failures: Vec::new(),
        shake: false,
    };
    page.w("<!DOCTYPE html>\n<html lang=\"en-US\">\n<head>\n\t<meta http-equiv=\"Content-Type\" content=\"text/html; charset=UTF-8\" />\n\t<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n\t\t");
    page.robots(ctx, "no_robots")?;
    page.w("\t<title>");
    page.wb(title);
    page.w("</title>\n");
    page.w(include_str!("../../wp_die_style.html"));
    page.w("</head>\n<body id=\"error-page\">\n\t");
    page.wb(body);
    page.w("</body>\n</html>\n\t");
    Ok(Response {
        status: u16::try_from(status).map_err(|_| "wp_die status outside range".to_string())?,
        headers,
        body: page.out,
    })
}
