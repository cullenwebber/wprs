//! Async HTTP/1.1 client with cookie jars, multipart/form/JSON helpers,
//! gzip/brotli decoding, nonce scrapers, and rich diagnostic error messages.

use std::collections::BTreeMap;
use std::io::Read;
use std::time::Duration;

use base64::Engine;
use flate2::read::GzDecoder;
use regex::Regex;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use url::form_urlencoded;

use crate::E2eResult;

/// One HTTP response captured by [`HttpClient`].
#[derive(Debug, Clone)]
pub struct Response {
    pub method: String,
    pub path: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// First header value matching `name` (case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// All header values matching `name` (case-insensitive).
    pub fn headers_all(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    /// Location header value, if present.
    pub fn location(&self) -> Option<&str> {
        self.header("location")
    }

    /// Response body decoded as UTF-8 (lossy).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Decompress gzip or brotli body if `Content-Encoding` is set; otherwise raw bytes.
    pub fn decoded_body(&self) -> E2eResult<Vec<u8>> {
        match self
            .header("content-encoding")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("gzip") => {
                let mut dec = GzDecoder::new(self.body.as_slice());
                let mut out = Vec::new();
                dec.read_to_end(&mut out)
                    .map_err(|e| format!("gzip decode failed: {e}\n{}", self.debug_summary()))?;
                Ok(out)
            }
            Some("br") => {
                let mut dec = brotli::Decompressor::new(self.body.as_slice(), 4096);
                let mut out = Vec::new();
                dec.read_to_end(&mut out)
                    .map_err(|e| format!("brotli decode failed: {e}\n{}", self.debug_summary()))?;
                Ok(out)
            }
            _ => Ok(self.body.clone()),
        }
    }

    /// Parse body as JSON.
    pub fn json(&self) -> E2eResult<Value> {
        serde_json::from_slice(&self.body)
            .map_err(|e| format!("invalid JSON response ({e})\n{}", self.debug_summary()))
    }

    /// Assert exact HTTP status code.
    pub fn assert_status(&self, expected: u16) -> E2eResult<&Self> {
        if self.status != expected {
            return Err(format!(
                "expected HTTP {expected}, got HTTP {}\n{}",
                self.status,
                self.debug_summary()
            ));
        }
        Ok(self)
    }

    /// Assert HTTP status is in an allowed set.
    pub fn assert_status_in(&self, allowed: &[u16]) -> E2eResult<&Self> {
        if !allowed.contains(&self.status) {
            return Err(format!(
                "expected HTTP status in {allowed:?}, got HTTP {}\n{}",
                self.status,
                self.debug_summary()
            ));
        }
        Ok(self)
    }

    /// Assert body contains `needle`.
    pub fn assert_contains(&self, needle: &str) -> E2eResult<&Self> {
        let text = self.text();
        if !text.contains(needle) {
            return Err(format!(
                "response body missing expected substring {needle:?}\n{}",
                self.debug_summary()
            ));
        }
        Ok(self)
    }

    /// Assert body does NOT contain `needle`.
    pub fn assert_not_contains(&self, needle: &str) -> E2eResult<&Self> {
        let text = self.text();
        if text.contains(needle) {
            return Err(format!(
                "response body unexpectedly contained {needle:?}\n{}",
                self.debug_summary()
            ));
        }
        Ok(self)
    }

    /// Assert a header exists and contains `needle` (case-insensitive substring).
    pub fn assert_header_contains(&self, name: &str, needle: &str) -> E2eResult<&Self> {
        match self.header(name) {
            Some(val)
                if val
                    .to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase()) =>
            {
                Ok(self)
            }
            Some(val) => Err(format!(
                "header {name:?} was {val:?}, expected it to contain {needle:?}\n{}",
                self.debug_summary()
            )),
            None => Err(format!(
                "missing expected header {name:?}\n{}",
                self.debug_summary()
            )),
        }
    }

    /// Assert a header is absent.
    pub fn assert_header_absent(&self, name: &str) -> E2eResult<&Self> {
        if let Some(val) = self.header(name) {
            return Err(format!(
                "expected header {name:?} to be absent, but got {val:?}\n{}",
                self.debug_summary()
            ));
        }
        Ok(self)
    }

    /// Human-readable HTTP failure snippet (method, path, status, headers, body preview).
    pub fn debug_summary(&self) -> String {
        let mut out = format!(
            "  Request: {} {}\n  Status:  {}\n  Headers:\n",
            self.method, self.path, self.status
        );
        for (k, v) in &self.headers {
            out.push_str(&format!("    {k}: {v}\n"));
        }
        let body_str = String::from_utf8_lossy(&self.body);
        if let Some(pos) = body_str.find("<div class=\"wp-die-message\">") {
            let snippet: String = body_str[pos..].chars().take(600).collect();
            out.push_str(&format!(
                "  wp-die-message:\n    {}\n",
                snippet.replace('\n', "\n    ")
            ));
        }
        let preview: String = body_str.chars().take(1200).collect();
        out.push_str(&format!(
            "  Body ({} bytes):\n    {}\n",
            self.body.len(),
            preview.replace('\n', "\n    ")
        ));
        out
    }
}

/// Session cookie jar storing `name -> value` pairs.
#[derive(Debug, Default, Clone)]
pub struct CookieJar {
    cookies: BTreeMap<String, String>,
}

impl CookieJar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn absorb(&mut self, resp: &Response) {
        for raw in resp.headers_all("set-cookie") {
            let first = raw.split(';').next().unwrap_or("").trim();
            if let Some((k, v)) = first.split_once('=') {
                let name = k.trim().to_string();
                let val = v.trim().to_string();
                // Check Max-Age=0 or empty/deleted expiry
                let lower = raw.to_ascii_lowercase();
                if val.is_empty()
                    || lower.contains("max-age=0")
                    || lower.contains("expires=thu, 01 jan 1970")
                {
                    self.cookies.remove(&name);
                } else {
                    self.cookies.insert(name, val);
                }
            }
        }
    }

    pub fn set(&mut self, name: impl Into<String>, value: impl Into<String>) {
        self.cookies.insert(name.into(), value.into());
    }

    pub fn remove(&mut self, name: &str) {
        self.cookies.remove(name);
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.cookies.get(name).map(String::as_str)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.cookies.keys().map(String::as_str)
    }

    pub fn clear(&mut self) {
        self.cookies.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    pub fn header_value(&self) -> String {
        self.cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Configurable HTTP/1.1 request builder targeting a loopback `wprs` server.
#[derive(Debug, Clone)]
pub struct HttpClient {
    host: String,
    port: u16,
    pub cookies: CookieJar,
    timeout: Duration,
}

impl HttpClient {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            cookies: CookieJar::new(),
            timeout: Duration::from_secs(30),
        }
    }

    /// Create a fresh anonymous client pointing at the same server (empty cookie jar).
    pub fn fresh(&self) -> Self {
        Self::new(self.host.clone(), self.port)
    }

    pub fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    /// Send an HTTP/1.1 request with full control over method, raw path, headers, and body.
    pub async fn request(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        use_jar: bool,
    ) -> E2eResult<Response> {
        let addr = format!("{}:{}", self.host, self.port);
        let mut stream = tokio::time::timeout(self.timeout, TcpStream::connect(&addr))
            .await
            .map_err(|_| format!("TCP connect timeout to {addr} for {method} {path}"))?
            .map_err(|e| format!("TCP connect failed to {addr} for {method} {path}: {e}"))?;

        let mut req_buf = Vec::with_capacity(256 + body.len());
        req_buf.extend_from_slice(format!("{method} {path} HTTP/1.1\r\n").as_bytes());

        let has_host = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host"));
        if !has_host {
            req_buf.extend_from_slice(format!("Host: {}:{}\r\n", self.host, self.port).as_bytes());
        }
        let has_conn = headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("connection"));
        if !has_conn {
            req_buf.extend_from_slice(b"Connection: close\r\n");
        }
        let has_cookie = headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("cookie"));
        if use_jar && !has_cookie && !self.cookies.is_empty() {
            req_buf.extend_from_slice(
                format!("Cookie: {}\r\n", self.cookies.header_value()).as_bytes(),
            );
        }
        let has_cl = headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-length"));
        if !has_cl && (!body.is_empty() || matches!(method, "POST" | "PUT" | "PATCH")) {
            req_buf.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
        }
        for (k, v) in headers {
            req_buf.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
        }
        req_buf.extend_from_slice(b"\r\n");
        req_buf.extend_from_slice(body);

        tokio::time::timeout(self.timeout, stream.write_all(&req_buf))
            .await
            .map_err(|_| format!("write timeout for {method} {path}"))?
            .map_err(|e| format!("write failed for {method} {path}: {e}"))?;

        let resp = tokio::time::timeout(self.timeout, read_http_response(stream, method, path))
            .await
            .map_err(|_| format!("read timeout for {method} {path}"))??;

        if use_jar {
            self.cookies.absorb(&resp);
        }
        Ok(resp)
    }

    pub async fn get(&mut self, path: &str) -> E2eResult<Response> {
        self.request("GET", path, &[], &[], true).await
    }

    pub async fn get_with_headers(
        &mut self,
        path: &str,
        headers: &[(&str, &str)],
    ) -> E2eResult<Response> {
        self.request("GET", path, headers, &[], true).await
    }

    pub async fn head(&mut self, path: &str) -> E2eResult<Response> {
        self.request("HEAD", path, &[], &[], true).await
    }

    pub async fn post_form(&mut self, path: &str, fields: &[(&str, &str)]) -> E2eResult<Response> {
        self.post_form_with_headers(path, fields, &[]).await
    }

    pub async fn post_form_with_headers(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
        extra_headers: &[(&str, &str)],
    ) -> E2eResult<Response> {
        let encoded = encode_form(fields);
        let mut hdrs = vec![("Content-Type", "application/x-www-form-urlencoded")];
        hdrs.extend_from_slice(extra_headers);
        self.request("POST", path, &hdrs, encoded.as_bytes(), true)
            .await
    }

    pub async fn post_json(
        &mut self,
        path: &str,
        payload: &Value,
        extra_headers: &[(&str, &str)],
    ) -> E2eResult<Response> {
        self.send_json("POST", path, payload, extra_headers).await
    }

    pub async fn put_json(
        &mut self,
        path: &str,
        payload: &Value,
        extra_headers: &[(&str, &str)],
    ) -> E2eResult<Response> {
        self.send_json("PUT", path, payload, extra_headers).await
    }

    pub async fn patch_json(
        &mut self,
        path: &str,
        payload: &Value,
        extra_headers: &[(&str, &str)],
    ) -> E2eResult<Response> {
        self.send_json("PATCH", path, payload, extra_headers).await
    }

    pub async fn delete_with_headers(
        &mut self,
        path: &str,
        extra_headers: &[(&str, &str)],
    ) -> E2eResult<Response> {
        self.request("DELETE", path, extra_headers, &[], true).await
    }

    pub async fn send_json(
        &mut self,
        method: &str,
        path: &str,
        payload: &Value,
        extra_headers: &[(&str, &str)],
    ) -> E2eResult<Response> {
        let body = serde_json::to_vec(payload).map_err(|e| format!("JSON encode error: {e}"))?;
        let mut hdrs = vec![
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
        ];
        hdrs.extend_from_slice(extra_headers);
        self.request(method, path, &hdrs, &body, true).await
    }

    pub async fn post_multipart(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
        files: &[MultipartFile<'_>],
        extra_headers: &[(&str, &str)],
    ) -> E2eResult<Response> {
        let boundary = "----WprsE2eBoundary7MA4YWxkTrZu0gW";
        let body = build_multipart(boundary, fields, files);
        let ct = format!("multipart/form-data; boundary={boundary}");
        let mut hdrs: Vec<(&str, &str)> = vec![("Content-Type", &ct)];
        hdrs.extend_from_slice(extra_headers);
        self.request("POST", path, &hdrs, &body, true).await
    }

    /// Log in via `/wp-login.php` and populate this client's cookie jar.
    pub async fn login(&mut self, username: &str, password: &str) -> E2eResult<Response> {
        self.login_at("/wp-login.php", username, password, false)
            .await
    }

    /// Log in at a custom login path (e.g. `/wp-login.php` or `/secret-portal`).
    pub async fn login_at(
        &mut self,
        login_path: &str,
        username: &str,
        password: &str,
        remember: bool,
    ) -> E2eResult<Response> {
        let get_resp = self.get(login_path).await?;
        get_resp.assert_status(200)?;

        let redirect_to = format!("{}/wp-admin/", self.base_url());
        let mut fields = vec![
            ("log", username),
            ("pwd", password),
            ("redirect_to", redirect_to.as_str()),
            ("testcookie", "1"),
            ("wp-submit", "Log In"),
        ];
        if remember {
            fields.push(("rememberme", "forever"));
        }
        let resp = self.post_form(login_path, &fields).await?;
        resp.assert_status(302)?;
        Ok(resp)
    }

    /// Fetch a fresh `wp_rest` nonce by loading `/wp-admin/post-new.php` (or `post.php?post=1&action=edit`).
    pub async fn fetch_rest_nonce(&mut self) -> E2eResult<String> {
        let resp = self.get("/wp-admin/post.php?post=1&action=edit").await?;
        resp.assert_status(200)?;
        extract_wp_api_nonce(&resp.text()).ok_or_else(|| {
            format!(
                "could not extract wpApiSettings nonce\n{}",
                resp.debug_summary()
            )
        })
    }
}

/// File part for [`HttpClient::post_multipart`].
pub struct MultipartFile<'a> {
    pub field_name: &'a str,
    pub filename: &'a str,
    pub content_type: &'a str,
    pub bytes: &'a [u8],
}

pub fn encode_form(fields: &[(&str, &str)]) -> String {
    let mut ser = form_urlencoded::Serializer::new(String::new());
    for (k, v) in fields {
        ser.append_pair(k, v);
    }
    ser.finish()
}

pub fn build_multipart(
    boundary: &str,
    fields: &[(&str, &str)],
    files: &[MultipartFile<'_>],
) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"\r\n");
    }
    for file in files {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!(
                "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\n",
                file.field_name, file.filename
            )
            .as_bytes(),
        );
        body.extend_from_slice(format!("Content-Type: {}\r\n\r\n", file.content_type).as_bytes());
        body.extend_from_slice(file.bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

pub fn basic_auth_header(username: &str, password: &str) -> String {
    let raw = format!("{username}:{password}");
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(raw.as_bytes())
    )
}

/// Extract `wpApiSettings` REST nonce from an admin HTML page.
pub fn extract_wp_api_nonce(html: &str) -> Option<String> {
    let pos = html.find("wpApiSettings")?;
    let tail = &html[pos..];
    let re = Regex::new(r#""nonce"\s*:\s*"([^"]+)""#).ok()?;
    re.captures(tail).map(|c| c[1].to_string())
}

/// Extract `value="..."` of an `<input ... name="<name>" ...>` tag (either attribute order).
pub fn extract_input_value(html: &str, input_name: &str) -> Option<String> {
    let escaped = regex::escape(input_name);
    let pat1 =
        format!(r#"<input\b[^>]*\bname=["']{escaped}["'][^>]*\bvalue=["']([^"']*)["'][^>]*>"#);
    let pat2 =
        format!(r#"<input\b[^>]*\bvalue=["']([^"']*)["'][^>]*\bname=["']{escaped}["'][^>]*>"#);
    for pat in [pat1, pat2] {
        if let Ok(re) = Regex::new(&pat)
            && let Some(caps) = re.captures(html)
        {
            return Some(html_unescape(&caps[1]));
        }
    }
    None
}

/// Extract the first `href="..."` attribute whose value contains `needle`.
pub fn extract_href_containing(html: &str, needle: &str) -> Option<String> {
    let re = Regex::new(r#"href=["']([^"']+)["']"#).ok()?;
    for caps in re.captures_iter(html) {
        let href = html_unescape(&caps[1]);
        if href.contains(needle) {
            return Some(href);
        }
    }
    None
}

/// Convert an absolute URL or relative path into a request path+query (e.g. `/wp-admin/...`).
pub fn to_request_path(url_or_path: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url_or_path) {
        let mut s = parsed.path().to_string();
        if let Some(q) = parsed.query() {
            s.push('?');
            s.push_str(q);
        }
        s
    } else {
        url_or_path.to_string()
    }
}

pub fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&#038;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

async fn read_http_response(stream: TcpStream, method: &str, path: &str) -> E2eResult<Response> {
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    let n = reader
        .read_line(&mut status_line)
        .await
        .map_err(|e| format!("failed reading status line for {method} {path}: {e}"))?;
    if n == 0 {
        return Err(format!("empty response (EOF) for {method} {path}"));
    }

    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("malformed HTTP status line {status_line:?} for {method} {path}"))?;

    let mut headers = Vec::new();
    let mut content_length: Option<usize> = None;
    let mut chunked = false;

    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("failed reading header for {method} {path}: {e}"))?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if let Some((k, v)) = trimmed.split_once(':') {
            let name = k.trim().to_string();
            let val = v.trim().to_string();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = val.parse().ok();
            } else if name.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
            headers.push((name, val));
        }
    }

    let body = if method.eq_ignore_ascii_case("HEAD") || matches!(status, 100..=199 | 204 | 304) {
        Vec::new()
    } else if chunked {
        read_chunked_body(&mut reader).await?
    } else if let Some(len) = content_length {
        let mut buf = vec![0u8; len];
        reader
            .read_exact(&mut buf)
            .await
            .map_err(|e| format!("failed reading {len}-byte body for {method} {path}: {e}"))?;
        buf
    } else {
        let mut buf = Vec::new();
        reader
            .read_to_end(&mut buf)
            .await
            .map_err(|e| format!("failed reading body to EOF for {method} {path}: {e}"))?;
        buf
    };

    Ok(Response {
        method: method.to_string(),
        path: path.to_string(),
        status,
        headers,
        body,
    })
}

async fn read_chunked_body<R: AsyncBufReadExt + Unpin>(reader: &mut R) -> E2eResult<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        let n = reader
            .read_line(&mut size_line)
            .await
            .map_err(|e| format!("chunked size read error: {e}"))?;
        if n == 0 {
            break;
        }
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        if hex_part.is_empty() {
            continue;
        }
        let chunk_len = usize::from_str_radix(hex_part, 16)
            .map_err(|e| format!("invalid chunk size {hex_part:?}: {e}"))?;
        if chunk_len == 0 {
            // Drain trailer lines until blank line
            loop {
                let mut trailer = String::new();
                let tn = reader.read_line(&mut trailer).await.unwrap_or(0);
                if tn == 0 || trailer == "\r\n" || trailer == "\n" {
                    break;
                }
            }
            break;
        }
        let mut chunk = vec![0u8; chunk_len];
        reader
            .read_exact(&mut chunk)
            .await
            .map_err(|e| format!("chunked body read error: {e}"))?;
        out.extend_from_slice(&chunk);
        // Consume trailing CRLF
        let mut crlf = String::new();
        let _ = reader.read_line(&mut crlf).await;
    }
    Ok(out)
}
