//! WordPress HTTP Request API (`wp-includes/http.php`, `wp-includes/class-wp-http.php`).
//!
//! Provides `wp_remote_request`, `wp_remote_get`, `wp_remote_post`, `wp_remote_head`,
//! `wp_safe_remote_*`, `wp_remote_retrieve_*`, and `wp_http_validate_url`, enforcing
//! SSRF protections and blocking all requests to `wordpress.org` / `w.org` (SPEC §6.21).
#![forbid(unsafe_code)]

pub mod ai_client;
pub mod ai_client_wp;
pub mod class_requests;
pub mod class_snoopy;
pub mod class_wp_http_compat;
pub mod class_wp_http_curl;
pub mod class_wp_http_encoding;
pub mod class_wp_http_requests_response;
pub mod class_wp_http_streams;
pub mod class_wp_simplepie_file;
pub mod cookie;
pub mod http_hooks;
pub mod ixr;
pub mod ixr_classes;
pub mod ixr_client;
pub mod oembed;
pub mod proxy;
pub mod psr7_extra;
pub mod psr7_message;
pub mod psr7_uri;
pub mod requests;
pub mod simplepie;
pub mod transport;
pub mod validate;

use std::collections::BTreeMap;
use std::path::PathBuf;

use wprs_formatting::protocols::bad_protocol;
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_php::Value;

pub use cookie::WpHttpCookie;
pub use proxy::WpHttpProxy;
pub use validate::{
    block_request, get_allowed_http_origins, get_http_origin, is_allowed_http_origin,
    is_ip_address, make_absolute_url, wp_http_validate_url,
};

/// Site-wide HTTP client configuration (`WP_HTTP_BLOCK_EXTERNAL`, `WP_ACCESSIBLE_HOSTS`, proxy).
#[derive(Debug, Clone, Default)]
pub struct HttpConfig {
    pub block_external: bool,
    pub accessible_hosts: Option<String>,
    pub proxy_host: Option<String>,
    pub proxy_port: Option<u16>,
    pub proxy_username: Option<String>,
    pub proxy_password: Option<String>,
    pub proxy_bypass_hosts: Option<String>,
}

/// Request services required by the HTTP client.
pub trait HttpContext: HookContext {
    fn home_url(&mut self) -> String;
    fn site_url(&mut self) -> String;
    fn wp_version(&self) -> &str;
    fn http_config(&self) -> HttpConfig;
    fn temp_dir(&self) -> PathBuf;
    /// `wp_filter_pre_oembed_result( $result, $url, $args )`.
    fn pre_oembed_result(&mut self, _url: &str, _args: &oembed::OEmbedArgs) -> Option<String> {
        None
    }
}

/// Error returned by `wp_remote_*` (equivalent to `WP_Error`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpError {
    pub code: String,
    pub message: String,
}

impl HttpError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for HttpError {}

/// Single or multiple header values (matching `WpOrg\Requests\Utility\CaseInsensitiveDictionary`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderValue {
    Single(String),
    Multiple(Vec<String>),
}

impl HeaderValue {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Single(s) => s.as_str(),
            Self::Multiple(v) => v.last().map(String::as_str).unwrap_or(""),
        }
    }

    pub fn as_vec(&self) -> Vec<&str> {
        match self {
            Self::Single(s) => vec![s.as_str()],
            Self::Multiple(v) => v.iter().map(String::as_str).collect(),
        }
    }
}

/// Case-insensitive HTTP response headers map.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaseInsensitiveHeaders {
    inner: BTreeMap<String, HeaderValue>,
}

impl CaseInsensitiveHeaders {
    pub fn insert(&mut self, name: impl AsRef<str>, value: String) {
        let key = name.as_ref().to_ascii_lowercase();
        match self.inner.get_mut(&key) {
            None => {
                self.inner.insert(key, HeaderValue::Single(value));
            }
            Some(existing) => match existing {
                HeaderValue::Single(first) => {
                    let prev = std::mem::take(first);
                    *existing = HeaderValue::Multiple(vec![prev, value]);
                }
                HeaderValue::Multiple(vec) => {
                    vec.push(value);
                }
            },
        }
    }

    pub fn get(&self, name: &str) -> Option<&HeaderValue> {
        self.inner.get(&name.to_ascii_lowercase())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &HeaderValue)> {
        self.inner.iter().map(|(k, v)| (k.as_str(), v))
    }
}

/// Response status code and reason phrase.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResponseStatus {
    pub code: u16,
    pub message: String,
}

/// Response returned by `wp_remote_*`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub headers: CaseInsensitiveHeaders,
    pub body: Vec<u8>,
    pub response: ResponseStatus,
    pub cookies: Vec<WpHttpCookie>,
    pub filename: Option<PathBuf>,
}

/// Arguments for `wp_remote_request` / `WP_Http::request`.
#[derive(Debug, Clone)]
pub struct RequestArgs {
    pub method: String,
    pub timeout: Option<f64>,
    pub redirection: Option<i32>,
    pub httpversion: Option<String>,
    pub user_agent: Option<String>,
    pub reject_unsafe_urls: Option<bool>,
    pub blocking: bool,
    pub headers: Vec<(String, String)>,
    pub cookies: Vec<WpHttpCookie>,
    pub body: Option<Vec<u8>>,
    pub compress: bool,
    pub decompress: bool,
    pub sslverify: bool,
    pub stream: bool,
    pub filename: Option<PathBuf>,
    pub limit_response_size: Option<usize>,
}

impl Default for RequestArgs {
    fn default() -> Self {
        Self {
            method: "GET".to_string(),
            timeout: None,
            redirection: None,
            httpversion: None,
            user_agent: None,
            reject_unsafe_urls: None,
            blocking: true,
            headers: Vec::new(),
            cookies: Vec::new(),
            body: None,
            compress: false,
            decompress: true,
            sslverify: true,
            stream: false,
            filename: None,
            limit_response_size: None,
        }
    }
}

/// Resolved request arguments after WordPress defaults and filters.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedArgs {
    pub method: String,
    pub timeout: f64,
    pub redirection: i32,
    pub original_redirection: i32,
    pub httpversion: String,
    pub user_agent: String,
    pub reject_unsafe_urls: bool,
    pub blocking: bool,
    pub headers: Vec<(String, String)>,
    pub cookies: Vec<WpHttpCookie>,
    pub body: Option<Vec<u8>>,
    pub compress: bool,
    pub decompress: bool,
    pub sslverify: bool,
    pub stream: bool,
    pub filename: Option<PathBuf>,
    pub limit_response_size: Option<usize>,
}

impl ResolvedArgs {
    fn to_request_args(&self) -> RequestArgs {
        RequestArgs {
            method: self.method.clone(),
            timeout: Some(self.timeout),
            redirection: Some(self.redirection),
            httpversion: Some(self.httpversion.clone()),
            user_agent: Some(self.user_agent.clone()),
            reject_unsafe_urls: Some(self.reject_unsafe_urls),
            blocking: self.blocking,
            headers: self.headers.clone(),
            cookies: self.cookies.clone(),
            body: self.body.clone(),
            compress: self.compress,
            decompress: self.decompress,
            sslverify: self.sslverify,
            stream: self.stream,
            filename: self.filename.clone(),
            limit_response_size: self.limit_response_size,
        }
    }
}

fn resolve_args<C: HttpContext>(ctx: &mut C, url: &str, args: RequestArgs) -> ResolvedArgs {
    let url_val = Value::String(url.as_bytes().to_vec());

    let default_timeout = match apply_filters(
        ctx,
        "http_request_timeout",
        Value::Int(5),
        std::slice::from_ref(&url_val),
    ) {
        Value::Int(i) => i as f64,
        Value::Float(f) => f,
        _ => 5.0,
    };

    let default_redir_base = if args.method.eq_ignore_ascii_case("HEAD") {
        0
    } else {
        5
    };
    let default_redirection = match apply_filters(
        ctx,
        "http_request_redirection_count",
        Value::Int(default_redir_base),
        std::slice::from_ref(&url_val),
    ) {
        Value::Int(i) => i as i32,
        _ => default_redir_base as i32,
    };

    let default_version = match apply_filters(
        ctx,
        "http_request_version",
        Value::String(b"1.0".to_vec()),
        std::slice::from_ref(&url_val),
    ) {
        Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
        _ => "1.0".to_string(),
    };

    let home = ctx.home_url();
    let default_ua_str = format!("WordPress/{}; {}", ctx.wp_version(), home);
    let default_ua = match apply_filters(
        ctx,
        "http_headers_useragent",
        Value::String(default_ua_str.as_bytes().to_vec()),
        std::slice::from_ref(&url_val),
    ) {
        Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
        _ => default_ua_str,
    };

    let default_reject_unsafe = apply_filters(
        ctx,
        "http_request_reject_unsafe_urls",
        Value::Bool(false),
        std::slice::from_ref(&url_val),
    )
    .to_bool();

    let redirection = args.redirection.unwrap_or(default_redirection);

    ResolvedArgs {
        method: args.method.to_ascii_uppercase(),
        timeout: args.timeout.unwrap_or(default_timeout),
        redirection,
        original_redirection: redirection,
        httpversion: args.httpversion.unwrap_or(default_version),
        user_agent: args.user_agent.unwrap_or(default_ua),
        reject_unsafe_urls: args.reject_unsafe_urls.unwrap_or(default_reject_unsafe),
        blocking: args.blocking,
        headers: args.headers,
        cookies: args.cookies,
        body: args.body,
        compress: args.compress,
        decompress: args.decompress,
        sslverify: args.sslverify,
        stream: args.stream,
        filename: args.filename,
        limit_response_size: args.limit_response_size,
    }
}

/// Performs an HTTP request (`wp_remote_request` / `WP_Http::request`).
pub fn wp_remote_request<C: HttpContext>(
    ctx: &mut C,
    url: &str,
    args: RequestArgs,
) -> Result<HttpResponse, HttpError> {
    let mut resolved = resolve_args(ctx, url, args);
    execute_request(ctx, url, &mut resolved)
}

fn pre_http_response_from_value(pre: Value) -> Result<HttpResponse, HttpError> {
    match pre {
        Value::Object { class, properties } if class == "WP_Error" => {
            let mut code = "http_request_failed".to_string();
            let mut message = String::new();
            if let Some(Value::Array(errors)) =
                properties.get(&wprs_php::Key::from_bytes(b"errors".to_vec()))
                && let Some((k, v)) = errors.iter().next()
            {
                if let wprs_php::Key::String(kb) = k {
                    code = String::from_utf8_lossy(kb).into_owned();
                }
                if let Value::Array(msgs) = v
                    && let Some((_, first_msg)) = msgs.iter().next()
                {
                    message = String::from_utf8_lossy(&first_msg.to_string_bytes()).into_owned();
                }
            }
            Err(HttpError::new(code, message))
        }
        Value::Array(arr) => {
            let body = arr
                .get(&wprs_php::Key::from_bytes(b"body".to_vec()))
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            let mut code = 200_u16;
            let mut message = String::new();
            if let Some(Value::Array(resp)) =
                arr.get(&wprs_php::Key::from_bytes(b"response".to_vec()))
            {
                if let Some(c) = resp.get(&wprs_php::Key::from_bytes(b"code".to_vec())) {
                    code = c.to_int().clamp(0, u16::MAX as i64) as u16;
                }
                if let Some(m) = resp.get(&wprs_php::Key::from_bytes(b"message".to_vec())) {
                    message = String::from_utf8_lossy(&m.to_string_bytes()).into_owned();
                }
            }
            let mut headers = CaseInsensitiveHeaders::default();
            if let Some(Value::Array(hdrs)) =
                arr.get(&wprs_php::Key::from_bytes(b"headers".to_vec()))
            {
                for (k, v) in hdrs.iter() {
                    if let wprs_php::Key::String(kb) = k {
                        headers.insert(
                            String::from_utf8_lossy(kb),
                            String::from_utf8_lossy(&v.to_string_bytes()).into_owned(),
                        );
                    }
                }
            }
            Ok(HttpResponse {
                headers,
                body,
                response: ResponseStatus { code, message },
                cookies: Vec::new(),
                filename: None,
            })
        }
        _ => Err(HttpError::new(
            "http_request_failed",
            "Invalid pre_http_request response.",
        )),
    }
}

fn http_response_to_value(resp: &HttpResponse) -> Value {
    let mut hdrs = wprs_php::PhpArray::new();
    for (k, v) in resp.headers.iter() {
        hdrs.insert(
            wprs_php::Key::from_bytes(k.as_bytes().to_vec()),
            Value::String(v.as_str().as_bytes().to_vec()),
        );
    }
    let mut status = wprs_php::PhpArray::new();
    status.insert(
        wprs_php::Key::from_bytes(b"code".to_vec()),
        Value::Int(i64::from(resp.response.code)),
    );
    status.insert(
        wprs_php::Key::from_bytes(b"message".to_vec()),
        Value::String(resp.response.message.as_bytes().to_vec()),
    );
    let mut arr = wprs_php::PhpArray::new();
    arr.insert(
        wprs_php::Key::from_bytes(b"headers".to_vec()),
        Value::Array(hdrs),
    );
    arr.insert(
        wprs_php::Key::from_bytes(b"body".to_vec()),
        Value::String(resp.body.clone()),
    );
    arr.insert(
        wprs_php::Key::from_bytes(b"response".to_vec()),
        Value::Array(status),
    );
    arr.insert(
        wprs_php::Key::from_bytes(b"cookies".to_vec()),
        Value::Array(wprs_php::PhpArray::new()),
    );
    arr.insert(
        wprs_php::Key::from_bytes(b"filename".to_vec()),
        resp.filename.as_ref().map_or(Value::Null, |p| {
            Value::String(p.to_string_lossy().as_bytes().to_vec())
        }),
    );
    Value::Array(arr)
}

fn wp_error_from_http_error(err: &HttpError) -> Value {
    let mut msgs = wprs_php::PhpArray::new();
    msgs.insert(
        wprs_php::Key::Int(0),
        Value::String(err.message.as_bytes().to_vec()),
    );
    let mut errors = wprs_php::PhpArray::new();
    errors.insert(
        wprs_php::Key::from_bytes(err.code.as_bytes().to_vec()),
        Value::Array(msgs),
    );
    let mut props = wprs_php::PhpArray::new();
    props.insert(
        wprs_php::Key::from_bytes(b"errors".to_vec()),
        Value::Array(errors),
    );
    Value::Object {
        class: "WP_Error".into(),
        properties: props,
    }
}

fn apply_filtered_request_args(resolved: &mut ResolvedArgs, filtered: &Value) {
    let Value::Array(arr) = filtered else {
        return;
    };
    let get = |k: &[u8]| arr.get(&wprs_php::Key::from_bytes(k.to_vec()));
    if let Some(v) = get(b"method") {
        resolved.method = String::from_utf8_lossy(&v.to_string_bytes()).to_ascii_uppercase();
    }
    if let Some(v) = get(b"timeout") {
        match v {
            Value::Float(f) => resolved.timeout = *f,
            Value::Int(i) => resolved.timeout = *i as f64,
            _ => {}
        }
    }
    if let Some(v) = get(b"redirection") {
        let new_r = v.to_int() as i32;
        if new_r != resolved.redirection {
            resolved.redirection = new_r;
            resolved.original_redirection = new_r;
        }
    }
    if let Some(v) = get(b"httpversion") {
        resolved.httpversion = String::from_utf8_lossy(&v.to_string_bytes()).into_owned();
    }
    if let Some(v) = get(b"user-agent") {
        resolved.user_agent = String::from_utf8_lossy(&v.to_string_bytes()).into_owned();
    }
    if let Some(v) = get(b"reject_unsafe_urls") {
        resolved.reject_unsafe_urls = v.to_bool();
    }
    if let Some(v) = get(b"blocking") {
        resolved.blocking = v.to_bool();
    }
    if let Some(v) = get(b"sslverify") {
        resolved.sslverify = v.to_bool();
    }
    if let Some(Value::Array(hdrs)) = get(b"headers") {
        let mut out = Vec::new();
        for (k, v) in hdrs.iter() {
            if let wprs_php::Key::String(kb) = k {
                out.push((
                    String::from_utf8_lossy(kb).into_owned(),
                    String::from_utf8_lossy(&v.to_string_bytes()).into_owned(),
                ));
            }
        }
        resolved.headers = out;
    }
}

/// Port of `WP_Http::_get_first_available_transport( $args, $url = null )`.
pub fn get_first_available_transport<C: HttpContext>(
    ctx: &mut C,
    args: &wprs_php::PhpArray,
    url: Option<&str>,
) -> Option<String> {
    let mut defaults = wprs_php::PhpArray::new();
    defaults.insert(wprs_php::Key::Int(0), Value::String(b"curl".to_vec()));
    defaults.insert(wprs_php::Key::Int(1), Value::String(b"streams".to_vec()));
    let url_val = url.map_or(Value::Null, |u| Value::String(u.as_bytes().to_vec()));
    let filtered = apply_filters(
        ctx,
        "http_api_transports",
        Value::Array(defaults),
        &[Value::Array(args.clone()), url_val],
    );
    let Value::Array(order) = filtered else {
        return None;
    };
    for (_, item) in order.iter() {
        let raw = String::from_utf8_lossy(&item.to_string_bytes()).into_owned();
        let name = match raw.as_str() {
            "curl" => "Curl",
            "streams" => "Streams",
            other => other,
        };
        if name == "Curl" || name == "Streams" {
            return Some(format!("WP_Http_{name}"));
        }
    }
    None
}

fn execute_request<C: HttpContext>(
    ctx: &mut C,
    raw_url: &str,
    resolved: &mut ResolvedArgs,
) -> Result<HttpResponse, HttpError> {
    let url_val = Value::String(raw_url.as_bytes().to_vec());
    let mut parsed_args_arr = wprs_php::PhpArray::new();
    parsed_args_arr.insert(
        wprs_php::Key::from_bytes(b"method".to_vec()),
        Value::String(resolved.method.as_bytes().to_vec()),
    );
    parsed_args_arr.insert(
        wprs_php::Key::from_bytes(b"timeout".to_vec()),
        Value::Float(resolved.timeout),
    );
    parsed_args_arr.insert(
        wprs_php::Key::from_bytes(b"redirection".to_vec()),
        Value::Int(i64::from(resolved.redirection)),
    );
    parsed_args_arr.insert(
        wprs_php::Key::from_bytes(b"httpversion".to_vec()),
        Value::String(resolved.httpversion.as_bytes().to_vec()),
    );
    parsed_args_arr.insert(
        wprs_php::Key::from_bytes(b"user-agent".to_vec()),
        Value::String(resolved.user_agent.as_bytes().to_vec()),
    );
    parsed_args_arr.insert(
        wprs_php::Key::from_bytes(b"reject_unsafe_urls".to_vec()),
        Value::Bool(resolved.reject_unsafe_urls),
    );
    parsed_args_arr.insert(
        wprs_php::Key::from_bytes(b"blocking".to_vec()),
        Value::Bool(resolved.blocking),
    );
    parsed_args_arr.insert(
        wprs_php::Key::from_bytes(b"sslverify".to_vec()),
        Value::Bool(resolved.sslverify),
    );
    let mut hdrs_arr = wprs_php::PhpArray::new();
    for (k, v) in &resolved.headers {
        hdrs_arr.insert(
            wprs_php::Key::from_bytes(k.as_bytes().to_vec()),
            Value::String(v.as_bytes().to_vec()),
        );
    }
    parsed_args_arr.insert(
        wprs_php::Key::from_bytes(b"headers".to_vec()),
        Value::Array(hdrs_arr),
    );
    if let Some(limit) = resolved.limit_response_size {
        parsed_args_arr.insert(
            wprs_php::Key::from_bytes(b"limit_response_size".to_vec()),
            Value::Int(limit as i64),
        );
    }
    let parsed_args_val = apply_filters(
        ctx,
        "http_request_args",
        Value::Array(parsed_args_arr),
        std::slice::from_ref(&url_val),
    );
    apply_filtered_request_args(resolved, &parsed_args_val);

    let pre = apply_filters(
        ctx,
        "pre_http_request",
        Value::Bool(false),
        &[parsed_args_val.clone(), url_val.clone()],
    );
    if pre != Value::Bool(false) {
        return pre_http_response_from_value(pre);
    }

    let mut url = if resolved.reject_unsafe_urls {
        wp_http_validate_url(ctx, raw_url).unwrap_or_default()
    } else {
        raw_url.to_string()
    };

    if !url.is_empty() {
        let allowed = validate::allowed_protocols_array(&[b"http", b"https", b"ssl"]);
        url = bad_protocol(url.as_bytes(), &allowed)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
    }

    let parsed = validate::parse_url_parts(&url);
    if url.is_empty()
        || parsed
            .as_ref()
            .and_then(|p| p.scheme.as_deref())
            .is_none_or(str::is_empty)
    {
        let err = HttpError::new("http_request_failed", "A valid URL was not provided.");
        do_action(
            ctx,
            "http_api_debug",
            &[
                wp_error_from_http_error(&err),
                Value::String(b"response".to_vec()),
                Value::String(b"WpOrg\\Requests\\Requests".to_vec()),
                parsed_args_val.clone(),
                Value::String(url.as_bytes().to_vec()),
            ],
        );
        return Err(err);
    }

    if block_request(ctx, &url) {
        let err = HttpError::new(
            "http_request_not_executed",
            format!("User has blocked requests through HTTP to the URL: {url}."),
        );
        do_action(
            ctx,
            "http_api_debug",
            &[
                wp_error_from_http_error(&err),
                Value::String(b"response".to_vec()),
                Value::String(b"WpOrg\\Requests\\Requests".to_vec()),
                parsed_args_val.clone(),
                Value::String(url.as_bytes().to_vec()),
            ],
        );
        return Err(err);
    }

    if resolved.stream {
        if resolved.filename.is_none() {
            let basename = parsed
                .as_ref()
                .and_then(|p| p.path.as_deref())
                .and_then(|p| p.rsplit('/').next())
                .filter(|s| !s.is_empty())
                .unwrap_or("wprs-download");
            resolved.filename = Some(ctx.temp_dir().join(basename));
        }
        resolved.blocking = true;
        if let Some(ref path) = resolved.filename
            && !path.parent().is_some_and(|p| p.exists())
        {
            return Err(HttpError::new(
                "http_request_failed",
                "Destination directory for file streaming does not exist or is not writable.",
            ));
        }
    }

    let verify = apply_filters(
        ctx,
        "https_ssl_verify",
        Value::Bool(resolved.sslverify),
        &[Value::String(url.as_bytes().to_vec())],
    );
    resolved.sslverify = verify.to_bool();

    let req_args = resolved.to_request_args();
    let send_res = transport::send_single_request(ctx, &url, &req_args);
    let debug_val = match &send_res {
        Ok(resp) => http_response_to_value(resp),
        Err(err) => wp_error_from_http_error(err),
    };
    do_action(
        ctx,
        "http_api_debug",
        &[
            debug_val,
            Value::String(b"response".to_vec()),
            Value::String(b"WpOrg\\Requests\\Requests".to_vec()),
            parsed_args_val.clone(),
            Value::String(url.as_bytes().to_vec()),
        ],
    );
    let mut response = send_res?;

    // Handle redirects (`WP_Http::handle_redirects`).
    if resolved.original_redirection != 0
        && (300..=399).contains(&response.response.code)
        && let Some(loc_val) = response.headers.get("location")
    {
        if resolved.redirection <= 0 {
            return Err(HttpError::new("http_request_failed", "Too many redirects."));
        }
        resolved.redirection -= 1;

        let redirect_location = make_absolute_url(loc_val.as_str(), &url);
        if resolved.method == "POST" && matches!(response.response.code, 302 | 303) {
            resolved.method = "GET".to_string();
            resolved.body = None;
        }
        if !is_same_origin(&url, &redirect_location) {
            resolved.headers.retain(|(k, _)| {
                !k.eq_ignore_ascii_case("authorization")
                    && !k.eq_ignore_ascii_case("proxy-authorization")
                    && !k.eq_ignore_ascii_case("cookie")
            });
            resolved.cookies.clear();
        } else {
            for c in &response.cookies {
                if c.test(&redirect_location) {
                    resolved.cookies.push(c.clone());
                }
            }
        }
        let mut final_resp = execute_request(ctx, &redirect_location, resolved)?;
        // Retain cookies from intermediate redirect hops (matching WpOrg\Requests cookie jar).
        let mut merged = response.cookies;
        for c in final_resp.cookies {
            if let Some(pos) = merged.iter().position(|existing| existing.name == c.name) {
                merged[pos] = c;
            } else {
                merged.push(c);
            }
        }
        final_resp.cookies = merged;
        return Ok(final_resp);
    }

    if resolved.blocking {
        let filtered_resp = apply_filters(
            ctx,
            "http_response",
            http_response_to_value(&response),
            &[parsed_args_val, Value::String(url.as_bytes().to_vec())],
        );
        if let Value::Array(arr) = filtered_resp {
            if let Some(body) = arr.get(&wprs_php::Key::from_bytes(b"body".to_vec())) {
                response.body = body.to_string_bytes();
            }
            if let Some(Value::Array(status)) =
                arr.get(&wprs_php::Key::from_bytes(b"response".to_vec()))
            {
                if let Some(c) = status.get(&wprs_php::Key::from_bytes(b"code".to_vec())) {
                    response.response.code = c.to_int().clamp(0, u16::MAX as i64) as u16;
                }
                if let Some(m) = status.get(&wprs_php::Key::from_bytes(b"message".to_vec())) {
                    response.response.message =
                        String::from_utf8_lossy(&m.to_string_bytes()).into_owned();
                }
            }
        }
    }

    Ok(response)
}

fn is_same_origin(from_url: &str, to_url: &str) -> bool {
    let (Some(from), Some(to)) = (
        validate::parse_url_parts(from_url),
        validate::parse_url_parts(to_url),
    ) else {
        return false;
    };
    let (Some(from_scheme), Some(to_scheme)) = (
        from.scheme.as_deref().map(str::to_ascii_lowercase),
        to.scheme.as_deref().map(str::to_ascii_lowercase),
    ) else {
        return false;
    };
    let (Some(from_host), Some(to_host)) = (
        from.host.as_deref().map(str::to_ascii_lowercase),
        to.host.as_deref().map(str::to_ascii_lowercase),
    ) else {
        return false;
    };
    let default_port = |scheme: &str| match scheme {
        "https" | "ssl" => 443,
        "http" => 80,
        _ => 0,
    };
    let from_port = from.port.unwrap_or_else(|| default_port(&from_scheme));
    let to_port = to.port.unwrap_or_else(|| default_port(&to_scheme));
    from_scheme == to_scheme && from_host == to_host && from_port == to_port
}

pub fn wp_remote_get<C: HttpContext>(
    ctx: &mut C,
    url: &str,
    mut args: RequestArgs,
) -> Result<HttpResponse, HttpError> {
    args.method = "GET".to_string();
    wp_remote_request(ctx, url, args)
}

pub fn wp_remote_post<C: HttpContext>(
    ctx: &mut C,
    url: &str,
    mut args: RequestArgs,
) -> Result<HttpResponse, HttpError> {
    args.method = "POST".to_string();
    wp_remote_request(ctx, url, args)
}

pub fn wp_remote_head<C: HttpContext>(
    ctx: &mut C,
    url: &str,
    mut args: RequestArgs,
) -> Result<HttpResponse, HttpError> {
    args.method = "HEAD".to_string();
    wp_remote_request(ctx, url, args)
}

pub fn wp_safe_remote_request<C: HttpContext>(
    ctx: &mut C,
    url: &str,
    mut args: RequestArgs,
) -> Result<HttpResponse, HttpError> {
    args.reject_unsafe_urls = Some(true);
    wp_remote_request(ctx, url, args)
}

pub fn wp_safe_remote_get<C: HttpContext>(
    ctx: &mut C,
    url: &str,
    mut args: RequestArgs,
) -> Result<HttpResponse, HttpError> {
    args.reject_unsafe_urls = Some(true);
    wp_remote_get(ctx, url, args)
}

pub fn wp_safe_remote_post<C: HttpContext>(
    ctx: &mut C,
    url: &str,
    mut args: RequestArgs,
) -> Result<HttpResponse, HttpError> {
    args.reject_unsafe_urls = Some(true);
    wp_remote_post(ctx, url, args)
}

pub fn wp_safe_remote_head<C: HttpContext>(
    ctx: &mut C,
    url: &str,
    mut args: RequestArgs,
) -> Result<HttpResponse, HttpError> {
    args.reject_unsafe_urls = Some(true);
    wp_remote_head(ctx, url, args)
}

pub fn wp_remote_retrieve_headers(response: &HttpResponse) -> &CaseInsensitiveHeaders {
    &response.headers
}

pub fn wp_remote_retrieve_header<'a>(
    response: &'a HttpResponse,
    header: &str,
) -> Option<&'a HeaderValue> {
    response.headers.get(header)
}

pub fn wp_remote_retrieve_response_code(response: &HttpResponse) -> u16 {
    response.response.code
}

pub fn wp_remote_retrieve_response_message(response: &HttpResponse) -> &str {
    &response.response.message
}

pub fn wp_remote_retrieve_body(response: &HttpResponse) -> &[u8] {
    &response.body
}

pub fn wp_remote_retrieve_cookies(response: &HttpResponse) -> &[WpHttpCookie] {
    &response.cookies
}

pub fn wp_remote_retrieve_cookie<'a>(
    response: &'a HttpResponse,
    name: &str,
) -> Option<&'a WpHttpCookie> {
    response.cookies.iter().find(|c| c.name == name)
}

pub fn wp_remote_retrieve_cookie_value<'a>(
    response: &'a HttpResponse,
    name: &str,
) -> Option<&'a str> {
    wp_remote_retrieve_cookie(response, name).map(|c| c.value.as_str())
}

/// `wp_remote_fopen( $uri )`: safe GET with a 10-second timeout returning the response body.
pub fn wp_remote_fopen<C: HttpContext>(ctx: &mut C, uri: &str) -> Option<Vec<u8>> {
    if uri.trim().is_empty() || url::Url::parse(uri).is_err() {
        return None;
    }
    let args = RequestArgs {
        timeout: Some(10.0),
        ..Default::default()
    };
    let response = wp_safe_remote_get(ctx, uri, args).ok()?;
    Some(wp_remote_retrieve_body(&response).to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use wprs_hooks::Hooks;

    struct TestCtx {
        hooks: Hooks<Self>,
        home: String,
        cfg: HttpConfig,
    }

    impl TestCtx {
        fn new(home: &str) -> Self {
            Self {
                hooks: Hooks::new(std::sync::Arc::new(wprs_hooks::Registry::default())),
                home: home.to_string(),
                cfg: HttpConfig::default(),
            }
        }
    }

    impl HookContext for TestCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    impl HttpContext for TestCtx {
        fn home_url(&mut self) -> String {
            self.home.clone()
        }
        fn site_url(&mut self) -> String {
            self.home.clone()
        }
        fn wp_version(&self) -> &str {
            "7.1.4"
        }
        fn http_config(&self) -> HttpConfig {
            self.cfg.clone()
        }
        fn temp_dir(&self) -> PathBuf {
            std::env::temp_dir()
        }
    }

    #[test]
    fn blocks_wordpress_org_hosts() {
        let mut ctx = TestCtx::new("http://example.com");
        for host in [
            "https://wordpress.org/plugins/",
            "https://api.wordpress.org/core/version-check/1.7/",
            "https://downloads.wordpress.org/theme/twentytwentyfive.zip",
            "https://s.w.org/images/core/emoji/15.0.3/svg/1f600.svg",
        ] {
            let err = wp_remote_get(&mut ctx, host, RequestArgs::default()).unwrap_err();
            assert_eq!(err.code, "http_request_not_executed");
            assert!(wp_http_validate_url(&mut ctx, host).is_none());
        }
    }

    #[test]
    fn rejects_private_and_loopback_ips_in_safe_mode() {
        let mut ctx = TestCtx::new("http://example.com");
        for bad in [
            "http://127.0.0.1/test",
            "http://10.0.0.1/test",
            "http://172.16.0.1/test",
            "http://192.168.1.1/test",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.64.0.1/test",
            "http://[::1]/test",
            "ftp://8.8.8.8/file",
            "http://user:pass@8.8.8.8/file",
            "http://8.8.8.8:81/file",
        ] {
            assert!(
                wp_http_validate_url(&mut ctx, bad).is_none(),
                "expected {bad} to be rejected"
            );
        }
        assert_eq!(
            wp_http_validate_url(&mut ctx, "http://8.8.8.8:8080/ok").as_deref(),
            Some("http://8.8.8.8:8080/ok")
        );
    }

    #[test]
    fn make_absolute_url_matches_wp() {
        assert_eq!(
            make_absolute_url("/ok?a=1", "http://example.com/dir/page"),
            "http://example.com/ok?a=1"
        );
        assert_eq!(
            make_absolute_url("../ok", "http://example.com/a/b/c"),
            "http://example.com/a/ok"
        );
        assert_eq!(
            make_absolute_url("https://other.test/x", "http://example.com/"),
            "https://other.test/x"
        );
    }

    #[test]
    fn local_http_get_post_redirect_and_cookies() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            for _ in 0..4 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                if first_line.starts_with("GET /redirect ") {
                    let resp = "HTTP/1.1 302 Found\r\nLocation: /final\r\nSet-Cookie: sid=abc; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    sock.write_all(resp.as_bytes()).unwrap();
                } else if first_line.starts_with("GET /final ") {
                    let has_cookie = req.to_ascii_lowercase().contains("cookie: sid=abc");
                    let body = if has_cookie { "cookie-ok" } else { "no-cookie" };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nX-Custom: val1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    sock.write_all(resp.as_bytes()).unwrap();
                } else if first_line.starts_with("POST /echo ") {
                    let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                    let resp = format!(
                        "HTTP/1.1 201 Created\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    sock.write_all(resp.as_bytes()).unwrap();
                } else {
                    let resp = "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    sock.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        let mut ctx = TestCtx::new(&format!("http://{addr}"));
        let res = wp_remote_get(
            &mut ctx,
            &format!("http://{addr}/redirect"),
            RequestArgs::default(),
        )
        .unwrap();
        assert_eq!(wp_remote_retrieve_response_code(&res), 200);
        assert_eq!(wp_remote_retrieve_body(&res), b"cookie-ok");
        assert_eq!(
            wp_remote_retrieve_header(&res, "x-custom").map(HeaderValue::as_str),
            Some("val1")
        );

        let post_res = wp_remote_post(
            &mut ctx,
            &format!("http://{addr}/echo"),
            RequestArgs {
                body: Some(b"hello=world".to_vec()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(wp_remote_retrieve_response_code(&post_res), 201);
        assert_eq!(wp_remote_retrieve_body(&post_res), b"hello=world");

        // Safe request to same_host that redirects to 169.254.169.254 must fail!
        let safe_err = wp_safe_remote_get(
            &mut ctx,
            &format!("http://{addr}/unsafe-redir"),
            RequestArgs::default(),
        )
        .unwrap_err();
        assert_eq!(safe_err.code, "http_request_failed");

        handle.join().unwrap();
    }

    #[test]
    fn rejects_ipv6_transition_and_special_ranges() {
        use std::net::Ipv6Addr;

        for restricted in [
            "::",
            "::1",
            "::127.0.0.1",
            "::8.8.8.8",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:0:127.0.0.1",
            "::ffff:0:10.0.0.1",
            "64:ff9b::127.0.0.1",
            "64:ff9b::169.254.169.254",
            "64:ff9b:1::1",
            "2002:7f00:0001::1",
            "2002:a9fe:a9fe::1",
            "2002:0a00:0001::1",
            "2001::4136:e378:8000:63bf:3fff:fdd2",
            "fec0::1",
            "2001:db8::1",
            "100::1",
            "2001:2::1",
        ] {
            let ip: Ipv6Addr = restricted.parse().expect("valid IPv6 literal");
            assert!(
                validate::is_restricted_ipv6(ip),
                "expected {restricted} to be restricted"
            );
        }

        let mut ctx = TestCtx::new("http://example.com");
        for bad_url in [
            "http://[64:ff9b::127.0.0.1]/",
            "http://[64:ff9b:1::1]/",
            "http://[2002:7f00:0001::1]/",
            "http://[2001::4136:e378:8000:63bf:3fff:fdd2]/",
            "http://[::ffff:0:127.0.0.1]/",
            "http://[fec0::1]/",
            "http://[2001:db8::1]/",
            "http://[100::1]/",
            "http://[2001:2::1]/",
        ] {
            assert!(
                wp_http_validate_url(&mut ctx, bad_url).is_none(),
                "expected {bad_url} to be rejected"
            );
        }

        let public_v6: Ipv6Addr = "2606:4700:4700::1111".parse().unwrap();
        assert!(!validate::is_restricted_ipv6(public_v6));
    }

    #[test]
    fn proxy_mode_still_enforces_reject_unsafe_urls() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_port = listener.local_addr().unwrap().port();

        let mut ctx = TestCtx::new("http://mysite.test");
        ctx.cfg = HttpConfig {
            proxy_host: Some("127.0.0.1".into()),
            proxy_port: Some(proxy_port),
            ..Default::default()
        };

        let args = RequestArgs {
            reject_unsafe_urls: Some(true),
            ..Default::default()
        };
        let err = transport::send_single_request(
            &mut ctx,
            "http://169.254.169.254/latest/meta-data/",
            &args,
        )
        .unwrap_err();
        assert_eq!(err.code, "http_request_failed");
        drop(listener);
    }

    #[test]
    fn gzip_bomb_respects_limit_response_size() {
        use flate2::Compression;
        use flate2::write::GzEncoder;

        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&vec![0u8; 256 * 1024]).unwrap();
        let compressed = enc.finish().unwrap();
        assert!(compressed.len() < 4096);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                compressed.len()
            );
            sock.write_all(head.as_bytes()).unwrap();
            sock.write_all(&compressed).unwrap();
        });

        let mut ctx = TestCtx::new(&format!("http://{addr}"));
        let err = wp_remote_get(
            &mut ctx,
            &format!("http://{addr}/bomb"),
            RequestArgs {
                limit_response_size: Some(4096),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "http_request_failed");
        handle.join().unwrap();
    }

    #[test]
    fn huge_content_length_and_chunk_size_do_not_oom() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            for i in 0..2 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf);
                if i == 0 {
                    let resp = "HTTP/1.1 200 OK\r\nContent-Length: 999999999999\r\nConnection: close\r\n\r\nhi";
                    sock.write_all(resp.as_bytes()).unwrap();
                } else {
                    let resp = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n7fffffffffffffff\r\nhi";
                    sock.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        let mut ctx = TestCtx::new(&format!("http://{addr}"));
        assert!(
            wp_remote_get(
                &mut ctx,
                &format!("http://{addr}/cl"),
                RequestArgs::default()
            )
            .is_err()
        );
        assert!(
            wp_remote_get(
                &mut ctx,
                &format!("http://{addr}/chunked"),
                RequestArgs::default()
            )
            .is_err()
        );
        handle.join().unwrap();
    }

    #[test]
    fn rejects_crlf_and_nul_injection_in_http_wire_fields() {
        let mut ctx = TestCtx::new("http://127.0.0.1:1");

        // Header value CRLF
        let err = transport::send_single_request(
            &mut ctx,
            "http://127.0.0.1:1/ok",
            &RequestArgs {
                headers: vec![("X-Test".into(), "val\r\nEvil: 1".into())],
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "http_request_failed");

        // Header name CRLF / colon
        assert!(
            transport::send_single_request(
                &mut ctx,
                "http://127.0.0.1:1/ok",
                &RequestArgs {
                    headers: vec![("X-Bad\r\nName".into(), "ok".into())],
                    ..Default::default()
                },
            )
            .is_err()
        );

        // Method CRLF
        assert!(
            transport::send_single_request(
                &mut ctx,
                "http://127.0.0.1:1/ok",
                &RequestArgs {
                    method: "GET /evil HTTP/1.1\r\nX:".into(),
                    ..Default::default()
                },
            )
            .is_err()
        );

        // Path CRLF
        assert!(
            transport::send_single_request(
                &mut ctx,
                "http://127.0.0.1:1/ok\r\nInjected: 1",
                &RequestArgs::default(),
            )
            .is_err()
        );

        // Cookie CRLF / NUL
        assert!(
            transport::send_single_request(
                &mut ctx,
                "http://127.0.0.1:1/ok",
                &RequestArgs {
                    cookies: vec![WpHttpCookie {
                        name: "sid".into(),
                        value: "abc\r\nX-Evil: 1".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            )
            .is_err()
        );
        assert!(
            transport::send_single_request(
                &mut ctx,
                "http://127.0.0.1:1/ok",
                &RequestArgs {
                    cookies: vec![WpHttpCookie {
                        name: "bad\0name".into(),
                        value: "v".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            )
            .is_err()
        );
    }

    #[test]
    fn cross_origin_redirect_strips_auth_and_cookies() {
        assert!(!is_same_origin(
            "https://example.com/a",
            "http://example.com/b"
        ));
        assert!(!is_same_origin("http://a.example/a", "http://b.example/b"));
        assert!(!is_same_origin(
            "http://127.0.0.1:8001/a",
            "http://127.0.0.1:8002/b"
        ));
        assert!(is_same_origin(
            "http://example.com:80/a",
            "http://example.com/b"
        ));

        let dest_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let dest_addr = dest_listener.local_addr().unwrap();
        let origin_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin_addr = origin_listener.local_addr().unwrap();

        let origin_handle = thread::spawn(move || {
            let (mut sock, _) = origin_listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{dest_addr}/target\r\nSet-Cookie: hop=secret; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            sock.write_all(resp.as_bytes()).unwrap();
        });

        let dest_handle = thread::spawn(move || {
            let (mut sock, _) = dest_listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                req.len(),
                req
            );
            sock.write_all(resp.as_bytes()).unwrap();
        });

        let mut ctx = TestCtx::new(&format!("http://{origin_addr}"));
        let res = wp_remote_get(
            &mut ctx,
            &format!("http://{origin_addr}/start"),
            RequestArgs {
                headers: vec![
                    ("Authorization".into(), "Bearer super-secret".into()),
                    ("Proxy-Authorization".into(), "Basic c2VjcmV0".into()),
                    ("Cookie".into(), "raw_sess=secret".into()),
                    ("X-Keep".into(), "yes".into()),
                ],
                cookies: vec![WpHttpCookie {
                    name: "jar_sess".into(),
                    value: "secret2".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .unwrap();

        origin_handle.join().unwrap();
        dest_handle.join().unwrap();

        let echoed = String::from_utf8_lossy(wp_remote_retrieve_body(&res)).to_ascii_lowercase();
        assert!(!echoed.contains("authorization:"));
        assert!(!echoed.contains("proxy-authorization:"));
        assert!(!echoed.contains("cookie:"));
        assert!(!echoed.contains("super-secret"));
        assert!(!echoed.contains("raw_sess"));
        assert!(!echoed.contains("jar_sess"));
        assert!(echoed.contains("x-keep: yes"));
    }
}
