//! Synchronous HTTP/1.0, HTTP/1.1, and HTTPS (`rustls`) transport for `WP_Http`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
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

    let (connect_host, connect_port) = if via_proxy {
        (
            proxy.host().trim_matches(['[', ']']).to_string(),
            proxy.port(),
        )
    } else {
        (clean_host.to_string(), port)
    };

    if args.reject_unsafe_urls.unwrap_or(false) && !via_proxy {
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
            ctx, tcp, url, &parsed, host, clean_host, port, is_tls, false, &proxy, args,
        );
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
        ctx, tcp, url, &parsed, host, clean_host, port, is_tls, via_proxy, &proxy, args,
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
    proxy: &WpHttpProxy,
    args: &RequestArgs,
) -> Result<HttpResponse, HttpError> {
    if is_tls && via_proxy {
        let mut connect_req =
            format!("CONNECT {clean_host}:{port} HTTP/1.1\r\nHost: {clean_host}:{port}\r\n");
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

    let request_target = if via_proxy && !is_tls {
        url.to_string()
    } else {
        match (&parsed.path, &parsed.query) {
            (Some(p), Some(q)) if !p.is_empty() => format!("{p}?{q}"),
            (Some(p), None) if !p.is_empty() => p.clone(),
            (_, Some(q)) => format!("/?{q}"),
            _ => "/".to_string(),
        }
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
    let status_line = read_header_line(&mut reader)?;
    let mut header_bytes = status_line.len();
    let status_trimmed = status_line.trim_end_matches(['\r', '\n']);
    let (code, message) = parse_status_line(status_trimmed)?;

    let mut headers = CaseInsensitiveHeaders::default();
    let mut cookies = Vec::new();
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    let mut content_encoding: Option<String> = None;

    loop {
        let line = read_header_line(&mut reader)?;
        if line.is_empty() {
            break;
        }
        header_bytes += line.len();
        if header_bytes > MAX_HEADER_BYTES {
            return Err(HttpError::new(
                "http_request_failed",
                "Response headers too large.",
            ));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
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
        match content_encoding.as_deref() {
            Some("gzip") => {
                inflate(GzDecoder::new(&raw_body[..]), args.limit_response_size).unwrap_or(raw_body)
            }
            Some("deflate") => {
                inflate(DeflateDecoder::new(&raw_body[..]), args.limit_response_size)
                    .unwrap_or(raw_body)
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

/// Longest status, header or chunk-size line accepted from a server.
const MAX_HEADER_LINE: usize = 64 * 1024;
/// Most header bytes accepted in one response.
const MAX_HEADER_BYTES: usize = 256 * 1024;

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

/// One line including its terminator (empty at EOF), refusing a line longer
/// than `MAX_HEADER_LINE` instead of buffering it.
fn read_header_line<R: BufRead>(reader: &mut R) -> Result<String, HttpError> {
    let mut line = String::new();
    reader
        .by_ref()
        .take(MAX_HEADER_LINE as u64)
        .read_line(&mut line)
        .map_err(|e| HttpError::new("http_request_failed", format!("Read error: {e}")))?;
    if line.len() >= MAX_HEADER_LINE && !line.ends_with('\n') {
        return Err(HttpError::new(
            "http_request_failed",
            "Response header line too large.",
        ));
    }
    Ok(line)
}

/// Decompress a body, keeping at most `limit` bytes of output when the caller
/// set a response size limit. `None` when the data does not decode.
fn inflate<R: Read>(decoder: R, limit: Option<usize>) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    decoder
        .take(limit.map_or(u64::MAX, |max| max as u64))
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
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

fn read_exact_limited<R: Read>(
    reader: &mut R,
    len: usize,
    limit: Option<usize>,
) -> Result<Vec<u8>, HttpError> {
    let to_read = limit.map_or(len, |m| m.min(len));
    // Content-Length is the server's claim: grow with the bytes received
    // instead of allocating the declared length up front.
    let mut buf = Vec::new();
    reader
        .take(to_read as u64)
        .read_to_end(&mut buf)
        .map_err(|e| HttpError::new("http_request_failed", format!("Read error: {e}")))?;
    Ok(buf)
}

fn read_to_end_limited<R: Read>(
    reader: &mut R,
    limit: Option<usize>,
) -> Result<Vec<u8>, HttpError> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = reader
            .read(&mut chunk)
            .map_err(|e| HttpError::new("http_request_failed", format!("Read error: {e}")))?;
        if n == 0 {
            break;
        }
        if let Some(max) = limit {
            let remaining = max.saturating_sub(buf.len());
            if remaining == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n.min(remaining)]);
            if buf.len() >= max {
                break;
            }
        } else {
            buf.extend_from_slice(&chunk[..n]);
        }
    }
    Ok(buf)
}

fn read_chunked_body<R: BufRead>(
    reader: &mut R,
    limit: Option<usize>,
) -> Result<Vec<u8>, HttpError> {
    let mut out = Vec::new();
    loop {
        let size_line = read_header_line(reader)?;
        if size_line.is_empty() {
            break;
        }
        let hex = size_line.trim().split(';').next().unwrap_or("").trim();
        let chunk_len = u64::from_str_radix(hex, 16).map_err(|_| {
            HttpError::new("http_request_failed", format!("Invalid chunk size: {hex}"))
        })?;
        if chunk_len == 0 {
            break;
        }
        // The chunk size is the server's claim: copy what arrives, keeping at
        // most the caller's limit, instead of allocating the declared size.
        let mut chunk = reader.by_ref().take(chunk_len);
        let mut block = [0u8; 8192];
        while chunk.limit() > 0 {
            let n = chunk.read(&mut block).map_err(|e| {
                HttpError::new("http_request_failed", format!("Chunk read error: {e}"))
            })?;
            if n == 0 {
                return Err(HttpError::new(
                    "http_request_failed",
                    "Chunk read error: failed to fill whole buffer",
                ));
            }
            let keep = limit.map_or(n, |max| n.min(max.saturating_sub(out.len())));
            out.extend_from_slice(&block[..keep]);
            if limit.is_some_and(|max| out.len() >= max) {
                return Ok(out);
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
    fn chunk_size_is_not_allocated_up_front() {
        // A declared 1 TiB chunk with a short body: the declared size must not
        // be allocated, and the caller's limit still applies.
        let mut reader = Cursor::new(b"10000000000\r\nabcdefgh".to_vec());
        assert_eq!(read_chunked_body(&mut reader, Some(4)).unwrap(), b"abcd");
        let mut reader = Cursor::new(b"10000000000\r\nabcdefgh".to_vec());
        assert!(read_chunked_body(&mut reader, None).is_err());
    }

    #[test]
    fn chunked_bodies_still_decode() {
        let mut reader = Cursor::new(b"4\r\nWiki\r\n5;x=y\r\npedia\r\n0\r\n\r\n".to_vec());
        assert_eq!(read_chunked_body(&mut reader, None).unwrap(), b"Wikipedia");
        let mut reader = Cursor::new(b"4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n".to_vec());
        assert_eq!(read_chunked_body(&mut reader, Some(6)).unwrap(), b"Wikipe");
    }

    #[test]
    fn content_length_is_not_allocated_up_front() {
        let mut reader = Cursor::new(b"short".to_vec());
        assert_eq!(
            read_exact_limited(&mut reader, usize::MAX / 2, None).unwrap(),
            b"short"
        );
        let mut reader = Cursor::new(b"0123456789".to_vec());
        assert_eq!(read_exact_limited(&mut reader, 8, Some(3)).unwrap(), b"012");
    }

    #[test]
    fn overlong_header_lines_are_refused() {
        let mut reader = Cursor::new(b"X-A: b\r\nrest".to_vec());
        assert_eq!(read_header_line(&mut reader).unwrap(), "X-A: b\r\n");
        let mut reader = Cursor::new(vec![b'a'; MAX_HEADER_LINE + 1]);
        assert!(read_header_line(&mut reader).is_err());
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

    #[test]
    fn decompressed_output_honours_the_response_limit() {
        use flate2::{Compression, write::GzEncoder};
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&vec![0u8; 1 << 20]).unwrap();
        let packed = encoder.finish().unwrap();
        assert_eq!(
            inflate(GzDecoder::new(&packed[..]), Some(1000))
                .unwrap()
                .len(),
            1000
        );
        assert_eq!(
            inflate(GzDecoder::new(&packed[..]), None).unwrap().len(),
            1 << 20
        );
        assert!(inflate(GzDecoder::new(&b"not gzip"[..]), None).is_none());
    }
}
