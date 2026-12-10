//! URL validation, SSRF IP filtering, wordpress.org host blocking, and URL resolution.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};

use wprs_formatting::protocols::bad_protocol;
use wprs_formatting::url_parse::wp_parse_url;
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};

use crate::HttpContext;

/// Hosts operated for WordPress.org that wprs must never contact (SPEC §6.21).
pub fn is_blocked_wordpress_org_host(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    lower == "wordpress.org"
        || lower.ends_with(".wordpress.org")
        || lower == "w.org"
        || lower.ends_with(".w.org")
}

/// Check if an IPv4 address is in a special-purpose / non-external range,
/// matching `wp_http_validate_url` in `wp-includes/http.php`.
pub fn is_restricted_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _d] = ip.octets();
    a == 127
        || a == 10
        || a == 0
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2)
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || (a == 169 && b == 254)
        || (a == 100 && (64..=127).contains(&b))
        || (a == 198 && (18..=19).contains(&b))
        || (224..=239).contains(&a)
        || a >= 240
}

fn ipv4_from_u16s(hi: u16, lo: u16) -> Ipv4Addr {
    Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8)
}

/// Check if an IPv6 address is non-external / special-purpose, including
/// IPv4-embedded and tunneling transition ranges that could bypass SSRF checks.
pub fn is_restricted_ipv6(ip: Ipv6Addr) -> bool {
    let segs = ip.segments();

    // IPv4-mapped ::ffff:0:0/96
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_restricted_ipv4(v4);
    }

    // IPv4-translated ::ffff:0:0:0/96 (RFC 2765)
    if segs[0..6] == [0, 0, 0, 0, 0xffff, 0] {
        return is_restricted_ipv4(ipv4_from_u16s(segs[6], segs[7]));
    }

    // Unspecified ::, loopback ::1, and deprecated IPv4-compatible ::/96
    if segs[0..6] == [0, 0, 0, 0, 0, 0] {
        return true;
    }

    // NAT64 well-known prefix 64:ff9b::/96 (RFC 6052)
    if segs[0..6] == [0x0064, 0xff9b, 0, 0, 0, 0] {
        return is_restricted_ipv4(ipv4_from_u16s(segs[6], segs[7]));
    }

    // NAT64 local-use prefix 64:ff9b:1::/48 (RFC 8215)
    if segs[0..3] == [0x0064, 0xff9b, 0x0001] {
        return true;
    }

    // 6to4 2002::/16 (RFC 3056) — embedded IPv4 in bits 16..48
    if segs[0] == 0x2002 {
        return is_restricted_ipv4(ipv4_from_u16s(segs[1], segs[2]));
    }

    // Teredo 2001::/32 (RFC 4380)
    if segs[0] == 0x2001 && segs[1] == 0x0000 {
        return true;
    }

    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (segs[0] & 0xfe00) == 0xfc00 // fc00::/7 ULA
        || (segs[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        || (segs[0] & 0xffc0) == 0xfec0 // fec0::/10 deprecated site-local
        || (segs[0] == 0x2001 && segs[1] == 0x0db8) // 2001:db8::/32 documentation
        || segs[0..4] == [0x0100, 0, 0, 0] // 100::/64 discard-only
        || segs[0..3] == [0x2001, 0x0002, 0] // 2001:2::/48 benchmarking
}

/// Check if an `IpAddr` is restricted (non-external).
pub fn is_restricted_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_restricted_ipv4(v4),
        IpAddr::V6(v6) => is_restricted_ipv6(v6),
    }
}

/// Determine whether `maybe_ip` looks like an IPv4 (`Some(4)`) or IPv6 (`Some(6)`) address,
/// matching `WP_Http::is_ip_address`.
pub fn is_ip_address(maybe_ip: &str) -> Option<u8> {
    let trimmed = maybe_ip.trim_matches(|c| c == ' ' || c == '[' || c == ']');
    if maybe_ip.parse::<Ipv4Addr>().is_ok() {
        return Some(4);
    }
    if maybe_ip.contains(':') && trimmed.parse::<Ipv6Addr>().is_ok() {
        return Some(6);
    }
    None
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ParsedUrlParts {
    pub scheme: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub pass: Option<String>,
    pub path: Option<String>,
    pub query: Option<String>,
    pub fragment: Option<String>,
}

pub(crate) fn parse_url_parts(raw: &str) -> Option<ParsedUrlParts> {
    let val = wp_parse_url(raw.as_bytes(), -1);
    let Value::Array(entries) = val else {
        return None;
    };
    let mut parts = ParsedUrlParts::default();
    for (k, v) in entries.iter() {
        let Key::String(key_bytes) = k else {
            continue;
        };
        match (key_bytes.as_slice(), v) {
            (b"scheme", Value::String(s)) => {
                parts.scheme = Some(String::from_utf8_lossy(s).into_owned());
            }
            (b"host", Value::String(s)) => {
                parts.host = Some(String::from_utf8_lossy(s).into_owned());
            }
            (b"port", Value::Int(p)) if (0..=65535).contains(p) => {
                parts.port = Some(*p as u16);
            }
            (b"user", Value::String(s)) => {
                parts.user = Some(String::from_utf8_lossy(s).into_owned());
            }
            (b"pass", Value::String(s)) => {
                parts.pass = Some(String::from_utf8_lossy(s).into_owned());
            }
            (b"path", Value::String(s)) => {
                parts.path = Some(String::from_utf8_lossy(s).into_owned());
            }
            (b"query", Value::String(s)) => {
                parts.query = Some(String::from_utf8_lossy(s).into_owned());
            }
            (b"fragment", Value::String(s)) => {
                parts.fragment = Some(String::from_utf8_lossy(s).into_owned());
            }
            _ => {}
        }
    }
    Some(parts)
}

pub(crate) fn allowed_protocols_array(schemes: &[&[u8]]) -> PhpArray {
    let mut arr = PhpArray::new();
    for (i, s) in schemes.iter().enumerate() {
        arr.insert(Key::Int(i as i64), Value::String(s.to_vec()));
    }
    arr
}

/// Validate a URL as safe for use in the HTTP API (`wp_http_validate_url`),
/// returning `Some(url)` if safe or `None` if unsafe.
pub fn wp_http_validate_url<C: HttpContext>(ctx: &mut C, url: &str) -> Option<String> {
    if url.is_empty() || url.trim().parse::<f64>().is_ok() {
        return None;
    }

    let original_url = url;
    let allowed_schemes = allowed_protocols_array(&[b"http", b"https"]);
    let cleaned_bytes = bad_protocol(url.as_bytes(), &allowed_schemes).ok()?;
    let cleaned = String::from_utf8_lossy(&cleaned_bytes).into_owned();
    if cleaned.is_empty() || !cleaned.eq_ignore_ascii_case(original_url) {
        return None;
    }

    let parsed_url = parse_url_parts(&cleaned)?;
    let raw_host = parsed_url.host.as_deref()?;
    if raw_host.is_empty() {
        return None;
    }

    if parsed_url.user.is_some() || parsed_url.pass.is_some() {
        return None;
    }

    if raw_host.contains([':', '#', '?', '[', ']']) && is_ip_address(raw_host) != Some(6) {
        return None;
    }

    if is_blocked_wordpress_org_host(raw_host) {
        return None;
    }

    let home = ctx.home_url();
    let parsed_home = parse_url_parts(&home);
    let same_host = parsed_home
        .as_ref()
        .and_then(|h| h.host.as_deref())
        .is_some_and(|h| h.eq_ignore_ascii_case(raw_host));

    let host = raw_host.trim_matches('.');

    if !same_host {
        let resolved_ips: Vec<IpAddr> = if let Ok(v4) = host.parse::<Ipv4Addr>() {
            vec![IpAddr::V4(v4)]
        } else if let Ok(v6) = host.trim_matches(['[', ']']).parse::<Ipv6Addr>() {
            vec![IpAddr::V6(v6)]
        } else {
            let port = parsed_url.port.unwrap_or(80);
            let Ok(addrs) = (host, port).to_socket_addrs() else {
                return None;
            };
            let ips: Vec<IpAddr> = addrs.map(|a| a.ip()).collect();
            if ips.is_empty() {
                return None;
            }
            ips
        };

        let any_restricted = resolved_ips.into_iter().any(is_restricted_ip);
        if any_restricted {
            let allowed = apply_filters(
                ctx,
                "http_request_host_is_external",
                Value::Bool(false),
                &[
                    Value::String(host.as_bytes().to_vec()),
                    Value::String(cleaned.as_bytes().to_vec()),
                ],
            )
            .to_bool();
            if !allowed {
                return None;
            }
        }
    }

    let Some(port) = parsed_url.port else {
        return Some(cleaned);
    };

    let mut default_ports = PhpArray::new();
    default_ports.insert(Key::Int(0), Value::Int(80));
    default_ports.insert(Key::Int(1), Value::Int(443));
    default_ports.insert(Key::Int(2), Value::Int(8080));
    let allowed_ports_val = apply_filters(
        ctx,
        "http_allowed_safe_ports",
        Value::Array(default_ports),
        &[
            Value::String(host.as_bytes().to_vec()),
            Value::String(cleaned.as_bytes().to_vec()),
        ],
    );
    if let Value::Array(arr) = allowed_ports_val {
        let port_allowed = arr
            .iter()
            .any(|(_, v)| matches!(v, Value::Int(p) if *p == i64::from(port)));
        if port_allowed {
            return Some(cleaned);
        }
    }

    if let Some(home_parts) = parsed_home
        && same_host
        && home_parts.port == Some(port)
    {
        return Some(cleaned);
    }

    None
}

/// Validate a resolved `IpAddr` at connection time (SSRF / DNS rebinding defense).
pub(crate) fn is_resolved_ip_safe<C: HttpContext>(
    ctx: &mut C,
    ip: IpAddr,
    host: &str,
    url: &str,
    same_host: bool,
) -> bool {
    if same_host || !is_restricted_ip(ip) {
        return true;
    }
    apply_filters(
        ctx,
        "http_request_host_is_external",
        Value::Bool(false),
        &[
            Value::String(host.as_bytes().to_vec()),
            Value::String(url.as_bytes().to_vec()),
        ],
    )
    .to_bool()
}

/// Check `WP_HTTP_BLOCK_EXTERNAL` / `WP_ACCESSIBLE_HOSTS` and `wordpress.org` blocklist.
pub fn block_request<C: HttpContext>(ctx: &mut C, uri: &str) -> bool {
    let Some(check) = parse_url_parts(uri) else {
        return true;
    };
    let Some(ref host) = check.host else {
        return true;
    };
    if is_blocked_wordpress_org_host(host) {
        return true;
    }

    let cfg = ctx.http_config();
    if !cfg.block_external {
        return false;
    }

    let site = ctx.site_url();
    let home_host = parse_url_parts(&site).and_then(|p| p.host);
    if host == "localhost" || home_host.as_deref() == Some(host.as_str()) {
        return apply_filters(ctx, "block_local_requests", Value::Bool(false), &[]).to_bool();
    }

    let Some(ref accessible) = cfg.accessible_hosts else {
        return true;
    };

    for pattern in accessible
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if pattern.contains('*') {
            if wildcard_match_ci(pattern, host) {
                return false;
            }
        } else if pattern == host {
            return false;
        }
    }
    true
}

fn wildcard_match_ci(pattern: &str, text: &str) -> bool {
    let p = pattern.to_ascii_lowercase();
    let t = text.to_ascii_lowercase();
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == t;
    }
    let mut rest = t.as_str();
    if !rest.starts_with(parts[0]) {
        return false;
    }
    rest = &rest[parts[0].len()..];
    for part in &parts[1..parts.len() - 1] {
        if part.is_empty() {
            continue;
        }
        let Some(pos) = rest.find(part) else {
            return false;
        };
        rest = &rest[pos + part.len()..];
    }
    rest.ends_with(parts[parts.len() - 1])
}

/// Convert a relative URL to an absolute URL relative to `base_url`,
/// matching `WP_Http::make_absolute_url`.
pub fn make_absolute_url(maybe_relative_path: &str, base_url: &str) -> String {
    if base_url.is_empty() {
        return maybe_relative_path.to_string();
    }
    let Some(url_parts) = parse_url_parts(base_url) else {
        return maybe_relative_path.to_string();
    };
    let Some(rel_parts) = parse_url_parts(maybe_relative_path) else {
        return maybe_relative_path.to_string();
    };

    if rel_parts.scheme.as_deref().is_some_and(|s| !s.is_empty()) {
        return maybe_relative_path.to_string();
    }

    let Some(base_scheme) = url_parts.scheme.as_deref() else {
        return maybe_relative_path.to_string();
    };
    let mut absolute = format!("{base_scheme}://");

    if let Some(ref rel_host) = rel_parts.host {
        absolute.push_str(rel_host);
        if let Some(p) = rel_parts.port {
            absolute.push_str(&format!(":{p}"));
        }
    } else if let Some(ref base_host) = url_parts.host {
        absolute.push_str(base_host);
        if let Some(p) = url_parts.port {
            absolute.push_str(&format!(":{p}"));
        }
    }

    let mut path = url_parts
        .path
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("/")
        .to_string();

    if let Some(ref rel_path) = rel_parts.path
        && !rel_path.is_empty()
    {
        if rel_path.starts_with('/') {
            path = rel_path.clone();
        } else {
            if let Some(pos) = path.rfind('/') {
                path.truncate(pos + 1);
            } else {
                path.clear();
            }
            path.push_str(rel_path);
            path = normalize_dot_dot(&path);
        }
    }

    if let Some(ref q) = rel_parts.query
        && !q.is_empty()
    {
        path.push('?');
        path.push_str(q);
    }
    if let Some(ref f) = rel_parts.fragment
        && !f.is_empty()
    {
        path.push('#');
        path.push_str(f);
    }

    format!("{absolute}/{}", path.trim_start_matches('/'))
}

fn normalize_dot_dot(input: &str) -> String {
    let mut path = input.to_string();
    while let Some(idx) = path.find("../") {
        if idx <= 1 {
            break;
        }
        let prefix = &path[..idx];
        let trimmed = prefix.strip_suffix('/').unwrap_or(prefix);
        if let Some(slash) = trimmed.rfind('/') {
            let new_path = format!("{}{}", &prefix[..=slash], &path[idx + 3..]);
            path = new_path;
        } else {
            let new_path = path[idx + 3..].to_string();
            path = new_path;
        }
    }
    while let Some(rest) = path.strip_prefix("/../") {
        path = format!("/{rest}");
    }
    path
}

/// `get_http_origin()` from `wp-includes/http.php`.
pub fn get_http_origin<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    raw_origin: Option<&str>,
) -> String {
    let origin = raw_origin.filter(|o| !o.is_empty()).unwrap_or("");
    let filtered = apply_filters(
        ctx,
        "http_origin",
        Value::String(origin.as_bytes().to_vec()),
        &[],
    );
    String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned()
}

/// `get_allowed_http_origins()` from `wp-includes/http.php`.
pub fn get_allowed_http_origins<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    admin_url: &str,
    home_url: &str,
) -> Vec<String> {
    let host = |url: &str| match wp_parse_url(url.as_bytes(), 1) {
        Value::String(h) => String::from_utf8_lossy(&h).into_owned(),
        _ => String::new(),
    };
    let admin_host = host(admin_url);
    let home_host = host(home_url);
    let mut origins = Vec::with_capacity(4);
    for candidate in [
        format!("http://{admin_host}"),
        format!("https://{admin_host}"),
        format!("http://{home_host}"),
        format!("https://{home_host}"),
    ] {
        if !origins.contains(&candidate) {
            origins.push(candidate);
        }
    }
    let mut arr = PhpArray::new();
    for (i, o) in origins.iter().enumerate() {
        arr.insert(Key::Int(i as i64), Value::String(o.as_bytes().to_vec()));
    }
    let filtered = apply_filters(ctx, "allowed_http_origins", Value::Array(arr), &[]);
    match filtered {
        Value::Array(a) => a
            .iter()
            .map(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .collect(),
        _ => Vec::new(),
    }
}

/// `is_allowed_http_origin()` from `wp-includes/http.php`.
pub fn is_allowed_http_origin<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    origin: Option<&str>,
    raw_request_origin: Option<&str>,
    admin_url: &str,
    home_url: &str,
) -> String {
    let origin_arg = match origin {
        Some(s) => Value::String(s.as_bytes().to_vec()),
        None => Value::Null,
    };
    let mut resolved = match origin {
        Some(s) => s.to_owned(),
        None => get_http_origin(ctx, raw_request_origin),
    };
    if !resolved.is_empty() {
        let allowed = get_allowed_http_origins(ctx, admin_url, home_url);
        if !allowed.iter().any(|candidate| candidate == &resolved) {
            resolved.clear();
        }
    }
    let filtered = apply_filters(
        ctx,
        "allowed_http_origin",
        Value::String(resolved.into_bytes()),
        &[origin_arg],
    );
    String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned()
}
