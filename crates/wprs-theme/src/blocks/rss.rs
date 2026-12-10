//! Server-side rendering of `core/rss` (`wp-includes/blocks/rss.php`).
//!
//! Covers:
//! - Empty `feedURL` and homepage-loop notices.
//! - External hosts: blocked under `WP_HTTP_BLOCK_EXTERNAL`, otherwise not
//!   fetched; both render the block's "RSS Error" notice.
//! - Same-host loopback feeds (RSS 2.0, Atom 1.0, RSS 1.0/RDF) fetched via
//!   loopback HTTP and parsed with SimplePie-compatible item extraction,
//!   formatting, date conversion (`date_i18n`), author byline, excerpt
//!   trimming (`wp_trim_words`), layout classes and block wrapper attributes.

use crate::blocks::{Renderer, attribute, escape_html, wrapper_attributes};
use crate::{ThemeContext, ThemeError};
use chrono::{DateTime, NaiveDateTime};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;
use wprs_blocks::Block;
use wprs_feeds::content;
use wprs_php::Value;

fn unsupported<T>(part: &str) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

pub(crate) fn renderers<C: ThemeContext>() -> Vec<Renderer<C>> {
    vec![Renderer::new(b"core/rss", render)]
}

#[derive(Debug, Clone, Default)]
struct FeedItem {
    title: String,
    link: String,
    timestamp: Option<i64>,
    author: String,
    description: String,
}

#[derive(Debug, Clone)]
struct ParsedUrl {
    scheme: String,
    host: String,
    port: Option<u16>,
    path_and_query: String,
    normalised: String,
}

/// `render_block_core_rss( $attributes )` in `wp-includes/blocks/rss.php`.
pub(crate) fn render<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    _inner: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let raw_url = match attribute(block, &["feedURL"]) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return unsupported("non-string RSS feed URL"),
    };
    let untrailed = wprs_feeds::permalinks::untrailingslashit(raw_url.clone());
    let site = crate::page::site_url(ctx, "")?;
    let home = content::home_url(ctx, b"")?;
    if untrailed == site || untrailed == home {
        return Ok("<div class=\"components-placeholder\"><div class=\"notice notice-error\">Adding an RSS feed to this site\u{2019}s homepage is not supported, as it could lead to a loop that slows down your site. Try using another block, like the <strong>Latest Posts</strong> block, to list posts from the site.</div></div>".as_bytes().to_vec());
    }
    if raw_url.is_empty() {
        if ctx.hooks().has("wp_feed_options", None, None).to_bool() {
            return unsupported("wp_feed_options callbacks");
        }
        return empty_feed_notice(ctx);
    }

    let items = match fetch_feed_items(ctx, &raw_url)? {
        FetchOutcome::Error(msg) => {
            let escaped = escape_html(ctx, msg.as_bytes())?;
            let rss_err = wprs_feeds::i18n::translate(ctx, "RSS Error:")?;
            return Ok([
                b"<div class=\"components-placeholder\"><div class=\"notice notice-error\"><strong>".as_slice(),
                rss_err.as_bytes(),
                b"</strong> ",
                &escaped,
                b"</div></div>",
            ]
            .concat());
        }
        FetchOutcome::Items(items) => items,
    };

    if items.is_empty() {
        return empty_feed_notice(ctx);
    }

    let items_to_show = match attribute(block, &["itemsToShow"]) {
        None | Some(Value::Null) => 5_i64,
        Some(v) => v.to_int(),
    };
    let slice: &[FeedItem] = if items_to_show == 0 {
        &items
    } else if items_to_show > 0 {
        let n = (items_to_show as usize).min(items.len());
        &items[..n]
    } else {
        // PHP array_slice($items, 0, negative_length)
        let keep = items
            .len()
            .saturating_sub(items_to_show.unsigned_abs() as usize);
        &items[..keep]
    };

    let open_in_new_tab = attribute(block, &["openInNewTab"]).is_some_and(Value::to_bool);
    let rel = match attribute(block, &["rel"]) {
        Some(v) if v.to_bool() => {
            let s = value_to_bytes(v);
            trim_php_ascii(&s).to_vec()
        }
        _ => Vec::new(),
    };

    let mut link_attributes = Vec::new();
    if open_in_new_tab {
        link_attributes.extend_from_slice(b" target=\"_blank\"");
    }
    if !rel.is_empty() {
        link_attributes.extend_from_slice(b" rel=\"");
        link_attributes.extend_from_slice(&content::esc_attr(ctx, &rel)?);
        link_attributes.push(b'"');
    }

    let display_date = attribute(block, &["displayDate"]).is_some_and(Value::to_bool);
    let display_author = attribute(block, &["displayAuthor"]).is_some_and(Value::to_bool);
    let display_excerpt = attribute(block, &["displayExcerpt"]).is_some_and(Value::to_bool);
    let excerpt_length = match attribute(block, &["excerptLength"]) {
        None | Some(Value::Null) => 55_i64,
        Some(v) => v.to_int(),
    };

    let mut list_items = Vec::new();
    for item in slice {
        let decoded_title = html_entity_decode_quotes(item.title.as_bytes());
        let stripped_title = wprs_php::tags::strip_tags(&decoded_title);
        let trimmed_title = trim_php_ascii(&stripped_title);
        let mut title = escape_html(ctx, trimmed_title)?;
        if title.is_empty() || title == b"0" {
            title = b"(no title)".to_vec();
        }

        let link = content::esc_url(ctx, item.link.as_bytes())?;
        let title_inner = if !link.is_empty() {
            [
                b"<a href='".as_slice(),
                &link,
                b"'",
                &link_attributes,
                b">",
                &title,
                b"</a>",
            ]
            .concat()
        } else {
            title
        };
        let title_markup = [
            b"<div class='wp-block-rss__item-title'>".as_slice(),
            &title_inner,
            b"</div>",
        ]
        .concat();

        let mut date_markup = Vec::new();
        if display_date
            && let Some(ts) = item.timestamp
            && ts != 0
        {
            let gmt_offset = gmt_offset_hours(ctx)?;
            let ts_with_offset = ts + (gmt_offset * 3600.0) as i64;
            let iso = format_date_i18n(ctx, "c", ts_with_offset)?;
            let fmt = crate::date::date_format(ctx)?;
            let human = format_date_i18n(ctx, &fmt, ts_with_offset)?;
            date_markup.extend_from_slice(b"<time datetime=\"");
            date_markup.extend_from_slice(&content::esc_attr(ctx, iso.as_bytes())?);
            date_markup.extend_from_slice(b"\" class=\"wp-block-rss__item-publish-date\">");
            date_markup.extend_from_slice(&escape_html(ctx, human.as_bytes())?);
            date_markup.extend_from_slice(b"</time> ");
        }

        let mut author_markup = Vec::new();
        if display_author && !item.author.is_empty() && item.author != "0" {
            let stripped = wprs_php::tags::strip_tags(item.author.as_bytes());
            let escaped = escape_html(ctx, &stripped)?;
            author_markup.extend_from_slice(b"<span class=\"wp-block-rss__item-author\">by ");
            author_markup.extend_from_slice(&escaped);
            author_markup.extend_from_slice(b"</span>");
        }

        let mut excerpt_markup = Vec::new();
        if display_excerpt && !item.description.is_empty() && item.description != "0" {
            let decoded = html_entity_decode_quotes(item.description.as_bytes());
            let trimmed = wprs_formatting::chars::wp_trim_words(
                ctx,
                &decoded,
                excerpt_length,
                Some(b" [&hellip;]"),
            )
            .map_err(|e| ThemeError::Unsupported(format!("wp_trim_words: {e:?}")))?;
            let mut excerpt = content::esc_attr(ctx, &trimmed)?;
            if excerpt.ends_with(b"[...]") {
                let keep = excerpt.len() - 5;
                excerpt.truncate(keep);
                excerpt.extend_from_slice(b"[&hellip;]");
            }
            let escaped = escape_html(ctx, &excerpt)?;
            excerpt_markup.extend_from_slice(b"<div class=\"wp-block-rss__item-excerpt\">");
            excerpt_markup.extend_from_slice(&escaped);
            excerpt_markup.extend_from_slice(b"</div>");
        }

        list_items.extend_from_slice(b"<li class='wp-block-rss__item'>");
        list_items.extend_from_slice(&title_markup);
        list_items.extend_from_slice(&date_markup);
        list_items.extend_from_slice(&author_markup);
        list_items.extend_from_slice(&excerpt_markup);
        list_items.extend_from_slice(b"</li>");
    }

    let block_layout = match attribute(block, &["blockLayout"]) {
        None | Some(Value::Null) => b"list".to_vec(),
        Some(v) => value_to_bytes(v),
    };
    let columns = match attribute(block, &["columns"]) {
        None | Some(Value::Null) => Some(b"2".to_vec()),
        Some(v) => Some(value_to_bytes(v)),
    };

    let mut classnames: Vec<Vec<u8>> = Vec::new();
    if block_layout == b"grid" {
        classnames.push(b"is-grid".to_vec());
        if let Some(cols) = columns {
            let mut c = b"columns-".to_vec();
            c.extend_from_slice(&cols);
            classnames.push(c);
        }
    }
    if display_date {
        classnames.push(b"has-dates".to_vec());
    }
    if display_author {
        classnames.push(b"has-authors".to_vec());
    }
    if display_excerpt {
        classnames.push(b"has-excerpts".to_vec());
    }

    let extra_class = classnames.join(&b' ');
    let attrs = wrapper_attributes(ctx, block, &extra_class, b"", None)?;
    Ok([b"<ul ".as_slice(), &attrs, b">", &list_items, b"</ul>"].concat())
}

fn value_to_bytes(v: &Value) -> Vec<u8> {
    match v {
        Value::String(s) => s.clone(),
        Value::Int(n) => n.to_string().into_bytes(),
        Value::Float(n) => n.to_string().into_bytes(),
        Value::Bool(true) => b"1".to_vec(),
        Value::Bool(false) | Value::Null | Value::Array(_) | Value::Object { .. } => Vec::new(),
    }
}

fn empty_feed_notice<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let msg = wprs_feeds::i18n::translate(
        ctx,
        "An error has occurred, which probably means the feed is down. Try again later.",
    )?;
    Ok(format!(
        "<div class=\"components-placeholder\"><div class=\"notice notice-error\">{msg}</div></div>"
    )
    .into_bytes())
}

enum FetchOutcome {
    Error(String),
    Items(Vec<FeedItem>),
}

fn fetch_feed_items<C: ThemeContext>(ctx: &mut C, url: &[u8]) -> Result<FetchOutcome, ThemeError> {
    let parsed = parse_and_normalise_url(url)?;

    for hook in [
        "wp_feed_options",
        "wp_feed_cache_transient_lifetime",
        "pre_http_request",
        "http_request_args",
        "block_local_requests",
        "http_request_host_is_external",
        "http_api_debug",
        "http_allowed_safe_ports",
    ] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return unsupported("fetch_feed or WP_Http callbacks");
        }
    }

    let hash = wprs_php::functions::md5_hex(parsed.normalised.as_bytes());
    let prefix = ctx.table_prefix();
    let cached = ctx.query_column(&format!(
        "SELECT COUNT(*) FROM {prefix}options WHERE option_name = '_site_transient_feed_{hash}'"
    ))?;
    if cached
        .first()
        .is_some_and(|n| Value::String(n.clone()).to_int() != 0)
    {
        return unsupported("RSS block feeds with a SimplePie cache");
    }

    let home = content::home_url(ctx, b"")?;
    let home_parsed = parse_host_port(&String::from_utf8_lossy(&home));
    let same_host = home_parsed.as_ref().is_some_and(|(h, _)| h == &parsed.host);

    if !same_host {
        if !ctx.block_external_http() {
            // wprs doesn't fetch feeds from other hosts. Show the failure
            // inside the block, as render_block_core_rss() does for any
            // fetch_feed() error, instead of failing the whole page.
            return Ok(FetchOutcome::Error(format!(
                "This site does not fetch feeds from other hosts: {}.",
                parsed.normalised
            )));
        }
        let blocked_tpl = wprs_feeds::i18n::translate(
            ctx,
            "User has blocked requests through HTTP to the URL: %s.",
        )?;
        let blocked = wprs_feeds::i18n::sprintf_str(&blocked_tpl, &[&parsed.normalised]);
        return Ok(FetchOutcome::Error(format!("WP HTTP Error: {blocked}")));
    }

    // Same-host loopback request: validate port like wp_http_validate_url().
    let home_port = home_parsed.and_then(|(_, p)| p);
    if !is_safe_same_host_port(parsed.port, home_port) {
        return Ok(FetchOutcome::Error(
            "WP HTTP Error: A valid URL was not provided.".into(),
        ));
    }
    if parsed.scheme != "http" {
        return unsupported("HTTPS loopback RSS feeds");
    }

    let body = match fetch_loopback_http(&parsed, home_port) {
        Ok(b) => b,
        Err(msg) => return Ok(FetchOutcome::Error(msg)),
    };

    match parse_feed_xml(&body) {
        Some(mut items) => {
            // SimplePie sorts items by date descending when all items have dates,
            // preserving input order for ties.
            if items.iter().all(|i| i.timestamp.is_some()) {
                items.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
            }
            Ok(FetchOutcome::Items(items))
        }
        None => Ok(FetchOutcome::Error(format!(
            "A feed could not be found at `{}`. This does not appear to be a valid RSS or Atom feed.",
            parsed.normalised
        ))),
    }
}

fn is_safe_same_host_port(port: Option<u16>, home_port: Option<u16>) -> bool {
    match port {
        None => true,
        Some(80 | 443 | 8080) => true,
        Some(p) => home_port == Some(p),
    }
}

fn parse_host_port(url: &str) -> Option<(String, Option<u16>)> {
    let rest = url.split("://").nth(1)?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if let Some(bracketed) = host_port.strip_prefix('[') {
        let (host, after) = bracketed.split_once(']')?;
        let port = after.strip_prefix(':').and_then(|p| p.parse().ok());
        return Some((format!("[{}]", host.to_ascii_lowercase()), port));
    }
    if let Some((host, port_str)) = host_port.rsplit_once(':')
        && let Ok(port) = port_str.parse::<u16>()
    {
        return Some((host.to_ascii_lowercase(), Some(port)));
    }
    Some((host_port.to_ascii_lowercase(), None))
}

fn parse_and_normalise_url(url: &[u8]) -> Result<ParsedUrl, ThemeError> {
    let Ok(text) = std::str::from_utf8(url) else {
        return unsupported("non-UTF-8 RSS feed URL");
    };
    let (scheme, rest) = if let Some(r) = text.strip_prefix("https://") {
        ("https", r)
    } else if let Some(r) = text.strip_prefix("http://") {
        ("http", r)
    } else {
        return unsupported("RSS feed URLs SimplePie would normalise");
    };
    if text
        .bytes()
        .any(|c| c <= b' ' || b"\"'<>\\`{}|^".contains(&c) || c >= 0x7f)
    {
        return unsupported("RSS feed URLs SimplePie would normalise");
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let path_and_more = &rest[authority.len()..];
    let path_end = path_and_more
        .find(['?', '#'])
        .unwrap_or(path_and_more.len());
    if authority.contains('@')
        || authority.bytes().any(|c| c.is_ascii_uppercase())
        || text.contains('%')
        || path_and_more[..path_end]
            .split('/')
            .any(|seg| seg == "." || seg == "..")
    {
        return unsupported("RSS feed URLs SimplePie would normalise");
    }

    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let Ok(port_num) = p.parse::<u16>() else {
            return unsupported("RSS feed URLs SimplePie would normalise");
        };
        let default_port = if scheme == "https" { 443 } else { 80 };
        if port_num == default_port {
            (h.to_owned(), None)
        } else {
            (h.to_owned(), Some(port_num))
        }
    } else {
        (authority.to_owned(), None)
    };
    if host.is_empty() {
        return unsupported("RSS feed URLs without host");
    }

    let path_without_frag = path_and_more.split('#').next().unwrap_or(path_and_more);
    let path_and_query = if path_end == 0 {
        format!("/{path_without_frag}")
    } else {
        path_without_frag.to_owned()
    };

    let authority_norm = match port {
        Some(p) => format!("{host}:{p}"),
        None => host.clone(),
    };
    let normalised = if path_end == 0 {
        format!("{scheme}://{authority_norm}/{path_and_more}")
    } else {
        format!("{scheme}://{authority_norm}{path_and_more}")
    };

    Ok(ParsedUrl {
        scheme: scheme.to_owned(),
        host,
        port,
        path_and_query,
        normalised,
    })
}

/// Upper bound for loopback RSS HTTP responses (4 MiB) to prevent unbounded
/// memory allocation on large same-host responses.
const MAX_RSS_BYTES: u64 = 4 * 1024 * 1024;

fn fetch_loopback_http(initial: &ParsedUrl, home_port: Option<u16>) -> Result<Vec<u8>, String> {
    let mut current = initial.clone();
    for _ in 0..=5 {
        let port = current.port.unwrap_or(80);
        let addr_str = format!("{}:{port}", current.host);
        let addr: SocketAddr = addr_str
            .to_socket_addrs()
            .ok()
            .and_then(|mut it| it.next())
            .ok_or_else(|| format!("WP HTTP Error: Could not resolve host: {}", current.host))?;

        let timeout = Duration::from_secs(5);
        let mut stream = TcpStream::connect_timeout(&addr, timeout)
            .map_err(|e| format!("WP HTTP Error: {e}"))?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));

        let host_header = match current.port {
            Some(p) => format!("{}:{p}", current.host),
            None => current.host.clone(),
        };
        let req = format!(
            "GET {} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: SimplePie/1.9.0\r\nAccept: application/atom+xml, application/rss+xml, application/xml, text/xml, */*;q=0.1\r\nConnection: close\r\n\r\n",
            current.path_and_query
        );
        stream
            .write_all(req.as_bytes())
            .map_err(|e| format!("WP HTTP Error: {e}"))?;

        let mut raw = Vec::new();
        (&mut stream)
            .take(MAX_RSS_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(|e| format!("WP HTTP Error: {e}"))?;
        if raw.len() as u64 > MAX_RSS_BYTES {
            return Err("WP HTTP Error: Response exceeds maximum allowed size".into());
        }

        let Some(split) = find_header_end(&raw) else {
            return Err("WP HTTP Error: Invalid HTTP response".into());
        };
        let header_text = String::from_utf8_lossy(&raw[..split]);
        let mut lines = header_text.lines();
        let status_line = lines.next().unwrap_or_default();
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        let mut location: Option<String> = None;
        let mut chunked = false;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let k_low = k.trim().to_ascii_lowercase();
                let v_trim = v.trim();
                if k_low == "location" {
                    location = Some(v_trim.to_owned());
                } else if k_low == "transfer-encoding"
                    && v_trim.to_ascii_lowercase().contains("chunked")
                {
                    chunked = true;
                }
            }
        }

        if matches!(status, 301 | 302 | 303 | 307 | 308)
            && let Some(loc) = location
        {
            let next_url = if loc.starts_with("http://") || loc.starts_with("https://") {
                loc
            } else if loc.starts_with('/') {
                format!("{}://{host_header}{loc}", current.scheme)
            } else {
                format!("{}://{host_header}/{loc}", current.scheme)
            };
            let next = parse_and_normalise_url(next_url.as_bytes())
                .map_err(|_| "WP HTTP Error: A valid URL was not provided.".to_owned())?;
            if next.host != current.host || !is_safe_same_host_port(next.port, home_port) {
                return Err("WP HTTP Error: A valid URL was not provided.".into());
            }
            current = next;
            continue;
        }

        let body_bytes = &raw[split + 4..];
        let body = if chunked {
            decode_chunked(body_bytes)
        } else {
            body_bytes.to_vec()
        };
        return Ok(body);
    }
    Err("WP HTTP Error: Too many redirects".into())
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn decode_chunked(mut input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(crlf) = input.windows(2).position(|w| w == b"\r\n") {
        let size_line = std::str::from_utf8(&input[..crlf]).unwrap_or_default();
        let size_hex = size_line.split(';').next().unwrap_or_default().trim();
        let Ok(size) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        input = &input[crlf + 2..];
        if size == 0 || input.len() < size {
            break;
        }
        out.extend_from_slice(&input[..size]);
        input = &input[size..];
        if input.starts_with(b"\r\n") {
            input = &input[2..];
        }
    }
    out
}

fn gmt_offset_hours<C: ThemeContext>(ctx: &mut C) -> Result<f64, ThemeError> {
    match wprs_options::get(ctx, "gmt_offset", None)? {
        Value::String(s) => Ok(String::from_utf8_lossy(&s)
            .trim()
            .parse::<f64>()
            .unwrap_or(0.0)),
        Value::Int(n) => Ok(n as f64),
        Value::Float(n) => Ok(n),
        _ => Ok(0.0),
    }
}

fn format_date_i18n<C: ThemeContext>(
    ctx: &mut C,
    format: &str,
    timestamp_with_offset: i64,
) -> Result<String, ThemeError> {
    if ctx.hooks().has("date_i18n", None, None).to_bool() {
        return unsupported("date_i18n filter on core/rss");
    }
    let Some(utc) = DateTime::from_timestamp(timestamp_with_offset, 0) else {
        return unsupported("RSS item timestamp out of range");
    };
    let local_str = utc.naive_utc().format("%Y-%m-%d %H:%M:%S").to_string();
    let dt = crate::date::post_datetime(ctx, local_str.as_bytes())?;
    crate::date::format(ctx, &dt, format)
}

fn trim_php_ascii(bytes: &[u8]) -> &[u8] {
    let is_trim = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\0' | 0x0b);
    let start = bytes
        .iter()
        .position(|b| !is_trim(b))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !is_trim(b))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

/// PHP `html_entity_decode( $s, ENT_QUOTES | ENT_SUBSTITUTE | ENT_HTML401, 'UTF-8' )`.
fn html_entity_decode_quotes(input: &[u8]) -> Vec<u8> {
    let decoded = wprs_formatting::html401::html_entity_decode_compat(input);
    // html_entity_decode_compat handles ENT_COMPAT; also decode single-quote
    // entities (`&#039;`, `&#39;`, `&#x27;`, `&#X27;`) for ENT_QUOTES.
    let mut out = Vec::with_capacity(decoded.len());
    let mut i = 0;
    while i < decoded.len() {
        if decoded[i] == b'&' {
            if decoded[i..].starts_with(b"&#039;") {
                out.push(b'\'');
                i += 6;
                continue;
            }
            if decoded[i..].starts_with(b"&#39;") {
                out.push(b'\'');
                i += 5;
                continue;
            }
            if decoded[i..].starts_with(b"&#x27;") || decoded[i..].starts_with(b"&#X27;") {
                out.push(b'\'');
                i += 6;
                continue;
            }
        }
        out.push(decoded[i]);
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// Minimal, zero-dependency XML tree + RSS 2.0 / Atom 1.0 / RSS 1.0 parser
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct XmlNode {
    name: String,
    attrs: Vec<(String, String)>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn local_name(&self) -> &str {
        self.name
            .split_once(':')
            .map_or(self.name.as_str(), |(_, local)| local)
    }

    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    fn child_by_name(&self, exact: &str) -> Option<&XmlNode> {
        self.children
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(exact))
    }

    fn child_by_local(&self, local: &str) -> Option<&XmlNode> {
        self.children
            .iter()
            .find(|c| c.local_name().eq_ignore_ascii_case(local))
    }

    fn text_content(&self) -> String {
        if self.children.is_empty() {
            return self.text.clone();
        }
        let mut out = self.text.clone();
        for c in &self.children {
            out.push_str(&c.text_content());
        }
        out
    }
}

fn parse_feed_xml(bytes: &[u8]) -> Option<Vec<FeedItem>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root = parse_xml_root(text)?;
    let root_local = root.local_name().to_ascii_lowercase();

    match root_local.as_str() {
        "rss" => {
            let channel = root.child_by_local("channel")?;
            let mut items = Vec::new();
            for child in &channel.children {
                if child.local_name().eq_ignore_ascii_case("item") {
                    items.push(parse_rss_item(child));
                }
            }
            Some(items)
        }
        "rdf" => {
            let mut items = Vec::new();
            for child in &root.children {
                if child.local_name().eq_ignore_ascii_case("item") {
                    items.push(parse_rss_item(child));
                }
            }
            Some(items)
        }
        "feed" => {
            let feed_author = extract_atom_author(&root);
            let mut items = Vec::new();
            for child in &root.children {
                if child.local_name().eq_ignore_ascii_case("entry") {
                    items.push(parse_atom_entry(child, &feed_author));
                }
            }
            Some(items)
        }
        _ => None,
    }
}

fn parse_rss_item(node: &XmlNode) -> FeedItem {
    let title = node
        .child_by_local("title")
        .map(|n| n.text_content().trim().to_owned())
        .unwrap_or_default();

    let link = node
        .child_by_local("link")
        .map(|n| n.text_content().trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            node.child_by_local("guid")
                .filter(|g| g.attr("isPermaLink").is_none_or(|v| v != "false"))
                .map(|g| g.text_content().trim().to_owned())
        })
        .unwrap_or_default();

    let raw_date = node
        .child_by_local("pubDate")
        .or_else(|| node.child_by_name("dc:date"))
        .or_else(|| node.child_by_local("date"))
        .map(|n| n.text_content().trim().to_owned());
    let timestamp = raw_date.as_deref().and_then(parse_feed_date);

    let author = node
        .child_by_name("dc:creator")
        .or_else(|| node.child_by_local("creator"))
        .or_else(|| node.child_by_local("author"))
        .map(|n| parse_rss_author(n.text_content().trim()))
        .unwrap_or_default();

    let description = node
        .child_by_local("description")
        .map(|n| n.text_content().trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            node.child_by_name("content:encoded")
                .or_else(|| node.child_by_local("encoded"))
                .map(|n| n.text_content().trim().to_owned())
        })
        .unwrap_or_default();

    FeedItem {
        title,
        link,
        timestamp,
        author,
        description,
    }
}

fn parse_rss_author(raw: &str) -> String {
    // SimplePie parses RFC-2822 `email (Name)` into Name when present.
    if let Some(start) = raw.find('(')
        && let Some(end) = raw[start + 1..].rfind(')')
    {
        let inside = raw[start + 1..start + 1 + end].trim();
        if !inside.is_empty() {
            return inside.to_owned();
        }
    }
    raw.to_owned()
}

fn parse_atom_entry(node: &XmlNode, feed_author: &str) -> FeedItem {
    let title = node
        .child_by_local("title")
        .map(|n| n.text_content().trim().to_owned())
        .unwrap_or_default();

    let link = node
        .children
        .iter()
        .filter(|c| c.local_name().eq_ignore_ascii_case("link"))
        .find(|c| {
            matches!(c.attr("rel"), None | Some("alternate"))
                && c.attr("href").is_some_and(|h| !h.is_empty())
        })
        .or_else(|| {
            node.children
                .iter()
                .find(|c| c.local_name().eq_ignore_ascii_case("link") && c.attr("href").is_some())
        })
        .and_then(|c| c.attr("href"))
        .map(|h| h.trim().to_owned())
        .unwrap_or_default();

    // SimplePie Item::get_date() checks Atom <published> before <updated>.
    let raw_date = node
        .child_by_local("published")
        .or_else(|| node.child_by_local("updated"))
        .map(|n| n.text_content().trim().to_owned());
    let timestamp = raw_date.as_deref().and_then(parse_feed_date);

    let author = {
        let entry_author = extract_atom_author(node);
        if entry_author.is_empty() {
            feed_author.to_owned()
        } else {
            entry_author
        }
    };

    let description = node
        .child_by_local("summary")
        .map(|n| n.text_content().trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            node.child_by_local("content")
                .map(|n| n.text_content().trim().to_owned())
        })
        .unwrap_or_default();

    FeedItem {
        title,
        link,
        timestamp,
        author,
        description,
    }
}

fn extract_atom_author(node: &XmlNode) -> String {
    node.child_by_local("author")
        .and_then(|a| a.child_by_local("name"))
        .map(|n| n.text_content().trim().to_owned())
        .unwrap_or_default()
}

fn parse_feed_date(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc2822(s) {
        return Some(dt.timestamp());
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp());
    }
    // Common fallback: `YYYY-MM-DD HH:MM:SS` (UTC).
    if let Ok(naive) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Some(naive.and_utc().timestamp());
    }
    None
}

fn parse_xml_root(input: &str) -> Option<XmlNode> {
    let bytes = input.as_bytes();
    let mut pos = 0;
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;

    while pos < bytes.len() {
        if let Some(lt) = input[pos..].find('<') {
            if lt > 0 {
                let text = unescape_xml(&input[pos..pos + lt]);
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&text);
                }
            }
            pos += lt;
        } else {
            break;
        }

        let rest = &input[pos..];
        if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>")?;
            let cdata = &rest[9..end];
            if let Some(top) = stack.last_mut() {
                top.text.push_str(cdata);
            }
            pos += end + 3;
        } else if rest.starts_with("<!--") {
            let end = rest.find("-->")?;
            pos += end + 3;
        } else if rest.starts_with("<?") {
            let end = rest.find("?>")?;
            pos += end + 2;
        } else if rest.starts_with("<!") {
            let end = rest.find('>')?;
            pos += end + 1;
        } else if let Some(after_slash) = rest.strip_prefix("</") {
            let gt = after_slash.find('>')?;
            let close_name = after_slash[..gt].trim();
            pos += 2 + gt + 1;
            let node = stack.pop()?;
            // Tolerate mismatched case just in case, but expect matching tag.
            if !node.name.eq_ignore_ascii_case(close_name) {
                return None;
            }
            if let Some(parent) = stack.last_mut() {
                parent.children.push(node);
            } else {
                root = Some(node);
                break;
            }
        } else {
            // Start tag `<name attr="val" ...>` or self-closing `<name ... />`
            let tag_end = find_tag_end(rest)?;
            let inside = &rest[1..tag_end];
            pos += tag_end + 1;

            let (inside, self_closing) = match inside.trim_end().strip_suffix('/') {
                Some(trimmed) => (trimmed, true),
                None => (inside, false),
            };
            let (name, attrs) = parse_tag_header(inside)?;
            let node = XmlNode {
                name,
                attrs,
                text: String::new(),
                children: Vec::new(),
            };
            if self_closing {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else {
                    root = Some(node);
                    break;
                }
            } else {
                stack.push(node);
            }
        }
    }

    root
}

fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (i, b) in s.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
    }
    None
}

fn parse_tag_header(inside: &str) -> Option<(String, Vec<(String, String)>)> {
    let s = inside.trim();
    let name_end = s.find(|c: char| c.is_ascii_whitespace()).unwrap_or(s.len());
    let name = s[..name_end].to_owned();
    if name.is_empty() {
        return None;
    }
    let mut attrs = Vec::new();
    let mut rest = s[name_end..].trim_start();
    while !rest.is_empty() {
        let eq = match rest.find('=') {
            Some(i) => i,
            None => break,
        };
        let key = rest[..eq].trim().to_owned();
        rest = rest[eq + 1..].trim_start();
        let (val, after) = if let Some(after_q) = rest.strip_prefix('"') {
            let end = after_q.find('"')?;
            (&after_q[..end], &after_q[end + 1..])
        } else if let Some(after_q) = rest.strip_prefix('\'') {
            let end = after_q.find('\'')?;
            (&after_q[..end], &after_q[end + 1..])
        } else {
            let end = rest
                .find(|c: char| c.is_ascii_whitespace())
                .unwrap_or(rest.len());
            (&rest[..end], &rest[end..])
        };
        attrs.push((key, unescape_xml(val)));
        rest = after.trim_start();
    }
    Some((name, attrs))
}

fn unescape_xml(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        if let Some(semi) = rest.find(';') {
            let ent = &rest[1..semi];
            let replaced = match ent {
                "amp" => Some("&".to_owned()),
                "lt" => Some("<".to_owned()),
                "gt" => Some(">".to_owned()),
                "quot" => Some("\"".to_owned()),
                "apos" => Some("'".to_owned()),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                }
                _ if ent.starts_with('#') => ent[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                _ => None,
            };
            if let Some(ch) = replaced {
                out.push_str(&ch);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rss2_and_atom() {
        let rss = br#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:dc="http://purl.org/dc/elements/1.1/">
<channel>
  <title>Site</title>
  <item>
    <title>Hello &amp; world</title>
    <link>http://127.0.0.1:8080/?p=1</link>
    <dc:creator><![CDATA[admin]]></dc:creator>
    <pubDate>Sat, 01 Jan 2022 12:00:00 +0000</pubDate>
    <description><![CDATA[<p>Welcome to WordPress.</p>]]></description>
  </item>
</channel>
</rss>"#;
        let items = parse_feed_xml(rss).expect("rss2 parses");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Hello & world");
        assert_eq!(items[0].link, "http://127.0.0.1:8080/?p=1");
        assert_eq!(items[0].author, "admin");
        assert_eq!(items[0].timestamp, Some(1641038400));
        assert_eq!(items[0].description, "<p>Welcome to WordPress.</p>");

        let atom = br#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Site</title>
  <entry>
    <author><name>Jane</name></author>
    <title type="html"><![CDATA[Atom Post]]></title>
    <link rel="alternate" type="text/html" href="http://127.0.0.1:8080/?p=2" />
    <published>2022-01-02T03:04:05Z</published>
    <updated>2022-01-03T03:04:05Z</updated>
    <summary type="html"><![CDATA[Summary text]]></summary>
  </entry>
</feed>"#;
        let items = parse_feed_xml(atom).expect("atom parses");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Atom Post");
        assert_eq!(items[0].link, "http://127.0.0.1:8080/?p=2");
        assert_eq!(items[0].author, "Jane");
        assert_eq!(items[0].timestamp, Some(1641092645));
        assert_eq!(items[0].description, "Summary text");
    }

    #[test]
    fn fetch_loopback_http_bounds_oversized_response_body() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut req_buf = [0u8; 512];
                let _ = stream.read(&mut req_buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nConnection: close\r\n\r\n");
                let chunk = vec![b'A'; 65_536];
                // Send > MAX_RSS_BYTES (5 MiB total)
                for _ in 0..80 {
                    if stream.write_all(&chunk).is_err() {
                        break;
                    }
                }
            }
        });

        let url = ParsedUrl {
            scheme: "http".into(),
            host: "127.0.0.1".into(),
            port: Some(port),
            path_and_query: "/large.xml".into(),
            normalised: format!("http://127.0.0.1:{port}/large.xml"),
        };
        let err = fetch_loopback_http(&url, Some(port))
            .expect_err("oversized loopback RSS response must be rejected");
        assert!(
            err.contains("maximum allowed size"),
            "unexpected error: {err}"
        );
        let _ = handle.join();
    }
}
