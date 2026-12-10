//! Synchronous HTTP/1.0, HTTP/1.1, and HTTPS (`rustls`) transport for `WP_Http`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use flate2::read::{DeflateDecoder, GzDecoder};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};

use crate::cookie::{WpHttpCookie, build_cookie_header};
use crate::proxy::WpHttpProxy;
use crate::validate::{is_blocked_wordpress_org_host, is_resolved_ip_safe, parse_url_parts};
use crate::{
    CaseInsensitiveHeaders, HttpContext, HttpError, HttpResponse, RequestArgs, ResponseStatus,
};

const MAX_PREALLOC_BYTES: usize = 64 * 1024;
const DEFAULT_MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MAX_STATUS_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADER_LINE_BYTES: usize = 16 * 1024;
const MAX_RESPONSE_HEADERS: usize = 256;
const MAX_TOTAL_HEADER_BYTES: usize = 128 * 1024;
const MAX_CHUNK_LINE_BYTES: usize = 1024;

fn is_http_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

fn has_ctl_injection(s: &str) -> bool {
    s.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f)
}

fn has_request_target_injection(s: &str) -> bool {
    s.bytes().any(|b| b <= 0x20 || b == 0x7f)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WireFieldKind {
    RequestTarget,
    HeaderValue,
}

fn validate_wire_value(kind: WireFieldKind, label: &str, value: &str) -> Result<(), HttpError> {
    let invalid = match kind {
        WireFieldKind::RequestTarget => has_request_target_injection(value),
        WireFieldKind::HeaderValue => has_ctl_injection(value),
    };
    if invalid {
        return Err(HttpError::new(
            "http_request_failed",
            format!("Invalid control character in HTTP {label}."),
        ));
    }
    Ok(())
}

fn format_host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn format_ip_port(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{v4}:{port}"),
        IpAddr::V6(v6) => format!("[{v6}]:{port}"),
    }
}

fn validate_method(method: &str) -> Result<(), HttpError> {
    if method.is_empty() || !method.bytes().all(is_http_tchar) {
        return Err(HttpError::new(
            "http_request_failed",
            "Invalid HTTP request method.",
        ));
    }
    Ok(())
}

fn validate_header_name(name: &str) -> Result<(), HttpError> {
    if name.is_empty() || !name.bytes().all(is_http_tchar) {
        return Err(HttpError::new(
            "http_request_failed",
            "Invalid HTTP header name.",
        ));
    }
    Ok(())
}

fn read_line_limited<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
    label: &str,
) -> Result<Option<String>, HttpError> {
    let mut buf = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .map_err(|e| HttpError::new("http_request_failed", format!("Read error: {e}")))?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if let Some(nl) = available.iter().position(|&b| b == b'\n') {
            let take = nl + 1;
            if buf.len().saturating_add(take) > max_bytes {
                return Err(HttpError::new(
                    "http_request_failed",
                    format!("HTTP {label} exceeded maximum line length."),
                ));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if buf.len().saturating_add(available.len()) > max_bytes {
            return Err(HttpError::new(
                "http_request_failed",
                format!("HTTP {label} exceeded maximum line length."),
            ));
        }
        let len = available.len();
        buf.extend_from_slice(available);
        reader.consume(len);
    }
}

fn validate_request_wire_inputs(
    url: &str,
    parsed: &crate::validate::ParsedUrlParts,
    host: &str,
    is_tls: bool,
    via_proxy: bool,
    proxy: &WpHttpProxy,
    args: &RequestArgs,
) -> Result<(), HttpError> {
    validate_method(&args.method)?;
    validate_wire_value(WireFieldKind::RequestTarget, "host", host)?;
    if via_proxy {
        validate_wire_value(WireFieldKind::RequestTarget, "proxy host", proxy.host())?;
    }
    if via_proxy && !is_tls {
        validate_wire_value(WireFieldKind::RequestTarget, "request target", url)?;
    }
    if let Some(ref p) = parsed.path {
        validate_wire_value(WireFieldKind::RequestTarget, "request path", p)?;
    }
    if let Some(ref q) = parsed.query {
        validate_wire_value(WireFieldKind::RequestTarget, "request query", q)?;
    }
    if let Some(ref ua) = args.user_agent {
        validate_wire_value(WireFieldKind::HeaderValue, "User-Agent header", ua)?;
    }
    for (k, v) in &args.headers {
        validate_header_name(k)?;
        validate_wire_value(WireFieldKind::HeaderValue, "header value", v)?;
    }
    for c in &args.cookies {
        validate_wire_value(WireFieldKind::RequestTarget, "cookie name", &c.name)?;
        validate_wire_value(WireFieldKind::HeaderValue, "cookie value", &c.value)?;
    }
    if via_proxy && proxy.use_authentication() {
        validate_wire_value(
            WireFieldKind::HeaderValue,
            "Proxy-Authorization header",
            &proxy.authentication_header(),
        )?;
    }
    Ok(())
}

#[derive(Debug)]
struct InsecureNoVerifier;

impl ServerCertVerifier for InsecureNoVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn tls_config(sslverify: bool) -> Arc<ClientConfig> {
    static VERIFIED: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    static UNVERIFIED: OnceLock<Arc<ClientConfig>> = OnceLock::new();

    if sslverify {
        Arc::clone(VERIFIED.get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let cfg = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("valid TLS protocol versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(cfg)
        }))
    } else {
        Arc::clone(UNVERIFIED.get_or_init(|| {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let cfg = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("valid TLS protocol versions")
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(InsecureNoVerifier))
                .with_no_client_auth();
            Arc::new(cfg)
        }))
    }
}

enum TransportStream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for TransportStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for TransportStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

pub(crate) fn send_single_request<C: HttpContext>(
    ctx: &mut C,
    url: &str,
    args: &RequestArgs,
) -> Result<HttpResponse, HttpError> {
    let parsed = parse_url_parts(url)
        .ok_or_else(|| HttpError::new("http_request_failed", "A valid URL was not provided."))?;
    let scheme = parsed
        .scheme
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let is_tls = match scheme.as_str() {
        "http" => false,
        "https" | "ssl" => true,
        _ => {
            return Err(HttpError::new(
                "http_request_failed",
                "A valid URL was not provided.",
            ));
        }
    };
    let host = parsed
        .host
        .as_deref()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| HttpError::new("http_request_failed", "A valid URL was not provided."))?;

    if is_blocked_wordpress_org_host(host) {
        return Err(HttpError::new(
            "http_request_not_executed",
            format!("Blocked request to WordPress.org host: {host}"),
        ));
    }

    let default_port = if is_tls { 443 } else { 80 };
    let port = parsed.port.unwrap_or(default_port);

    let home = ctx.home_url();
    let same_host = parse_url_parts(&home)
        .and_then(|p| p.host)
        .is_some_and(|h| h.eq_ignore_ascii_case(host));

    let clean_host = host.trim_matches(['[', ']']);
    let proxy = WpHttpProxy::new(ctx);
    let via_proxy = proxy.is_enabled() && proxy.send_through_proxy(ctx, url);

    validate_request_wire_inputs(url, &parsed, host, is_tls, via_proxy, &proxy, args)?;

    let (connect_host, connect_port) = if via_proxy {
        (
            proxy.host().trim_matches(['[', ']']).to_string(),
            proxy.port(),
        )
    } else {
        (clean_host.to_string(), port)
    };

    let mut pinned_proxy_ip: Option<IpAddr> = None;
    if args.reject_unsafe_urls.unwrap_or(false) {
        if via_proxy {
            // Validate the target host/IP locally and pin the validated IP when
            // forwarding through the proxy so the proxy cannot re-resolve the raw
            // hostname to a private/internal IP (DNS rebinding / split-horizon SSRF).
            let target_addrs: Vec<SocketAddr> = (clean_host, port)
                .to_socket_addrs()
                .map_err(|e| HttpError::new("http_request_failed", format!("cURL error 6: {e}")))?
                .collect();
            if target_addrs.is_empty() {
                return Err(HttpError::new(
                    "http_request_failed",
                    "Could not resolve host.",
                ));
            }
            let all_safe = target_addrs
                .iter()
                .all(|addr| is_resolved_ip_safe(ctx, addr.ip(), clean_host, url, same_host));
            if !all_safe {
                return Err(HttpError::new(
                    "http_request_failed",
                    "A valid URL was not provided.",
                ));
            }
            pinned_proxy_ip = Some(target_addrs[0].ip());
        } else {
            let addrs: Vec<SocketAddr> = (connect_host.as_str(), connect_port)
                .to_socket_addrs()
                .map_err(|e| HttpError::new("http_request_failed", format!("cURL error 6: {e}")))?
                .collect();
            if addrs.is_empty() {
                return Err(HttpError::new(
                    "http_request_failed",
                    "Could not resolve host.",
                ));
            }
            let mut safe = None;
            for addr in addrs {
                if is_resolved_ip_safe(ctx, addr.ip(), clean_host, url, same_host) {
                    safe = Some(addr);
                    break;
                }
            }
            let target_addr = safe.ok_or_else(|| {
                HttpError::new("http_request_failed", "A valid URL was not provided.")
            })?;
            let timeout = Duration::from_secs_f64(args.timeout.unwrap_or(5.0).max(0.1));
            let tcp = TcpStream::connect_timeout(&target_addr, timeout)
                .map_err(|e| HttpError::new("http_request_failed", format!("cURL error 7: {e}")))?;
            let _ = tcp.set_read_timeout(Some(timeout));
            let _ = tcp.set_write_timeout(Some(timeout));
            return send_over_tcp(
                ctx, tcp, url, &parsed, host, clean_host, port, is_tls, false, None, &proxy, args,
            );
        }
    }

    let addrs: Vec<SocketAddr> = (connect_host.as_str(), connect_port)
        .to_socket_addrs()
        .map_err(|e| HttpError::new("http_request_failed", format!("cURL error 6: {e}")))?
        .collect();
    if addrs.is_empty() {
        return Err(HttpError::new(
            "http_request_failed",
            "Could not resolve host.",
        ));
    }
    let target_addr = addrs[0];

    let timeout = Duration::from_secs_f64(args.timeout.unwrap_or(5.0).max(0.1));
    let tcp = TcpStream::connect_timeout(&target_addr, timeout)
        .map_err(|e| HttpError::new("http_request_failed", format!("cURL error 7: {e}")))?;
    let _ = tcp.set_read_timeout(Some(timeout));
    let _ = tcp.set_write_timeout(Some(timeout));
    send_over_tcp(
        ctx,
        tcp,
        url,
        &parsed,
        host,
        clean_host,
        port,
        is_tls,
        via_proxy,
        pinned_proxy_ip,
        &proxy,
        args,
    )
}

#[allow(clippy::too_many_arguments)]
fn send_over_tcp<C: HttpContext>(
    _ctx: &mut C,
    mut tcp: TcpStream,
    url: &str,
    parsed: &crate::validate::ParsedUrlParts,
    host: &str,
    clean_host: &str,
    port: u16,
    is_tls: bool,
    via_proxy: bool,
    pinned_proxy_ip: Option<IpAddr>,
    proxy: &WpHttpProxy,
    args: &RequestArgs,
) -> Result<HttpResponse, HttpError> {
    if is_tls && via_proxy {
        let connect_authority = match pinned_proxy_ip {
            Some(ip) => format_ip_port(ip, port),
            None => format_host_port(clean_host, port),
        };
        let mut connect_req =
            format!("CONNECT {connect_authority} HTTP/1.1\r\nHost: {connect_authority}\r\n");
        if proxy.use_authentication() {
            connect_req.push_str(&format!("{}\r\n", proxy.authentication_header()));
        }
        connect_req.push_str("\r\n");
        tcp.write_all(connect_req.as_bytes()).map_err(|e| {
            HttpError::new(
                "http_request_failed",
                format!("Proxy CONNECT write error: {e}"),
            )
        })?;
        let _ = tcp.flush();
        let status_line = read_proxy_connect_headers(&mut tcp)?;
        let (code, message) = parse_status_line(&status_line)?;
        if !(200..300).contains(&code) {
            return Err(HttpError::new(
                "http_request_failed",
                format!("Proxy CONNECT failed: {code} {message}"),
            ));
        }
    }

    let mut stream = if is_tls {
        let server_name = ServerName::try_from(clean_host.to_string()).map_err(|e| {
            HttpError::new(
                "http_request_failed",
                format!("Invalid TLS server name: {e}"),
            )
        })?;
        let conn = ClientConnection::new(tls_config(args.sslverify), server_name)
            .map_err(|e| HttpError::new("http_request_failed", format!("TLS error: {e}")))?;
        TransportStream::Tls(Box::new(StreamOwned::new(conn, tcp)))
    } else {
        TransportStream::Plain(tcp)
    };

    let origin_form = match (&parsed.path, &parsed.query) {
        (Some(p), Some(q)) if !p.is_empty() => {
            if p.starts_with('/') {
                format!("{p}?{q}")
            } else {
                format!("/{p}?{q}")
            }
        }
        (Some(p), None) if !p.is_empty() => {
            if p.starts_with('/') {
                p.clone()
            } else {
                format!("/{p}")
            }
        }
        (_, Some(q)) => format!("/?{q}"),
        _ => "/".to_string(),
    };
    let request_target = if via_proxy && !is_tls {
        match pinned_proxy_ip {
            Some(ip) => format!("http://{}{origin_form}", format_ip_port(ip, port)),
            None => url.to_string(),
        }
    } else {
        origin_form
    };
    let http_ver = if args.httpversion.as_deref() == Some("1.1") {
        "1.1"
    } else {
        "1.0"
    };
    let host_header = if parsed.port.is_some() || (via_proxy && !is_tls) {
        format!("{host}:{port}")
    } else {
        host.to_string()
    };

    let mut req_buf = String::new();
    req_buf.push_str(&format!(
        "{} {} HTTP/{}\r\n",
        args.method.to_ascii_uppercase(),
        request_target,
        http_ver
    ));

    let has_header = |target: &str| {
        args.headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(target))
    };

    if !has_header("host") {
        req_buf.push_str(&format!("Host: {host_header}\r\n"));
    }
    if via_proxy && !is_tls && proxy.use_authentication() && !has_header("proxy-authorization") {
        req_buf.push_str(&format!("{}\r\n", proxy.authentication_header()));
    }
    if !has_header("user-agent")
        && let Some(ref ua) = args.user_agent
        && !ua.is_empty()
    {
        req_buf.push_str(&format!("User-Agent: {ua}\r\n"));
    }
    if !has_header("connection") {
        req_buf.push_str("Connection: close\r\n");
    }
    if args.decompress && !has_header("accept-encoding") {
        req_buf.push_str("Accept-Encoding: deflate, gzip\r\n");
    }
    if !args.cookies.is_empty()
        && !has_header("cookie")
        && let Some(cookie_hdr) = build_cookie_header(&args.cookies, url)
    {
        validate_wire_value(WireFieldKind::HeaderValue, "Cookie header", &cookie_hdr)?;
        req_buf.push_str(&format!("Cookie: {cookie_hdr}\r\n"));
    }
    for (k, v) in &args.headers {
        req_buf.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(ref body) = args.body
        && !has_header("content-length")
    {
        req_buf.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req_buf.push_str("\r\n");

    let mut payload = req_buf.into_bytes();
    if let Some(ref body) = args.body {
        payload.extend_from_slice(body);
    }
    stream
        .write_all(&payload)
        .map_err(|e| HttpError::new("http_request_failed", format!("Write error: {e}")))?;
    let _ = stream.flush();

    if !args.blocking {
        return Ok(HttpResponse {
            headers: CaseInsensitiveHeaders::default(),
            body: Vec::new(),
            response: ResponseStatus {
                code: 0,
                message: String::new(),
            },
            cookies: Vec::new(),
            filename: None,
        });
    }

    // `timeout` bounds the whole response like CURLOPT_TIMEOUT, not each read:
    // the socket timeout alone lets a server that keeps trickling bytes hold
    // the caller indefinitely.
    let timeout = Duration::from_secs_f64(args.timeout.unwrap_or(5.0).max(0.1));
    let mut reader = BufReader::new(DeadlineReader {
        inner: stream,
        deadline: Instant::now() + timeout,
    });
    let status_line =
        read_line_limited(&mut reader, MAX_STATUS_LINE_BYTES, "status line")?.unwrap_or_default();
    let status_trimmed = status_line.trim_end_matches(['\r', '\n']);
    let (code, message) = parse_status_line(status_trimmed)?;

    let mut headers = CaseInsensitiveHeaders::default();
    let mut cookies = Vec::new();
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    let mut content_encoding: Option<String> = None;
    let mut header_count = 0usize;
    let mut header_bytes = 0usize;

    while let Some(line) = read_line_limited(&mut reader, MAX_HEADER_LINE_BYTES, "header line")? {
        header_bytes = header_bytes.saturating_add(line.len());
        if header_bytes > MAX_TOTAL_HEADER_BYTES {
            return Err(HttpError::new(
                "http_request_failed",
                "HTTP response headers exceeded maximum total size.",
            ));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_RESPONSE_HEADERS {
            return Err(HttpError::new(
                "http_request_failed",
                "HTTP response exceeded maximum header count.",
            ));
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            let name_lower = name.trim().to_ascii_lowercase();
            let val_trimmed = val.trim().to_string();
            match name_lower.as_str() {
                "content-length" => {
                    if let Ok(len) = val_trimmed.parse::<usize>() {
                        content_length = Some(len);
                    }
                }
                "transfer-encoding" => {
                    if val_trimmed.to_ascii_lowercase().contains("chunked") {
                        is_chunked = true;
                    }
                }
                "content-encoding" => {
                    content_encoding = Some(val_trimmed.to_ascii_lowercase());
                }
                "set-cookie" => {
                    if let Some(c) = WpHttpCookie::parse_set_cookie(&val_trimmed, url) {
                        cookies.push(c);
                    }
                }
                _ => {}
            }
            headers.insert(name_lower, val_trimmed);
        }
    }

    let no_body = args.method.eq_ignore_ascii_case("HEAD") || code == 204 || code == 304;
    let raw_body = if no_body {
        Vec::new()
    } else if is_chunked {
        read_chunked_body(&mut reader, args.limit_response_size)?
    } else if let Some(len) = content_length {
        read_exact_limited(&mut reader, len, args.limit_response_size)?
    } else {
        read_to_end_limited(&mut reader, args.limit_response_size)?
    };

    let body = if args.decompress && !raw_body.is_empty() {
        let decompress_cap = args
            .limit_response_size
            .unwrap_or(DEFAULT_MAX_RESPONSE_BYTES);
        match content_encoding.as_deref() {
            Some("gzip") => match decompress_limited(GzDecoder::new(&raw_body[..]), decompress_cap)
            {
                DecompressOutcome::Ok(out) => out,
                DecompressOutcome::ExceededLimit => {
                    return Err(HttpError::new(
                        "http_request_failed",
                        "Decompressed response body exceeds size limit.",
                    ));
                }
                DecompressOutcome::InvalidStream => raw_body,
            },
            Some("deflate") => {
                match decompress_limited(DeflateDecoder::new(&raw_body[..]), decompress_cap) {
                    DecompressOutcome::Ok(out) => out,
                    DecompressOutcome::ExceededLimit => {
                        return Err(HttpError::new(
                            "http_request_failed",
                            "Decompressed response body exceeds size limit.",
                        ));
                    }
                    DecompressOutcome::InvalidStream => raw_body,
                }
            }
            _ => raw_body,
        }
    } else {
        raw_body
    };

    let filename = if args.stream {
        if let Some(ref path) = args.filename {
            std::fs::write(path, &body).map_err(|e| {
                HttpError::new("http_request_failed", format!("Stream write error: {e}"))
            })?;
            Some(path.clone())
        } else {
            None
        }
    } else {
        None
    };

    Ok(HttpResponse {
        headers,
        body: if args.stream { Vec::new() } else { body },
        response: ResponseStatus { code, message },
        cookies,
        filename,
    })
}

/// Fails reads once `deadline` has passed, so a response is bounded as a whole
/// and not only between two reads.
struct DeadlineReader<R> {
    inner: R,
    deadline: Instant,
}

impl<R: Read> Read for DeadlineReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if Instant::now() >= self.deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Operation timed out",
            ));
        }
        self.inner.read(buf)
    }
}

fn parse_status_line(line: &str) -> Result<(u16, String), HttpError> {
    let mut parts = line.splitn(3, ' ');
    let proto = parts.next().unwrap_or("");
    if !proto.starts_with("HTTP/") {
        return Err(HttpError::new(
            "http_request_failed",
            format!("Invalid HTTP status line: {line}"),
        ));
    }
    let code_str = parts.next().unwrap_or("");
    let code = code_str.parse::<u16>().map_err(|_| {
        HttpError::new(
            "http_request_failed",
            format!("Invalid HTTP status code: {code_str}"),
        )
    })?;
    let message = parts.next().unwrap_or("").to_string();
    Ok((code, message))
}

enum DecompressOutcome {
    Ok(Vec<u8>),
    ExceededLimit,
    InvalidStream,
}

fn decompress_limited<R: Read>(decoder: R, max_bytes: usize) -> DecompressOutcome {
    let mut out = Vec::new();
    let mut limited = decoder.take(max_bytes.saturating_add(1) as u64);
    let mut chunk = [0u8; 8192];
    loop {
        match limited.read(&mut chunk) {
            Ok(0) => return DecompressOutcome::Ok(out),
            Ok(n) => {
                if out.len().saturating_add(n) > max_bytes {
                    return DecompressOutcome::ExceededLimit;
                }
                out.extend_from_slice(&chunk[..n]);
            }
            Err(_) => return DecompressOutcome::InvalidStream,
        }
    }
}

fn read_exact_limited<R: Read>(
    reader: &mut R,
    len: usize,
    limit: Option<usize>,
) -> Result<Vec<u8>, HttpError> {
    let max_allowed = limit.unwrap_or(DEFAULT_MAX_RESPONSE_BYTES);
    if limit.is_none() && len > max_allowed {
        return Err(HttpError::new(
            "http_request_failed",
            "Response Content-Length exceeds maximum allowed size.",
        ));
    }
    let to_read = len.min(max_allowed);
    let mut buf = Vec::with_capacity(to_read.min(MAX_PREALLOC_BYTES));
    let mut chunk = [0u8; 8192];
    while buf.len() < to_read {
        let remaining = to_read - buf.len();
        let step = remaining.min(chunk.len());
        let n = reader
            .read(&mut chunk[..step])
            .map_err(|e| HttpError::new("http_request_failed", format!("Read error: {e}")))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Ok(buf)
}

fn read_to_end_limited<R: Read>(
    reader: &mut R,
    limit: Option<usize>,
) -> Result<Vec<u8>, HttpError> {
    let max_allowed = limit.unwrap_or(DEFAULT_MAX_RESPONSE_BYTES);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = reader
            .read(&mut chunk)
            .map_err(|e| HttpError::new("http_request_failed", format!("Read error: {e}")))?;
        if n == 0 {
            break;
        }
        let remaining = max_allowed.saturating_sub(buf.len());
        if limit.is_some() {
            if remaining == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n.min(remaining)]);
            if buf.len() >= max_allowed {
                break;
            }
        } else {
            if n > remaining {
                return Err(HttpError::new(
                    "http_request_failed",
                    "Response body exceeds maximum allowed size.",
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
        }
    }
    Ok(buf)
}

fn read_chunked_body<R: BufRead>(
    reader: &mut R,
    limit: Option<usize>,
) -> Result<Vec<u8>, HttpError> {
    let max_allowed = limit.unwrap_or(DEFAULT_MAX_RESPONSE_BYTES);
    let mut out = Vec::new();
    let mut scratch = [0u8; 8192];
    while let Some(size_line) = read_line_limited(reader, MAX_CHUNK_LINE_BYTES, "chunk header")? {
        let hex = size_line.trim().split(';').next().unwrap_or("").trim();
        let mut chunk_rem = u64::from_str_radix(hex, 16).map_err(|_| {
            HttpError::new("http_request_failed", format!("Invalid chunk size: {hex}"))
        })?;
        if chunk_rem == 0 {
            break;
        }
        while chunk_rem > 0 {
            let to_read =
                usize::try_from(chunk_rem.min(scratch.len() as u64)).unwrap_or(scratch.len());
            let n = reader.read(&mut scratch[..to_read]).map_err(|e| {
                HttpError::new("http_request_failed", format!("Chunk read error: {e}"))
            })?;
            if n == 0 {
                return Err(HttpError::new(
                    "http_request_failed",
                    "Unexpected EOF in chunked response body.",
                ));
            }
            chunk_rem -= n as u64;
            let remaining = max_allowed.saturating_sub(out.len());
            if limit.is_some() {
                out.extend_from_slice(&scratch[..n.min(remaining)]);
                if out.len() >= max_allowed {
                    return Ok(out);
                }
            } else {
                if n > remaining {
                    return Err(HttpError::new(
                        "http_request_failed",
                        "Response body exceeds maximum allowed size.",
                    ));
                }
                out.extend_from_slice(&scratch[..n]);
            }
        }
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
    }
    Ok(out)
}

fn read_proxy_connect_headers(tcp: &mut TcpStream) -> Result<String, HttpError> {
    let mut header_bytes = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = tcp.read(&mut byte).map_err(|e| {
            HttpError::new(
                "http_request_failed",
                format!("Proxy CONNECT read error: {e}"),
            )
        })?;
        if n == 0 {
            break;
        }
        header_bytes.push(byte[0]);
        if header_bytes.ends_with(b"\r\n\r\n") || header_bytes.ends_with(b"\n\n") {
            break;
        }
        if header_bytes.len() > 64 * 1024 {
            return Err(HttpError::new(
                "http_request_failed",
                "Proxy CONNECT response headers too large.",
            ));
        }
    }
    let text = String::from_utf8_lossy(&header_bytes);
    Ok(text.lines().next().unwrap_or("").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn read_line_limited_rejects_oversized_lines() {
        let oversized = vec![b'A'; 128];
        let mut reader = BufReader::new(Cursor::new(oversized));
        let err = read_line_limited(&mut reader, 64, "header line").unwrap_err();
        assert!(err.message.contains("exceeded maximum line length"));
    }

    #[test]
    fn header_name_validation_rejects_spaces_and_ctls() {
        assert!(validate_header_name("X-Custom-Header").is_ok());
        assert!(validate_header_name("Bad Header").is_err());
        assert!(validate_header_name("Bad:Header").is_err());
        assert!(validate_header_name("Bad\r\nHeader").is_err());
        assert!(validate_header_name("").is_err());
    }

    #[test]
    fn wire_request_inputs_reject_spaces_tabs_crlf_and_nul_in_targets() {
        let proxy = WpHttpProxy::from_config(crate::HttpConfig::default());
        let args = RequestArgs::default();

        for bad_path in ["/ok HTTP/1.1", "/ok\tbad", "/ok\r\nInjected: 1", "/ok\0nul"] {
            let parsed = crate::validate::ParsedUrlParts {
                scheme: Some("http".into()),
                host: Some("example.com".into()),
                path: Some(bad_path.into()),
                ..Default::default()
            };
            assert!(
                validate_request_wire_inputs(
                    "http://example.com/ok",
                    &parsed,
                    "example.com",
                    false,
                    false,
                    &proxy,
                    &args,
                )
                .is_err(),
                "expected path {bad_path:?} to be rejected"
            );
        }

        for bad_query in ["a=1 HTTP/1.1", "a=1\tb=2", "a=1\r\nX: 1", "a=1\0"] {
            let parsed = crate::validate::ParsedUrlParts {
                scheme: Some("http".into()),
                host: Some("example.com".into()),
                path: Some("/".into()),
                query: Some(bad_query.into()),
                ..Default::default()
            };
            assert!(
                validate_request_wire_inputs(
                    "http://example.com/",
                    &parsed,
                    "example.com",
                    false,
                    false,
                    &proxy,
                    &args,
                )
                .is_err(),
                "expected query {bad_query:?} to be rejected"
            );
        }

        // Plaintext proxy request target rejects spaces and tabs too.
        let parsed = crate::validate::ParsedUrlParts {
            scheme: Some("http".into()),
            host: Some("example.com".into()),
            path: Some("/ok".into()),
            ..Default::default()
        };
        assert!(
            validate_request_wire_inputs(
                "http://example.com/ok HTTP/1.1",
                &parsed,
                "example.com",
                false,
                true,
                &proxy,
                &args,
            )
            .is_err()
        );
    }

    #[test]
    fn safe_proxy_mode_pins_resolved_ip_instead_of_raw_hostname() {
        use std::net::TcpListener;
        use std::path::PathBuf;
        use std::thread;
        use wprs_hooks::{HookContext, Hooks, Registry};

        struct MockCtx {
            hooks: Hooks<Self>,
            cfg: crate::HttpConfig,
        }
        impl HookContext for MockCtx {
            fn hooks(&mut self) -> &mut Hooks<Self> {
                &mut self.hooks
            }
        }
        impl HttpContext for MockCtx {
            fn home_url(&mut self) -> String {
                "http://mysite.test".into()
            }
            fn site_url(&mut self) -> String {
                "http://mysite.test".into()
            }
            fn wp_version(&self) -> &str {
                "7.1.4"
            }
            fn http_config(&self) -> crate::HttpConfig {
                self.cfg.clone()
            }
            fn temp_dir(&self) -> PathBuf {
                std::env::temp_dir()
            }
        }

        // Allow loopback target via http_request_host_is_external so the test runs offline
        // without real DNS, using "localhost" (which resolves to 127.0.0.1 / ::1) while
        // routing through the mock proxy via pre_http_send_through_proxy = true.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut lines = Vec::new();
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).unwrap();
                if n == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                lines.push(line.trim_end_matches(['\r', '\n']).to_string());
            }
            let body = lines.join("\n");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
        });

        let mut registry = Registry::default();
        registry.add(
            "pre_http_send_through_proxy",
            "test_proxy",
            10,
            wprs_hooks::Callback {
                function: Arc::new(|_ctx: &mut MockCtx, _args| wprs_php::Value::Bool(true)),
                accepted_args: 3,
            },
        );
        registry.add(
            "http_request_host_is_external",
            "test_external",
            10,
            wprs_hooks::Callback {
                function: Arc::new(|_ctx: &mut MockCtx, _args| wprs_php::Value::Bool(true)),
                accepted_args: 3,
            },
        );
        let hooks = Hooks::new(Arc::new(registry));
        let mut ctx = MockCtx {
            hooks,
            cfg: crate::HttpConfig {
                proxy_host: Some("127.0.0.1".into()),
                proxy_port: Some(proxy_port),
                ..Default::default()
            },
        };
        let args = RequestArgs {
            reject_unsafe_urls: Some(true),
            ..Default::default()
        };
        let resp = send_single_request(&mut ctx, "http://localhost:8080/hello?x=1", &args)
            .expect("pinned safe proxy request should succeed");
        handle.join().unwrap();

        let captured = String::from_utf8_lossy(&resp.body);
        let first_line = captured.lines().next().unwrap_or("");
        // Must pin literal IP (127.0.0.1 or [::1]), NEVER raw hostname "localhost" in request-target.
        assert!(
            !first_line.contains("localhost"),
            "proxy request target must not forward unpinned hostname: {first_line}"
        );
        assert!(
            first_line.contains("127.0.0.1:8080/hello?x=1")
                || first_line.contains("[::1]:8080/hello?x=1"),
            "expected pinned IP authority in request line, got: {first_line}"
        );
        assert!(
            captured
                .lines()
                .any(|l| l.eq_ignore_ascii_case("Host: localhost:8080")),
            "Host header should still preserve original hostname: {captured}"
        );
    }

    #[test]
    fn chunk_size_is_not_allocated_up_front() {
        let mut reader = Cursor::new(b"10000000000\r\nabcdefgh".to_vec());
        assert_eq!(read_chunked_body(&mut reader, Some(4)).unwrap(), b"abcd");
        let mut reader = Cursor::new(b"10000000000\r\nabcdefgh".to_vec());
        assert!(read_chunked_body(&mut reader, None).is_err());
    }

    #[test]
    fn reads_fail_after_the_deadline() {
        let mut reader = DeadlineReader {
            inner: Cursor::new(b"data".to_vec()),
            deadline: Instant::now(),
        };
        let mut buf = [0u8; 4];
        assert_eq!(
            reader.read(&mut buf).unwrap_err().kind(),
            std::io::ErrorKind::TimedOut
        );
    }
}
