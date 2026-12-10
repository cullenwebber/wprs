//! `WP_Http_Cookie` and `WP_Http::buildCookieHeader` / `normalize_cookies`.

use url::Url;

/// A parsed HTTP cookie, matching WordPress `WP_Http_Cookie`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WpHttpCookie {
    pub name: String,
    pub value: String,
    pub expires: Option<i64>,
    pub path: Option<String>,
    pub domain: Option<String>,
    pub port: Option<String>,
    pub host_only: bool,
    pub secure: bool,
    pub http_only: bool,
}

impl WpHttpCookie {
    /// Parse a `Set-Cookie` header value against `requested_url`.
    pub fn parse_set_cookie(header: &str, requested_url: &str) -> Option<Self> {
        let mut parts = header.split(';');
        let name_value = parts.next()?.trim();
        let (name, value) = name_value.split_once('=')?;
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let value = value.trim().to_string();

        let parsed_url = Url::parse(requested_url).ok();
        let mut cookie = Self {
            name: name.to_string(),
            value,
            expires: None,
            path: parsed_url.as_ref().map(|u| {
                let p = u.path();
                if let Some(pos) = p.rfind('/') {
                    if pos == 0 {
                        "/".to_string()
                    } else {
                        p[..pos].to_string()
                    }
                } else {
                    "/".to_string()
                }
            }),
            domain: parsed_url
                .as_ref()
                .and_then(|u| u.host_str().map(str::to_string)),
            port: parsed_url
                .as_ref()
                .and_then(|u| u.port().map(|p| p.to_string())),
            host_only: true,
            secure: false,
            http_only: false,
        };

        for attr in parts {
            let attr = attr.trim();
            if attr.is_empty() {
                continue;
            }
            if let Some((k, v)) = attr.split_once('=') {
                let k_lower = k.trim().to_ascii_lowercase();
                let v = v.trim();
                match k_lower.as_str() {
                    "expires" => {
                        if let Ok(st) = httpdate::parse_http_date(v)
                            && let Ok(dur) = st.duration_since(std::time::UNIX_EPOCH)
                        {
                            cookie.expires = Some(dur.as_secs() as i64);
                        }
                    }
                    "max-age" => {
                        if let Ok(secs) = v.parse::<i64>() {
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs() as i64)
                                .unwrap_or(0);
                            cookie.expires = Some(now + secs);
                        }
                    }
                    "path" => {
                        if !v.is_empty() {
                            cookie.path = Some(v.to_string());
                        }
                    }
                    "domain" => {
                        let d = v.trim_start_matches('.').to_ascii_lowercase();
                        if !d.is_empty() {
                            cookie.domain = Some(d);
                            cookie.host_only = false;
                        }
                    }
                    "port" => {
                        cookie.port = Some(v.to_string());
                    }
                    _ => {}
                }
            } else {
                match attr.to_ascii_lowercase().as_str() {
                    "secure" => cookie.secure = true,
                    "httponly" => cookie.http_only = true,
                    _ => {}
                }
            }
        }

        Some(cookie)
    }

    /// Format `name=value` for the `Cookie` request header.
    pub fn get_header_value(&self) -> String {
        format!("{}={}", self.name, self.value)
    }

    /// Format `name=value` applying `wp_http_cookie_value` (`WP_Http_Cookie::getHeaderValue`).
    pub fn get_header_value_filtered<C: wprs_hooks::HookContext>(&self, ctx: &mut C) -> String {
        let filtered = wprs_hooks::apply_filters(
            ctx,
            "wp_http_cookie_value",
            wprs_php::Value::String(self.value.as_bytes().to_vec()),
            &[wprs_php::Value::String(self.name.as_bytes().to_vec())],
        );
        let val = String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned();
        format!("{}={val}", self.name)
    }

    /// `WP_Http_Cookie::getFullHeader()`.
    pub fn get_full_header<C: wprs_hooks::HookContext>(&self, ctx: &mut C) -> String {
        format!("Cookie: {}", self.get_header_value_filtered(ctx))
    }

    /// `WP_Http_Cookie::get_attributes()`.
    pub fn get_attributes(&self) -> (Option<i64>, Option<String>, Option<String>) {
        (self.expires, self.path.clone(), self.domain.clone())
    }

    /// Check whether this cookie should be sent to `url` (matches `WP_Http_Cookie::test`).
    pub fn test(&self, url: &str) -> bool {
        let Ok(parsed) = Url::parse(url) else {
            return false;
        };
        if let Some(expires) = self.expires {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if expires < now {
                return false;
            }
        }
        if self.secure && parsed.scheme() != "https" {
            return false;
        }
        if let Some(ref domain) = self.domain {
            let Some(host) = parsed.host_str() else {
                return false;
            };
            let host_lower = host.to_ascii_lowercase();
            let domain_lower = domain.trim_start_matches('.').to_ascii_lowercase();
            if self.host_only {
                if host_lower != domain_lower {
                    return false;
                }
            } else if host_lower != domain_lower
                && !host_lower.ends_with(&format!(".{domain_lower}"))
            {
                return false;
            }
        }
        if let Some(ref path) = self.path {
            let req_path = parsed.path();
            if !cookie_path_matches(req_path, path.as_str()) {
                return false;
            }
        }
        true
    }
}

/// RFC 6265 Section 5.1.4 path-match: `cookie_path` matches `req_path` only when
/// identical, `cookie_path` ends with `/`, or the next byte of `req_path` is `/`.
fn cookie_path_matches(req_path: &str, cookie_path: &str) -> bool {
    if req_path == cookie_path {
        return true;
    }
    if !req_path.starts_with(cookie_path) {
        return false;
    }
    cookie_path.ends_with('/') || req_path.as_bytes().get(cookie_path.len()) == Some(&b'/')
}

/// Build the `Cookie` request header value from a slice of cookies.
pub fn build_cookie_header(cookies: &[WpHttpCookie], url: &str) -> Option<String> {
    let pairs: Vec<String> = cookies
        .iter()
        .filter(|c| c.test(url))
        .map(WpHttpCookie::get_header_value)
        .collect();
    if pairs.is_empty() {
        None
    } else {
        Some(pairs.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_path_matching_enforces_rfc6265_segment_boundary() {
        let cookie = WpHttpCookie {
            name: "sid".into(),
            value: "abc".into(),
            domain: Some("example.com".into()),
            path: Some("/app".into()),
            host_only: true,
            ..Default::default()
        };
        assert!(cookie.test("https://example.com/app"));
        assert!(cookie.test("https://example.com/app/"));
        assert!(cookie.test("https://example.com/app/profile"));
        assert!(!cookie.test("https://example.com/app-evil"));
        assert!(!cookie.test("https://example.com/application/login"));

        let slash_cookie = WpHttpCookie {
            path: Some("/app/".into()),
            ..cookie.clone()
        };
        assert!(slash_cookie.test("https://example.com/app/"));
        assert!(slash_cookie.test("https://example.com/app/profile"));
        assert!(!slash_cookie.test("https://example.com/app"));

        let root_cookie = WpHttpCookie {
            path: Some("/".into()),
            ..cookie
        };
        assert!(root_cookie.test("https://example.com/"));
        assert!(root_cookie.test("https://example.com/anything"));
    }
}
