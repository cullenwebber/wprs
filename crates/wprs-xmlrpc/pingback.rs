//! XML-RPC pingback methods and `wp-includes/comment.php` pingback helpers:
//! `pingback_ping`, `pingback_extensions_getPingbacks`, `pingback_error`,
//! `xmlrpc_pingback_error`, and `pingback_ping_source_uri`.

use super::ixr_server::{CallOutcome, IxrError, key, text};
use super::posts::{get_post_row, row_field};
use super::server::WpXmlrpcServer;
use wprs_formatting::deep::wp_slash;
use wprs_formatting::escaping::esc_html;
use wprs_formatting::url_parse::wp_parse_url;
use wprs_hooks::{apply_filters, do_action};
use wprs_http_client::{
    HttpContext, RequestArgs, wp_http_validate_url, wp_remote_retrieve_body, wp_safe_remote_get,
};
use wprs_php::pcre::{preg_match, preg_quote, preg_replace};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext;
use wprs_rest::oembed::url_to_postid;
use wprs_runtime::Ctx;
use wprs_runtime::comment_post::insert_admin_reply;
use wprs_theme::comment_tags::pings_open;

/// `wp-includes/comment.php::pingback_ping_source_uri( $source_uri )`.
pub fn pingback_ping_source_uri<C: HttpContext>(ctx: &mut C, source_uri: &[u8]) -> Vec<u8> {
    let Ok(s) = std::str::from_utf8(source_uri) else {
        return Vec::new();
    };
    wp_http_validate_url(ctx, s)
        .map(String::into_bytes)
        .unwrap_or_default()
}

/// `wp-includes/comment.php::xmlrpc_pingback_error( $ixr_error )`.
///
/// Default filter attached to `xmlrpc_pingback_error`: masks every error code
/// other than 48 (already registered) with `new IXR_Error( 0, '' )`.
pub fn xmlrpc_pingback_error(err: IxrError) -> IxrError {
    if err.code == 48 {
        err
    } else {
        IxrError::new(0, "")
    }
}

/// `wp_xmlrpc_server::pingback_error( $code, $message )`.
pub fn pingback_error(ctx: &mut Ctx, code: i64, message: impl AsRef<[u8]>) -> CallOutcome {
    let masked = xmlrpc_pingback_error(IxrError::new(code, message));
    let filtered = apply_filters(ctx, "xmlrpc_pingback_error", masked.to_value(), &[]);
    let err = IxrError::from_value(&filtered).unwrap_or(masked);
    CallOutcome::Fault(err)
}

fn replace_bytes(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
    if needle.is_empty() {
        return haystack.to_vec();
    }
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i..].starts_with(needle) {
            out.extend_from_slice(replacement);
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    out
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// PHP `strip_tags( $input, $allowed_tags )` supporting an explicit list of
/// lowercase allowed tag names (e.g. `&[b"a"]` or `&[b"wpcontext"]`).
fn strip_tags_allow(input: &[u8], allowed: &[&[u8]]) -> Vec<u8> {
    if allowed.is_empty() {
        return wprs_php::tags::strip_tags(input);
    }
    let mut out = Vec::with_capacity(input.len());
    let mut tag_buf = Vec::new();
    let mut state = 0_u8;
    let mut depth = 0_usize;
    let mut quote = 0_u8;
    let mut last = 0_u8;
    let mut brackets = 0_i64;
    let mut xml = false;

    for (i, &byte) in input.iter().enumerate() {
        let previous = i.checked_sub(1).map_or(0, |at| input[at]);
        let next_space = input
            .get(i + 1)
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 11 | 12));
        match state {
            0 => match byte {
                0 => (),
                b'<' if quote == 0 => {
                    if next_space {
                        out.push(byte);
                    } else {
                        last = b'<';
                        state = 1;
                        tag_buf.clear();
                        tag_buf.push(b'<');
                    }
                }
                b'>' if depth != 0 => depth -= 1,
                b'<' | b'>' if quote != 0 => (),
                _ => out.push(byte),
            },
            1 => {
                tag_buf.push(byte);
                match byte {
                    b'<' if quote == 0 && !next_space => depth += 1,
                    b'>' if depth != 0 => depth -= 1,
                    b'>' if quote == 0 => {
                        last = b'>';
                        if !(xml && previous == b'-') {
                            if tag_is_allowed(&tag_buf, allowed) {
                                out.extend_from_slice(&tag_buf);
                            }
                            tag_buf.clear();
                            quote = 0;
                            state = 0;
                            xml = false;
                        }
                    }
                    b'\'' | b'"' => {
                        if quote == 0 {
                            quote = byte;
                        } else if quote == byte {
                            quote = 0;
                        }
                    }
                    b'!' if previous == b'<' => {
                        state = 3;
                        last = byte;
                        tag_buf.clear();
                    }
                    b'?' if previous == b'<' => {
                        brackets = 0;
                        state = 2;
                        tag_buf.clear();
                    }
                    _ => (),
                }
            }
            2 => match byte {
                b'(' if last != b'"' && last != b'\'' => {
                    last = byte;
                    brackets += 1;
                }
                b')' if last != b'"' && last != b'\'' => {
                    last = byte;
                    brackets -= 1;
                }
                b'>' if depth != 0 => depth -= 1,
                b'>' if quote == 0 && brackets == 0 && last != b'"' && previous == b'?' => {
                    quote = 0;
                    state = 0;
                }
                b'\'' | b'"' if previous != b'\\' => {
                    if last == byte {
                        last = 0;
                    } else if last != b'\\' {
                        last = byte;
                    }
                    if quote == 0 {
                        quote = byte;
                    } else if quote == byte {
                        quote = 0;
                    }
                }
                b'l' | b'L' if i > 4 && input[i - 4..i].eq_ignore_ascii_case(b"<?xm") => {
                    state = 1;
                    xml = true;
                }
                _ => (),
            },
            3 => match byte {
                b'>' if depth != 0 => depth -= 1,
                b'>' if quote == 0 => {
                    quote = 0;
                    state = 0;
                }
                b'\'' | b'"' if previous != b'\\' => {
                    if quote == 0 {
                        quote = byte;
                    } else if quote == byte {
                        quote = 0;
                    }
                }
                b'-' if i >= 2 && input[i - 2..i] == *b"!-" => state = 4,
                b'e' | b'E' if i > 6 && input[i - 6..i].eq_ignore_ascii_case(b"doctyp") => {
                    state = 1;
                }
                _ => (),
            },
            4 => {
                if byte == b'>' && quote == 0 && i >= 2 && input[i - 2..i] == *b"--" {
                    state = 0;
                }
            }
            _ => unreachable!("internal tag state"),
        }
    }
    out
}

fn tag_is_allowed(tag_buf: &[u8], allowed: &[&[u8]]) -> bool {
    if tag_buf.len() < 3 || tag_buf[0] != b'<' || *tag_buf.last().unwrap_or(&0) != b'>' {
        return false;
    }
    let mut start = 1;
    if tag_buf.get(start) == Some(&b'/') {
        start += 1;
    }
    let mut end = start;
    while end < tag_buf.len() - 1 {
        let b = tag_buf[end];
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>') {
            break;
        }
        end += 1;
    }
    if end == start {
        return false;
    }
    let name: Vec<u8> = tag_buf[start..end]
        .iter()
        .map(u8::to_ascii_lowercase)
        .collect();
    allowed.contains(&name.as_slice())
}

/// `wp_xmlrpc_server::pingback_ping( $args )`.
pub fn pingback_ping(_server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    do_action(ctx, "xmlrpc_call", &[text("pingback.ping"), args.clone()]);

    WpXmlrpcServer::escape(&mut args);

    let (raw_from, raw_to) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(0))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
            arr.get(&Key::Int(1))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
        ),
        _ => (Vec::new(), Vec::new()),
    };

    let pagelinkedfrom = replace_bytes(&raw_from, b"&amp;", b"&");
    let pagelinkedto = replace_bytes(&raw_to, b"&amp;", b"&");
    let pagelinkedto = replace_bytes(&pagelinkedto, b"&", b"&amp;");

    // Default filter attached in default-filters.php: pingback_ping_source_uri.
    let validated_from = pingback_ping_source_uri(ctx, &pagelinkedfrom);
    let pagelinkedfrom = apply_filters(
        ctx,
        "pingback_ping_source_uri",
        Value::String(validated_from),
        &[Value::String(pagelinkedto.clone())],
    )
    .to_string_bytes();

    if pagelinkedfrom.is_empty() || pagelinkedfrom == b"0" {
        return pingback_error(ctx, 0, "A valid URL was not provided.");
    }

    // Check if the page linked to is on our site.
    let home = match wprs_options::get(ctx, "home", None) {
        Ok(v) => v.to_string_bytes(),
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    };
    let mut home_stripped = home;
    for prefix in [
        b"http://www.".as_slice(),
        b"http://",
        b"https://www.",
        b"https://",
    ] {
        home_stripped = replace_bytes(&home_stripped, prefix, b"");
    }
    let pos1 = find_bytes(&pagelinkedto, &home_stripped);
    if !matches!(pos1, Some(p) if p > 0) {
        return pingback_error(ctx, 0, "Is there no link to us?");
    }

    // Resolve target post ID.
    let urltest = wp_parse_url(&pagelinkedto, -1);
    let mut post_id = match url_to_postid(ctx, &pagelinkedto) {
        Ok(id) => id,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if post_id == 0 {
        let part = |name: &str| -> Option<Vec<u8>> {
            match &urltest {
                Value::Array(map) => map.get(&key(name)).map(Value::to_string_bytes),
                _ => None,
            }
        };
        if let Some(path) = part("path")
            && let Ok(Some(m)) = preg_match(b"#p/[0-9]{1,}#", &path)
            && let Some((a, b)) = m.first().copied().flatten()
        {
            if let Some(id_bytes) = path[a..b].split(|ch| *ch == b'/').nth(1) {
                post_id = Value::String(id_bytes.to_vec()).to_int();
            }
        } else if let Some(query) = part("query")
            && let Ok(Some(m)) = preg_match(b"#p=[0-9]{1,}#", &query)
            && let Some((a, b)) = m.first().copied().flatten()
        {
            if let Some(id_bytes) = query[a..b].split(|ch| *ch == b'=').nth(1) {
                post_id = Value::String(id_bytes.to_vec()).to_int();
            }
        } else if let Some(fragment) = part("fragment") {
            let frag_int = Value::String(fragment.clone()).to_int();
            if frag_int != 0 {
                post_id = frag_int;
            } else if matches!(preg_match(b"/post-[0-9]+/", &fragment), Ok(Some(_))) {
                let digits: Vec<u8> = fragment
                    .iter()
                    .copied()
                    .filter(u8::is_ascii_digit)
                    .collect();
                post_id = Value::String(digits).to_int();
            } else {
                let title_pat = match preg_replace(b"/[^a-z0-9]/i", b".", &fragment, None) {
                    Ok((out, _)) => out,
                    Err(e) => return CallOutcome::Unsupported(e.to_string()),
                };
                let escaped = match String::from_utf8(wprs_db::esc_sql(&title_pat)) {
                    Ok(s) => s,
                    Err(_) => return CallOutcome::Unsupported("non-UTF8 pingback fragment".into()),
                };
                let prefix = ctx.table_prefix();
                let found = match ctx.query_column(&fragment_title_lookup_sql(&prefix, &escaped)) {
                    Ok(cols) => cols.into_iter().next(),
                    Err(e) => return CallOutcome::Unsupported(e.to_string()),
                };
                match found {
                    Some(id_bytes) => {
                        post_id = Value::String(id_bytes).to_int();
                        if post_id == 0 {
                            return pingback_error(ctx, 0, "");
                        }
                    }
                    None => return pingback_error(ctx, 0, ""),
                }
            }
        } else {
            return pingback_error(
                ctx,
                33,
                "The specified target URL cannot be used as a target. It either does not exist, or it is not a pingback-enabled resource.",
            );
        }
    }

    let post = match get_post_row(ctx, post_id) {
        Ok(Some(row)) => row,
        Ok(None) => {
            return pingback_error(
                ctx,
                33,
                "The specified target URL cannot be used as a target. It either does not exist, or it is not a pingback-enabled resource.",
            );
        }
        Err(e) => return CallOutcome::Unsupported(e),
    };
    if !is_pingable_public_post(&post) {
        return pingback_error(
            ctx,
            33,
            "The specified target URL cannot be used as a target. It either does not exist, or it is not a pingback-enabled resource.",
        );
    }

    let from_post_id = match url_to_postid(ctx, &pagelinkedfrom) {
        Ok(id) => id,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    if from_post_id == post_id {
        return pingback_error(
            ctx,
            0,
            "The source URL and the target URL cannot both point to the same resource.",
        );
    }

    match pings_open(ctx, Some(&post)) {
        Ok(val) if val.to_bool() => {}
        Ok(_) => {
            return pingback_error(
                ctx,
                33,
                "The specified target URL cannot be used as a target. It either does not exist, or it is not a pingback-enabled resource.",
            );
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    // Duplicate pingback check.
    let escaped_from = match String::from_utf8(wprs_db::esc_sql(&pagelinkedfrom)) {
        Ok(s) => s,
        Err(_) => return CallOutcome::Unsupported("non-UTF8 pingback source URL".into()),
    };
    let prefix = ctx.table_prefix();
    let dup = match ctx.query_column(&format!(
        "SELECT comment_ID FROM {prefix}comments WHERE comment_post_ID = {post_id} AND comment_author_url = '{escaped_from}'"
    )) {
        Ok(cols) => !cols.is_empty(),
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    };
    if dup {
        return pingback_error(ctx, 48, "The pingback has already been registered.");
    }

    // Fetch remote source page to verify link and extract title + excerpt.
    let remote_ip: String = ctx
        .request_ip
        .clone()
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_hexdigit() || matches!(c, ':' | '.' | ',' | ' '))
        .collect();
    let version = HttpContext::wp_version(ctx).to_string();
    let blog_url = HttpContext::home_url(ctx);
    let default_ua = format!("WordPress/{version}; {blog_url}");
    let user_agent = apply_filters(
        ctx,
        "http_headers_useragent",
        Value::String(default_ua.into_bytes()),
        &[Value::String(pagelinkedfrom.clone())],
    )
    .to_string_bytes();
    let ua_header = format!(
        "{}; verifying pingback from {remote_ip}",
        String::from_utf8_lossy(&user_agent)
    );
    let headers = vec![("X-Pingback-Forwarded-For".to_string(), remote_ip)];
    let http_args = RequestArgs {
        timeout: Some(10.0),
        redirection: Some(0),
        limit_response_size: Some(153_600),
        user_agent: Some(ua_header),
        headers,
        ..Default::default()
    };

    let from_str = String::from_utf8_lossy(&pagelinkedfrom).into_owned();
    let remote_source = match wp_safe_remote_get(ctx, &from_str, http_args) {
        Ok(resp) => wp_remote_retrieve_body(&resp).to_vec(),
        Err(_) => Vec::new(),
    };
    if remote_source.is_empty() || remote_source == b"0" {
        return pingback_error(ctx, 16, "The source URL does not exist.");
    }

    let remote_source = apply_filters(
        ctx,
        "pre_remote_source",
        Value::String(remote_source),
        &[Value::String(pagelinkedto.clone())],
    )
    .to_string_bytes();

    // Parse title and surrounding link context.
    let remote_source = replace_bytes(&remote_source, b"<!DOC", b"<DOC");
    let remote_source = match preg_replace(b"/[\\r\\n\\t ]+/", b" ", &remote_source, None) {
        Ok((out, _)) => out,
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    };
    let remote_source = match preg_replace(
        b"/<\\/*(h1|h2|h3|h4|h5|h6|p|th|td|li|dt|dd|pre|caption|input|textarea|button|body)[^>]*>/",
        b"\n\n",
        &remote_source,
        None,
    ) {
        Ok((out, _)) => out,
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    };

    let title = match preg_match(b"|<title>([^<]*?)</title>|is", &remote_source) {
        Ok(Some(groups)) => match groups.get(1).copied().flatten() {
            Some((a, b)) => remote_source[a..b].to_vec(),
            None => Vec::new(),
        },
        Ok(None) => Vec::new(),
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    };
    if title.is_empty() || title == b"0" {
        return pingback_error(ctx, 32, "A title on that page cannot be found.");
    }

    let remote_source = match preg_replace(
        b"@<(script|style)[^>]*?>.*?</\\1>@si",
        b"",
        &remote_source,
        None,
    ) {
        Ok((out, _)) => out,
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    };
    let remote_source = strip_tags_allow(&remote_source, &[b"a"]);

    let preg_target = preg_quote(&pagelinkedto, Some(b'|'));
    let link_pat = [
        b"|<a[^>]+?".as_slice(),
        &preg_target,
        b"[^>]*>([^>]+?)</a>|",
    ]
    .concat();

    let mut found_excerpt: Option<Vec<u8>> = None;
    for para in split_bytes(&remote_source, b"\n\n") {
        if find_bytes(para, &pagelinkedto).is_some() {
            let Ok(Some(groups)) = preg_match(&link_pat, para) else {
                continue;
            };
            let Some((full_a, full_b)) = groups.first().copied().flatten() else {
                continue;
            };
            let Some((text_a, text_b)) = groups.get(1).copied().flatten() else {
                continue;
            };
            let matched_full = &para[full_a..full_b];
            let mut link_text = para[text_a..text_b].to_vec();

            let excerpt = match preg_replace(b"|</?wpcontext>|", b"", para, None) {
                Ok((out, _)) => out,
                Err(e) => return CallOutcome::Unsupported(e.to_string()),
            };
            if link_text.len() > 100 {
                link_text.truncate(100);
                link_text.extend_from_slice(b"&#8230;");
            }
            let marker = [b"<wpcontext>".as_slice(), &link_text, b"</wpcontext>"].concat();
            let excerpt = replace_bytes(&excerpt, matched_full, &marker);
            let excerpt = strip_tags_allow(&excerpt, &[b"wpcontext"]);
            let excerpt = wprs_auth::pluggable::php_trim(&excerpt).to_vec();
            let preg_marker = preg_quote(&marker, Some(b'|'));
            let ctx_pat = [
                b"|.*?\\s(.{0,100}".as_slice(),
                &preg_marker,
                b".{0,100})\\s.*|s",
            ]
            .concat();
            let excerpt = match preg_replace(&ctx_pat, b"$1", &excerpt, None) {
                Ok((out, _)) => out,
                Err(e) => return CallOutcome::Unsupported(e.to_string()),
            };
            let excerpt = strip_tags_allow(&excerpt, &[]);
            found_excerpt = Some(excerpt);
            break;
        }
    }

    let Some(excerpt) = found_excerpt else {
        return pingback_error(
            ctx,
            17,
            "The source URL does not contain a link to the target URL, and so cannot be used as a source.",
        );
    };

    let pagelinkedfrom_amp = replace_bytes(&pagelinkedfrom, b"&", b"&amp;");
    let escaped_excerpt = match esc_html(ctx, &excerpt) {
        Ok(v) => v.to_string_bytes(),
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    let context = [b"[&#8230;] ".as_slice(), &escaped_excerpt, b" [&#8230;]"].concat();
    let pagelinkedfrom_slashed = wp_slash(Value::String(pagelinkedfrom_amp)).to_string_bytes();

    // Note: in PHP `pingback_ping()`, `$this->escape($comment_author)` and
    // `$this->escape($comment_content)` discard their return values (no-op on
    // non-arrays), while `$pagelinkedfrom = $this->escape($pagelinkedfrom)` keeps
    // the slashed value. `insert_admin_reply` slashes author/email/url and keeps
    // content as passed.
    let comment_id = match insert_admin_reply(
        ctx,
        post_id,
        title,
        Vec::new(),
        pagelinkedfrom_slashed.clone(),
        context,
        b"pingback".to_vec(),
        0,
        0,
        true,
    ) {
        Ok(Ok(id)) => id,
        Ok(Err((msg, _))) => return pingback_error(ctx, 0, msg),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    do_action(ctx, "pingback_post", &[Value::Int(comment_id)]);

    let mut msg = b"Pingback from ".to_vec();
    msg.extend_from_slice(&pagelinkedfrom_slashed);
    msg.extend_from_slice(b" to ");
    msg.extend_from_slice(&pagelinkedto);
    msg.extend_from_slice(b" registered. Keep the web talking! :-)");
    CallOutcome::Value(Value::String(msg))
}

fn fragment_title_lookup_sql(prefix: &str, escaped_pattern: &str) -> String {
    format!(
        "SELECT ID FROM {prefix}posts WHERE post_title RLIKE '{escaped_pattern}' AND post_status = 'publish' AND post_password = ''"
    )
}

fn is_pingable_public_post(post: &wprs_query::Row) -> bool {
    row_field(post, "post_status") == b"publish" && row_field(post, "post_password").is_empty()
}

fn split_bytes<'a>(input: &'a [u8], delim: &[u8]) -> Vec<&'a [u8]> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i + delim.len() <= input.len() {
        if &input[i..i + delim.len()] == delim {
            parts.push(&input[start..i]);
            i += delim.len();
            start = i;
        } else {
            i += 1;
        }
    }
    parts.push(&input[start..]);
    parts
}

/// `wp_xmlrpc_server::pingback_extensions_getPingbacks( $url )`.
pub fn pingback_extensions_get_pingbacks(
    _server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    url_arg: Value,
) -> CallOutcome {
    do_action(
        ctx,
        "xmlrpc_call",
        &[text("pingback.extensions.getPingbacks"), url_arg.clone()],
    );

    let url = wp_slash(url_arg).to_string_bytes();
    let post_id = match url_to_postid(ctx, &url) {
        Ok(id) => id,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    if post_id == 0 {
        return pingback_error(
            ctx,
            33,
            "The specified target URL cannot be used as a target. It either does not exist, or it is not a pingback-enabled resource.",
        );
    }

    let post_row = match get_post_row(ctx, post_id) {
        Ok(Some(row)) => row,
        Ok(None) => return pingback_error(ctx, 32, "The specified target URL does not exist."),
        Err(e) => return CallOutcome::Unsupported(e),
    };
    if row_field(&post_row, "post_status") != b"publish"
        || !row_field(&post_row, "post_password").is_empty()
    {
        return pingback_error(ctx, 32, "The specified target URL does not exist.");
    }

    let prefix = ctx.table_prefix();
    let rows = match ctx.query_rows(&format!(
        "SELECT comment_author_url, comment_content, comment_author_IP, comment_type FROM {prefix}comments WHERE comment_post_ID = {post_id} AND comment_approved = '1'"
    )) {
        Ok(r) => r,
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    };

    let mut pingbacks = PhpArray::new();
    let mut idx = 0_i64;
    for row in rows {
        if row_field(&row, "comment_type") == b"pingback" {
            pingbacks.insert(
                Key::Int(idx),
                Value::String(row_field(&row, "comment_author_url")),
            );
            idx += 1;
        }
    }
    CallOutcome::Value(Value::Array(pingbacks))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_tags_allow_keeps_only_allowed_tags() {
        let html = b"<p>Hello <a href=\"https://example.org\">world</a> <b>bold</b>!</p>";
        assert_eq!(
            strip_tags_allow(html, &[b"a"]),
            b"Hello <a href=\"https://example.org\">world</a> bold!"
        );
        let ctx_html = b"Before <wpcontext>link text</wpcontext> <span>after</span>";
        assert_eq!(
            strip_tags_allow(ctx_html, &[b"wpcontext"]),
            b"Before <wpcontext>link text</wpcontext> after"
        );
    }

    #[test]
    fn xmlrpc_pingback_error_preserves_48_and_masks_others() {
        let keep = xmlrpc_pingback_error(IxrError::new(48, "Already registered."));
        assert_eq!(keep.code, 48);
        assert_eq!(keep.message, b"Already registered.");

        let masked = xmlrpc_pingback_error(IxrError::new(33, "Target invalid."));
        assert_eq!(masked.code, 0);
        assert_eq!(masked.message, b"");
    }

    #[test]
    fn pingback_ping_rejects_private_draft_and_password_protected_posts() {
        let sql = fragment_title_lookup_sql("wp_", "SecretTitle");
        assert!(sql.contains("post_status = 'publish'"));
        assert!(sql.contains("post_password = ''"));

        let make_post = |status: &str, password: &str| {
            vec![
                ("post_status".to_string(), Some(status.as_bytes().to_vec())),
                (
                    "post_password".to_string(),
                    Some(password.as_bytes().to_vec()),
                ),
            ]
        };

        assert!(is_pingable_public_post(&make_post("publish", "")));
        assert!(!is_pingable_public_post(&make_post("private", "")));
        assert!(!is_pingable_public_post(&make_post("draft", "")));
        assert!(!is_pingable_public_post(&make_post("trash", "")));
        assert!(!is_pingable_public_post(&make_post("pending", "")));
        assert!(!is_pingable_public_post(&make_post("publish", "secret")));
    }
}
