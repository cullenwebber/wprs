//! WP_REST_URL_Details_Controller (`/wp-block-editor/v1/url-details`) and
//! http.php::wp_http_validate_url.
//!
//! wprs has no outbound HTTP client yet. With WP_HTTP_BLOCK_EXTERNAL (as the
//! harness configures both sides), WP_Http::block_request() refuses every
//! request except to the site itself, so the controller answers
//! `no_response`; any request that would leave the process (a site-host
//! fetch, or with external HTTP allowed) is refused as not implemented, as
//! is a cached remote document (its metadata parsing is not ported).
use crate::{
    Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc, list,
    require_unhooked, text, unsupported,
};
use wprs_php::{Key, PhpArray, Value};

pub(crate) const ROUTE: &str = "/wp-block-editor/v1/url-details";

fn component(url: &[u8], part: i64) -> Option<Value> {
    match wprs_formatting::url_parse::wp_parse_url(url, part) {
        Value::Null | Value::Bool(false) => None,
        value => Some(value),
    }
}

fn bytes(value: &Option<Value>) -> Option<Vec<u8>> {
    match value {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

/// Resolve ALL IPv4 and IPv6 addresses for `host`.
fn resolve_all_ips(host: &str) -> Option<Vec<std::net::IpAddr>> {
    use std::net::ToSocketAddrs;
    let addrs: Vec<std::net::IpAddr> = (host, 80).to_socket_addrs().ok()?.map(|a| a.ip()).collect();
    (!addrs.is_empty()).then_some(addrs)
}

fn is_unsafe_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => local_ip(&v4.to_string()),
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return local_ip(&mapped.to_string());
            }
            let segs = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xfe00) == 0xfc00 // fc00::/7 ULA
                || (segs[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
                || (segs[0] & 0xffc0) == 0xfec0 // fec0::/10 deprecated site-local
                || (segs[0] == 0x0064 && segs[1] == 0xff9b) // 64:ff9b::/96 NAT64
                || (segs[0] == 0x2001 && segs[1] == 0x0db8) // documentation
        }
    }
}

/// The private, reserved and special-purpose IPv4 ranges
/// wp_http_validate_url() rejects unless http_request_host_is_external says
/// otherwise.
fn local_ip(ip: &str) -> bool {
    let parts: Vec<i64> = ip
        .split('.')
        .map(|p| p.parse::<i64>().unwrap_or(0))
        .collect();
    let p = |i: usize| parts.get(i).copied().unwrap_or(0);
    p(0) == 127
        || p(0) == 10
        || p(0) == 0
        || (p(0) == 172 && (16..=31).contains(&p(1)))
        || (p(0) == 192 && p(1) == 168)
        || (p(0) == 192 && p(1) == 0 && p(2) == 0)
        || (p(0) == 192 && p(1) == 0 && p(2) == 2)
        || (p(0) == 192 && p(1) == 88 && p(2) == 99)
        || (p(0) == 198 && p(1) == 51 && p(2) == 100)
        || (p(0) == 203 && p(1) == 0 && p(2) == 113)
        || (p(0) == 169 && p(1) == 254)
        || (p(0) == 100 && (64..=127).contains(&p(1)))
        || (p(0) == 198 && (18..=19).contains(&p(1)))
        || (224..=239).contains(&p(0))
        || p(0) >= 240
}

fn dotted_quad(host: &str) -> bool {
    let octet = |s: &str| {
        !s.is_empty()
            && s.bytes().all(|b| b.is_ascii_digit())
            && (s.len() == 1 || !s.starts_with('0'))
            && s.parse::<u32>().is_ok_and(|n| n <= 255)
    };
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| octet(p))
}

/// http.php::wp_http_validate_url: the URL when it is a safe http(s) URL.
pub(crate) fn wp_http_validate_url<C: RestContext>(
    ctx: &mut C,
    url: &Value,
) -> Result<Option<Vec<u8>>, RestError> {
    let Value::String(url) = url else {
        return Ok(None);
    };
    if url.is_empty() || Value::String(url.clone()).numeric_value().is_some() {
        return Ok(None);
    }
    for hook in ["http_request_host_is_external", "http_allowed_safe_ports"] {
        require_unhooked(ctx, hook)?;
    }
    let mut allowed = PhpArray::new();
    allowed.insert(Key::Int(0), text(b"http"));
    allowed.insert(Key::Int(1), text(b"https"));
    let cleaned = wprs_formatting::protocols::bad_protocol(url, &allowed)
        .map_err(|e| RestError::Unsupported(e.0.to_string()))?;
    if cleaned.is_empty() || !cleaned.eq_ignore_ascii_case(url) {
        return Ok(None);
    }
    // PHP_URL_HOST 1, PHP_URL_PORT 2, PHP_URL_USER 3, PHP_URL_PASS 4.
    if matches!(
        wprs_formatting::url_parse::wp_parse_url(&cleaned, -1),
        Value::Bool(false)
    ) {
        return Ok(None);
    }
    let Some(host) = bytes(&component(&cleaned, 1)).filter(|h| !h.is_empty() && h != b"0") else {
        return Ok(None);
    };
    if component(&cleaned, 3).is_some() || component(&cleaned, 4).is_some() {
        return Ok(None);
    }
    if host.iter().any(|b| b":#?[]".contains(b)) {
        return Ok(None);
    }
    let home = match wprs_options::get(ctx, "home", None)? {
        Value::String(home) => home,
        _ => Vec::new(),
    };
    let home_host = bytes(&component(&home, 1));
    let same_host = home_host
        .as_ref()
        .is_some_and(|h| h.eq_ignore_ascii_case(&host));
    let host = String::from_utf8_lossy(&host).trim_matches('.').to_string();
    if !same_host {
        if dotted_quad(&host) {
            if local_ip(&host) {
                return Ok(None);
            }
        } else if let Ok(ip) = host.parse::<std::net::IpAddr>() {
            if is_unsafe_ip(ip) {
                return Ok(None);
            }
        } else {
            let Some(ips) = resolve_all_ips(&host) else {
                return Ok(None);
            };
            if ips.into_iter().any(is_unsafe_ip) {
                return Ok(None);
            }
        }
    }
    let Some(port) = component(&cleaned, 2)
        .map(|p| p.to_int())
        .filter(|p| *p != 0)
    else {
        return Ok(Some(cleaned));
    };
    if [80, 443, 8080].contains(&port) {
        return Ok(Some(cleaned));
    }
    if same_host && component(&home, 2).is_some_and(|p| p.to_int() == port) {
        return Ok(Some(cleaned));
    }
    Ok(None)
}

/// WP_Http::block_request with WP_HTTP_BLOCK_EXTERNAL defined (and no
/// WP_ACCESSIBLE_HOSTS): every host but localhost and the site's own.
pub(crate) fn block_request<C: RestContext>(ctx: &mut C, url: &[u8]) -> Result<bool, RestError> {
    if wprs_formatting::url_parse::wp_parse_url(url, -1) == Value::Bool(false) {
        return Ok(true);
    }
    let host = bytes(&component(url, 1)).unwrap_or_default();
    let siteurl = match wprs_options::get(ctx, "siteurl", None)? {
        Value::String(url) => url,
        _ => Vec::new(),
    };
    if host == b"localhost" || bytes(&component(&siteurl, 1)).is_some_and(|h| h == host) {
        require_unhooked(ctx, "block_local_requests")?;
        return Ok(false);
    }
    Ok(true)
}

fn error(code: &'static str, message: &'static str, status: u16) -> Outcome {
    Ok(Err(RestErrorResponse {
        code,
        message,
        status,
    }))
}

/// The has_valid_params part of the route: `url` is required and must pass
/// wp_http_validate_url (its validate_callback). Some(response) on failure.
pub(crate) fn validate_params<C: RestContext>(
    ctx: &mut C,
    get: &PhpArray,
) -> Result<Option<RestResponse>, RestError> {
    let response = |code: &str, message: &str, data: Value| {
        let mut response = RestResponse::new(assoc(vec![
            ("code", text(code.as_bytes())),
            ("message", text(message.as_bytes())),
            ("data", data),
        ]));
        response.status = 400;
        response
    };
    let Some(url) = get.get(&Key::from_bytes(b"url".to_vec())) else {
        return Ok(Some(response(
            "rest_missing_callback_param",
            "Missing parameter(s): url",
            assoc(vec![
                ("status", Value::Int(400)),
                ("params", list(vec![text(b"url")])),
            ]),
        )));
    };
    if wp_http_validate_url(ctx, url)?.is_none() {
        return Ok(Some(response(
            "rest_invalid_param",
            "Invalid parameter(s): url",
            assoc(vec![
                ("status", Value::Int(400)),
                ("params", assoc(vec![("url", text(b"Invalid parameter."))])),
                ("details", Value::Array(PhpArray::new())),
            ]),
        )));
    }
    Ok(None)
}

/// permissions_check: edit_posts, or any show_in_rest post type's
/// edit_posts capability (edit_pages, edit_theme_options for the core ones).
pub(crate) fn permission<C: RestContext>(
    ctx: &mut C,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    for cap in [
        b"edit_posts".as_slice(),
        b"edit_pages",
        b"edit_theme_options",
    ] {
        if crate::can(ctx, cap, &[])? {
            return Ok(Ok(()));
        }
    }
    Ok(Err(RestErrorResponse {
        code: "rest_cannot_view_url_details",
        message: "Sorry, you are not allowed to process remote URLs.",
        status: crate::auth_required_code(ctx),
    }))
}

/// parse_url_details.
pub(crate) fn parse_url_details<C: RestContext>(ctx: &mut C, get: &PhpArray) -> Outcome {
    for hook in [
        "rest_url_details_http_request_args",
        "rest_url_details_cache_expiration",
        "rest_prepare_url_details",
        "pre_http_request",
        "http_request_args",
    ] {
        require_unhooked(ctx, hook)?;
    }
    // sanitize_url( $request['url'] ), then untrailingslashit().
    let raw = match get.get(&Key::from_bytes(b"url".to_vec())) {
        Some(Value::String(url)) => url.clone(),
        _ => return unsupported("non-string url-details URLs"),
    };
    let mut url = match wprs_formatting::url::esc_url_raw(ctx, Value::String(raw), Value::Null)
        .map_err(|e| RestError::Unsupported(e.0.to_string()))?
    {
        Value::String(url) => url,
        _ => Vec::new(),
    };
    while matches!(url.last(), Some(b'/' | b'\\')) {
        url.pop();
    }
    if url.is_empty() || url == b"0" {
        return error("rest_invalid_url", "Invalid URL", 404);
    }
    let key = format!(
        "g_url_details_response_{}",
        wprs_php::functions::md5_hex(&url)
    );
    let cached = wprs_options::site_transients::get(ctx, &key)?;
    let remote_body = match cached {
        Value::String(s) if !s.is_empty() => s,
        _ => {
            let url_str = String::from_utf8_lossy(&url).into_owned();
            // wp_safe_remote_get(): reject_unsafe_urls, then block_request().
            let wp_ver = ctx.wp_version().to_string();
            let home_url = wprs_http_client::HttpContext::home_url(ctx);
            let ua = format!("WP-URLDetails/{wp_ver} (+{home_url})");
            let args = wprs_http_client::RequestArgs {
                limit_response_size: Some(150 * 1024),
                user_agent: Some(ua),
                reject_unsafe_urls: Some(true),
                ..Default::default()
            };
            let Ok(resp) = wprs_http_client::wp_safe_remote_get(ctx, &url_str, args) else {
                return error(
                    "no_response",
                    "URL not found. Response returned a non-200 status code for this URL.",
                    404,
                );
            };
            if wprs_http_client::wp_remote_retrieve_response_code(&resp) != 200 {
                return error(
                    "no_response",
                    "URL not found. Response returned a non-200 status code for this URL.",
                    404,
                );
            }
            let body = wprs_http_client::wp_remote_retrieve_body(&resp).to_vec();
            if body.is_empty() {
                return error(
                    "no_content",
                    "Unable to retrieve body from response at this URL.",
                    404,
                );
            }
            wprs_options::site_transients::set(
                ctx,
                &key,
                Value::String(body.clone()),
                &Value::Int(3600),
            )?;
            body
        }
    };

    let url_str = String::from_utf8_lossy(&url).into_owned();
    let html_str = String::from_utf8_lossy(&remote_body);
    let head = extract_document_head(&html_str);
    let title = extract_title(head);
    let icon = extract_icon(head, &url_str);
    let metas = extract_meta_elements(head);
    let description = extract_meta_content(&metas, "name", &["description", "og:description"]);
    let image = extract_image(&metas, &url_str);

    Ok(Ok(RestResponse::new(crate::assoc(vec![
        ("title", Value::String(title.into_bytes())),
        ("icon", Value::String(icon.into_bytes())),
        ("description", Value::String(description.into_bytes())),
        ("image", Value::String(image.into_bytes())),
    ]))))
}

fn extract_document_head(html: &str) -> &str {
    let Some(start) = html.find("<head") else {
        return html;
    };
    if let Some(end) = html[start..].find("</head>") {
        return &html[start..start + end + "</head>".len()];
    }
    if let Some(end) = html[start..].find("<body") {
        return &html[start..start + end];
    }
    html
}

fn prepare_metadata(raw: &str) -> String {
    let decoded = wprs_formatting::html401::html_entity_decode_compat(raw.trim().as_bytes());
    let decoded_str = String::from_utf8_lossy(&decoded);
    // wp_strip_all_tags equivalent: strip <script>/<style> blocks and HTML tags.
    let mut out = String::with_capacity(decoded_str.len());
    let mut in_tag = false;
    for ch in decoded_str.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

fn extract_title(head: &str) -> String {
    if let Ok(Some(groups)) =
        wprs_php::pcre::preg_match(b"#<title[^>]*>(.*?)<\\s*/\\s*title>#is", head.as_bytes())
        && let Some((a, b)) = groups.get(1).copied().flatten()
    {
        return prepare_metadata(&head[a..b]);
    }
    String::new()
}

fn root_url_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    let port = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
    Some(format!("{}://{}{}/", parsed.scheme(), host, port))
}

fn extract_icon(head: &str, url: &str) -> String {
    let Ok(Some(groups)) = wprs_php::pcre::preg_match(
        b"#<link\\s[^>]*rel=(?:[\"']??)\\s*(?:icon|shortcut icon|icon shortcut)\\s*(?:[\"']??)[^>]*\\/?>#isU",
        head.as_bytes(),
    ) else {
        return String::new();
    };
    let Some((a, b)) = groups.first().copied().flatten() else {
        return String::new();
    };
    let elem = head[a..b].trim();
    let Ok(Some(href_groups)) =
        wprs_php::pcre::preg_match(b"#href=([\"']??)([^\" >]*?)\\1[^>]*#isU", elem.as_bytes())
    else {
        return String::new();
    };
    let Some((ha, hb)) = href_groups.get(2).copied().flatten() else {
        return String::new();
    };
    let icon = elem[ha..hb].trim();
    if icon.is_empty() {
        return String::new();
    }
    if icon.starts_with("data:") {
        return icon.to_string();
    }
    if let Some(root) = root_url_of(url) {
        return wprs_http_client::make_absolute_url(icon, &root);
    }
    icon.to_string()
}

fn extract_meta_elements(head: &str) -> Vec<(String, String)> {
    let pattern = b"#<meta\\s[^>]*content=([\"']??)(.*)\\1[^>]*\\/?>#isU";
    let Ok(matches) = wprs_php::pcre::preg_match_all(pattern, head.as_bytes()) else {
        return Vec::new();
    };
    matches
        .into_iter()
        .filter_map(|groups| {
            let (ea, eb) = groups.first().copied().flatten()?;
            let (ca, cb) = groups.get(2).copied().flatten()?;
            Some((head[ea..eb].to_string(), head[ca..cb].trim().to_string()))
        })
        .collect()
}

fn extract_meta_content(metas: &[(String, String)], attr: &str, values: &[&str]) -> String {
    let alt = values.join("|");
    let pattern = format!("#{attr}=([\"']??)\\s*(?:{alt})\\s*\\1#isU");
    for (elem, content) in metas {
        if let Ok(Some(_)) = wprs_php::pcre::preg_match(pattern.as_bytes(), elem.as_bytes()) {
            return prepare_metadata(content);
        }
    }
    String::new()
}

fn extract_image(metas: &[(String, String)], url: &str) -> String {
    let image = extract_meta_content(metas, "property", &["og:image", "og:image:url"]);
    if image.is_empty() {
        return String::new();
    }
    if let Some(root) = root_url_of(url) {
        return wprs_http_client::make_absolute_url(&image, &root);
    }
    image
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{Handler, READABLE};
    vec![Handler::new(ROUTE, READABLE, |ctx, c| {
        parse_url_details(ctx, c.args)
    })]
}

/// The argument check of each endpoint.
pub(crate) fn validators<C: RestContext>() -> Vec<crate::handlers::Validator<C>> {
    use crate::handlers::{READABLE, Validator};
    vec![Validator::new(ROUTE, READABLE, |ctx, v| {
        validate_params(ctx, v.args)
    })]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{Permission, READABLE};
    vec![Permission::new(ROUTE, READABLE, |ctx, _| permission(ctx))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_url_details_html_extraction() {
        let html = r#"<!doctype html>
<html>
<head>
  <title>Hello &amp; <b>World</b></title>
  <link rel="shortcut icon" href="/favicon.ico">
  <meta name="description" content="A &quot;test&quot; description">
  <meta property="og:image" content="/images/og.png">
</head>
<body>body</body>
</html>"#;
        let url = "https://example.com/posts/hello";
        let head = extract_document_head(html);
        assert_eq!(extract_title(head), "Hello & World");
        assert_eq!(extract_icon(head, url), "https://example.com/favicon.ico");
        let metas = extract_meta_elements(head);
        assert_eq!(
            extract_meta_content(&metas, "name", &["description", "og:description"]),
            "A \"test\" description"
        );
        assert_eq!(
            extract_image(&metas, url),
            "https://example.com/images/og.png"
        );
    }
}
