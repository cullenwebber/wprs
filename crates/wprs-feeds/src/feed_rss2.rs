//! wp-includes/feed-rss2.php with WP::send_headers' feed branch,
//! rest_output_link_header and do_feed_rss2, for the non-comment RSS2 feed.
//! Comment feeds, singular feed headers and redirect_canonical are not ported.
use crate::content::{
    self, esc_url, field, get_permalink, get_the_content_feed, get_the_title_rss, home_url,
    post_value,
};
use crate::{FeedContext, FeedError, unsupported};
use wprs_hooks::{apply_filters, do_action};
use wprs_php::{Value, date};
use wprs_query::Row;
use wprs_query::wp::Wp;
use wprs_query::wp_query::{WpQuery, post_id};

pub use crate::Response;

pub(crate) fn text(v: &[u8]) -> Value {
    Value::String(v.to_vec())
}
pub(crate) fn bytes(v: &Value) -> Vec<u8> {
    match v {
        Value::String(s) => s.clone(),
        Value::Int(n) => n.to_string().into_bytes(),
        Value::Bool(true) => b"1".to_vec(),
        _ => Vec::new(),
    }
}
pub(crate) fn option<C: FeedContext>(ctx: &mut C, name: &str) -> Result<Vec<u8>, FeedError> {
    Ok(bytes(&wprs_options::get(ctx, name, None)?))
}
pub(crate) fn take_error<C: FeedContext>(ctx: &mut C) -> Result<(), FeedError> {
    if let Some(error) = ctx.feed_state().error.take() {
        return Err(error);
    }
    Ok(())
}
fn strip_convert<C: FeedContext>(_ctx: &mut C, value: &[u8]) -> Result<Vec<u8>, FeedError> {
    let stripped = wprs_php::tags::strip_tags(value);
    Ok(wprs_formatting::chars::convert_chars(&stripped)?)
}

/// general-template.php::get_bloginfo with the 'raw' filter for the fields the
/// feed reads.
fn bloginfo_raw<C: FeedContext>(ctx: &mut C, show: &str) -> Result<Vec<u8>, FeedError> {
    Ok(match show {
        "url" => home_url(ctx, b"")?,
        "name" => option(ctx, "blogname")?,
        "description" => option(ctx, "blogdescription")?,
        "version" => ctx.version().as_bytes().to_vec(),
        "language" => crate::i18n::bcp47_language(ctx)?.into_bytes(),
        "html_type" => option(ctx, "html_type")?,
        "comments_atom_url" => crate::permalinks::get_feed_link(ctx, "comments_atom")?,
        _ => return unsupported(format!("get_bloginfo('{show}')")),
    })
}
/// feed.php::get_bloginfo_rss.
pub fn get_bloginfo_rss<C: FeedContext>(ctx: &mut C, show: &str) -> Result<Vec<u8>, FeedError> {
    let info = bloginfo_raw(ctx, show)?;
    let info = strip_convert(ctx, &info)?;
    Ok(bytes(&apply_filters(
        ctx,
        "get_bloginfo_rss",
        text(&info),
        &[text(show.as_bytes())],
    )))
}
/// feed.php::bloginfo_rss output.
pub fn bloginfo_rss<C: FeedContext>(ctx: &mut C, show: &str) -> Result<Vec<u8>, FeedError> {
    let info = get_bloginfo_rss(ctx, show)?;
    let out = apply_filters(ctx, "bloginfo_rss", text(&info), &[text(show.as_bytes())]);
    take_error(ctx)?;
    Ok(bytes(&out))
}

/// general-template.php::wp_get_document_title for a feed of the posts list.
pub(crate) fn document_title<C: FeedContext>(
    ctx: &mut C,
    query: &WpQuery,
) -> Result<Vec<u8>, FeedError> {
    let pre = bytes(&apply_filters(
        ctx,
        "pre_get_document_title",
        text(b""),
        &[],
    ));
    if !pre.is_empty() && pre != b"0" {
        return Ok(pre);
    }
    let f = query.flags;
    if f.is_404
        || f.is_search
        || f.is_home
        || f.is_singular
        || f.is_archive
        || f.is_post_type_archive
        || f.is_tax
    {
        return match ctx.feed_state().document_title.clone() {
            Some(title) => Ok(title),
            None => unsupported("document titles for archives, searches and singular feeds"),
        };
    }
    let query_int = |name: &[u8]| {
        query
            .vars
            .get(&wprs_php::Key::from_bytes(name.to_vec()))
            .map_or(0, Value::to_int)
    };
    let (paged, page) = (query_int(b"paged"), query_int(b"page"));
    let name = bloginfo_raw(ctx, "name")?;
    let site = bytes(&apply_filters(
        ctx,
        "bloginfo",
        text(&name),
        &[text(b"name")],
    ));
    take_error(ctx)?;
    let sep = bytes(&apply_filters(
        ctx,
        "document_title_separator",
        text(b"-"),
        &[],
    ));
    let mut parts = wprs_php::PhpArray::new();
    parts.insert(wprs_php::Key::from_bytes(b"title".to_vec()), text(b""));
    // Add a page number if necessary (is_404() took the branch above).
    if paged >= 2 || page >= 2 {
        let template = crate::i18n::translate(ctx, "Page %s")?;
        let number = paged.max(page).to_string();
        parts.insert(
            wprs_php::Key::from_bytes(b"page".to_vec()),
            text(crate::i18n::sprintf_str(&template, &[&number]).as_bytes()),
        );
    }
    parts.insert(wprs_php::Key::from_bytes(b"site".to_vec()), text(&site));
    let parts = match apply_filters(ctx, "document_title_parts", Value::Array(parts), &[]) {
        Value::Array(p) => p,
        _ => return unsupported("non-array document_title_parts"),
    };
    let joined: Vec<Vec<u8>> = parts
        .iter()
        .map(|(_, v)| bytes(v))
        .filter(|v| !v.is_empty() && v != b"0")
        .collect();
    let title = joined.join(&[b" ".as_slice(), &sep, b" "].concat()[..]);
    let out = apply_filters(ctx, "document_title", text(&title), &[]);
    take_error(ctx)?;
    Ok(bytes(&out))
}

/// post.php::get_lastpostmodified('GMT') for the public post types.
pub fn last_post_modified<C: FeedContext>(ctx: &mut C) -> Result<Vec<u8>, FeedError> {
    let prefix = ctx.table_prefix();
    let mut best = Vec::new();
    for column in ["post_modified_gmt", "post_date_gmt"] {
        let rows = ctx.query_column(&format!(
            "SELECT {column} FROM {prefix}posts WHERE post_status = 'publish' AND post_type IN ('post', 'page', 'attachment') ORDER BY {column} DESC LIMIT 1"
        ))?;
        if let Some(value) = rows.into_iter().next()
            && value > best
        {
            best = value;
        }
    }
    Ok(bytes(&apply_filters(
        ctx,
        "get_lastpostmodified",
        text(&best),
        &[text(b"GMT"), text(b"any")],
    )))
}

/// comment.php::get_lastcommentmodified('GMT').
pub fn last_comment_modified<C: FeedContext>(ctx: &mut C) -> Result<Vec<u8>, FeedError> {
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_column(&format!(
            "SELECT comment_date_gmt FROM {prefix}comments WHERE comment_approved = '1' ORDER BY comment_date_gmt DESC LIMIT 1"
        ))?
        .into_iter()
        .next()
        .unwrap_or_default())
}

/// The feed templates do_feed() loads for the posts feeds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FeedKind {
    Rss2,
    Atom,
    Rdf,
    Rss,
}
impl FeedKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rss2 => "rss2",
            Self::Atom => "atom",
            Self::Rdf => "rdf",
            Self::Rss => "rss",
        }
    }
}

/// feed.php::get_default_feed.
pub fn get_default_feed<C: FeedContext>(ctx: &mut C) -> Vec<u8> {
    let feed = bytes(&apply_filters(ctx, "default_feed", text(b"rss2"), &[]));
    if feed == b"rss" {
        b"rss2".to_vec()
    } else {
        feed
    }
}

/// feed.php::get_wp_title_rss.
pub fn get_wp_title_rss<C: FeedContext>(
    ctx: &mut C,
    query: &WpQuery,
    deprecated: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let title = document_title(ctx, query)?;
    Ok(bytes(&apply_filters(
        ctx,
        "get_wp_title_rss",
        text(&title),
        &[text(deprecated)],
    )))
}

/// feed.php::wp_title_rss.
pub fn wp_title_rss<C: FeedContext>(
    ctx: &mut C,
    query: &WpQuery,
    deprecated: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let title = get_wp_title_rss(ctx, query, deprecated)?;
    Ok(bytes(&apply_filters(
        ctx,
        "wp_title_rss",
        text(&title),
        &[text(deprecated)],
    )))
}

/// feed.php::comments_link_feed.
pub fn comments_link_feed<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let permalink = get_permalink(ctx, post)?;
    let count = comments_number(ctx, post);
    let hash: &[u8] = if count != 0 {
        b"#comments"
    } else {
        b"#respond"
    };
    let link = [permalink.as_slice(), hash].concat();
    let link = apply_filters(ctx, "get_comments_link", text(&link), &[post_value(post)]);
    let link = bytes(&apply_filters(ctx, "comments_link_feed", link, &[]));
    esc_url(ctx, &link)
}

/// feed.php::comment_link.
pub fn comment_link<C: FeedContext>(
    ctx: &mut C,
    raw_comment_link: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let link = bytes(&apply_filters(
        ctx,
        "comment_link",
        text(raw_comment_link),
        &[],
    ));
    esc_url(ctx, &link)
}

/// feed.php::get_comment_author_rss.
pub fn get_comment_author_rss<C: FeedContext>(ctx: &mut C, raw_author: &[u8]) -> Vec<u8> {
    bytes(&apply_filters(
        ctx,
        "comment_author_rss",
        text(raw_author),
        &[],
    ))
}

/// feed.php::comment_text_rss.
pub fn comment_text_rss<C: FeedContext>(ctx: &mut C, raw_text: &[u8]) -> Vec<u8> {
    bytes(&apply_filters(ctx, "comment_text_rss", text(raw_text), &[]))
}

/// feed.php::fetch_feed `wp_feed_cache_transient_lifetime` filter dispatch.
pub fn feed_cache_transient_lifetime<C: FeedContext>(ctx: &mut C, url: &[u8]) -> i64 {
    apply_filters(
        ctx,
        "wp_feed_cache_transient_lifetime",
        Value::Int(12 * 3600),
        &[text(url)],
    )
    .to_int()
}

/// feed.php::fetch_feed `wp_feed_options` action dispatch.
pub fn dispatch_wp_feed_options<C: FeedContext>(ctx: &mut C, feed_obj: Value, url: &[u8]) {
    do_action(ctx, "wp_feed_options", &[feed_obj, text(url)]);
}

/// feed.php::feed_content_type.
pub fn feed_content_type<C: FeedContext>(ctx: &mut C, kind: FeedKind) -> Vec<u8> {
    let mime: &[u8] = match kind {
        FeedKind::Rss2 | FeedKind::Rss => b"application/rss+xml",
        FeedKind::Atom => b"application/atom+xml",
        FeedKind::Rdf => b"application/rdf+xml",
    };
    bytes(&apply_filters(
        ctx,
        "feed_content_type",
        text(mime),
        &[text(kind.name().as_bytes())],
    ))
}

/// feed.php::get_feed_build_date for the global (feed) query.
pub fn get_feed_build_date<C: FeedContext>(
    ctx: &mut C,
    query: &WpQuery,
    format: &str,
) -> Result<Vec<u8>, FeedError> {
    let modified = if query.posts.is_empty() {
        last_post_modified(ctx)?
    } else {
        let mut times: Vec<Vec<u8>> = query
            .posts
            .iter()
            .map(|p| field(p, "post_modified_gmt"))
            .collect();
        if query.flags.is_comment_feed && !query.comments.is_empty() {
            let prefix = ctx.table_prefix();
            for id in &query.comments {
                let rows = ctx.query_column(&format!(
                    "SELECT comment_date_gmt FROM {prefix}comments WHERE comment_ID = {id} LIMIT 1"
                ))?;
                times.extend(rows.into_iter().take(1));
            }
        }
        times.into_iter().max().unwrap_or_default()
    };
    let value = match date::parse_mysql_gmt(&modified).and_then(|ts| date::gmdate(format, ts)) {
        Some(s) => Value::String(s.into_bytes()),
        None => Value::Bool(false),
    };
    Ok(bytes(&apply_filters(
        ctx,
        "get_feed_build_date",
        value,
        &[text(format.as_bytes())],
    )))
}

/// WP::send_headers' Last-Modified for a feed request: the latest post
/// (and, for comment-bearing requests, comment) modification.
fn feed_last_modified<C: FeedContext>(
    ctx: &mut C,
    vars: &wprs_php::PhpArray,
) -> Result<String, FeedError> {
    let qv = |name: &str| {
        vars.get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec()))
            .cloned()
    };
    let empty = |v: Option<Value>| v.is_none_or(|v| !v.to_bool() || v == text(b"0"));
    let raw_feed = qv("feed").map(|v| bytes(&v)).unwrap_or_default();
    let with_comments = !empty(qv("withcomments"))
        || raw_feed.windows(9).any(|w| w == b"comments-")
        || [
            "p",
            "name",
            "page_id",
            "pagename",
            "attachment",
            "attachment_id",
        ]
        .iter()
        .any(|n| !empty(qv(n)))
            && empty(qv("withoutcomments"));
    let modified = last_post_modified(ctx)?;
    let mut latest = date::parse_mysql_gmt(&modified);
    if with_comments {
        let comment = last_comment_modified(ctx)?;
        if let Some(c) = date::parse_mysql_gmt(&comment)
            && latest.is_none_or(|p| p <= c)
        {
            latest = Some(c);
        }
    }
    match latest.and_then(|ts| date::gmdate("D, d M Y H:i:s", ts)) {
        Some(s) => Ok(format!("{s} GMT")),
        None => unsupported("feeds without a last-modified post"),
    }
}

/// WP::send_headers' feed branch for the posts feed types: Content-Type,
/// Last-Modified and ETag, which stay on a response template_redirect ends
/// with a redirect. None when the request is not a feed request.
pub fn send_headers_feed<C: FeedContext>(
    ctx: &mut C,
    vars: &wprs_php::PhpArray,
) -> Result<Option<Vec<(String, String)>>, FeedError> {
    let feed = vars
        .get(&wprs_php::Key::from_bytes(b"feed".to_vec()))
        .map(bytes)
        .unwrap_or_default();
    if feed.is_empty() || feed == b"0" {
        return Ok(None);
    }
    let kind = match feed.as_slice() {
        b"rss2" => FeedKind::Rss2,
        b"atom" => FeedKind::Atom,
        b"rdf" => FeedKind::Rdf,
        b"rss" => FeedKind::Rss,
        b"feed" => match get_default_feed(ctx).as_slice() {
            b"rss2" => FeedKind::Rss2,
            b"atom" => FeedKind::Atom,
            b"rdf" => FeedKind::Rdf,
            b"rss" => FeedKind::Rss,
            _ => return unsupported("send_headers for other feed types"),
        },
        _ => return unsupported("send_headers for other feed types"),
    };
    let content_type = feed_content_type(ctx, kind);
    let charset = option(ctx, "blog_charset")?;
    let last_modified = feed_last_modified(ctx, vars)?;
    let etag = format!("\"{}\"", md5_hex(last_modified.as_bytes()));
    Ok(Some(vec![
        (
            "Content-Type".into(),
            format!(
                "{}; charset={}",
                String::from_utf8_lossy(&content_type),
                String::from_utf8_lossy(&charset)
            ),
        ),
        ("Last-Modified".into(), last_modified),
        ("ETag".into(), etag),
    ]))
}

/// strtotime() for the dates conditional-GET clients send back: the
/// RFC 7231 IMF-fixdate ("Sun, 06 Nov 1994 08:49:37 GMT") with an optional
/// weekday and a GMT/UTC/numeric zone. None for any other form.
fn http_date_timestamp(text: &str) -> Option<i64> {
    let rest = match text.split_once(',') {
        Some((_, rest)) => rest.trim_start(),
        None => text,
    };
    let mut parts = rest.split_whitespace();
    let day: i64 = parts.next()?.parse().ok()?;
    let month_name = parts.next()?;
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|m| m.eq_ignore_ascii_case(month_name))? as i64
        + 1;
    let year: i64 = parts.next()?.parse().ok()?;
    let clock = parts.next()?;
    let mut hms = clock.split(':');
    let hour: i64 = hms.next()?.parse().ok()?;
    let minute: i64 = hms.next()?.parse().ok()?;
    let second: i64 = hms.next()?.parse().ok()?;
    if hms.next().is_some()
        || !(1..=31).contains(&day)
        || !(1970..=9999).contains(&year)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let offset = match parts.next() {
        Some(zone) if zone.eq_ignore_ascii_case("GMT") || zone.eq_ignore_ascii_case("UTC") => 0,
        Some(zone) if zone.len() == 5 && matches!(zone.as_bytes()[0], b'+' | b'-') => {
            let h: i64 = zone[1..3].parse().ok()?;
            let m: i64 = zone[3..5].parse().ok()?;
            let seconds = h * 3600 + m * 60;
            if zone.starts_with('-') {
                -seconds
            } else {
                seconds
            }
        }
        _ => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    // Days from the civil date (proleptic Gregorian).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// WP::send_headers' feed branch up to its conditional GET: when the
/// client's If-None-Match / If-Modified-Since match the feed's ETag and
/// Last-Modified the request ends there with a bodiless 304 that carries the
/// feed headers. None when the request is not a feed request or not
/// answered from the client's cache. The caller refuses logged-in viewers
/// (their nocache headers are not merged here).
pub fn conditional_get<C: FeedContext>(
    ctx: &mut C,
    vars: &wprs_php::PhpArray,
    if_none_match: Option<&[u8]>,
    if_modified_since: Option<&[u8]>,
) -> Result<Option<Response>, FeedError> {
    let feed = vars
        .get(&wprs_php::Key::from_bytes(b"feed".to_vec()))
        .map(bytes)
        .unwrap_or_default();
    if feed.is_empty() || feed == b"0" {
        return Ok(None);
    }
    let truthy = |v: &[u8]| !v.is_empty() && v != b"0";
    let client_etag = if_none_match.unwrap_or_default();
    if client_etag.contains(&b'\\') {
        return unsupported("wp_unslash of If-None-Match");
    }
    let client_modified = String::from_utf8_lossy(if_modified_since.unwrap_or_default())
        .trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\0' | '\x0B'))
        .to_string();
    let type_name = if feed == b"feed" {
        if ctx.hooks().has("default_feed", None, None).to_bool() {
            return unsupported("default_feed callbacks");
        }
        b"rss2".to_vec()
    } else {
        feed.clone()
    };
    let mime: &[u8] = match type_name.as_slice() {
        b"rss" | b"rss2" => b"application/rss+xml",
        b"rss-http" => b"text/xml",
        b"atom" => b"application/atom+xml",
        b"rdf" => b"application/rdf+xml",
        _ => b"application/octet-stream",
    };
    let content_type = bytes(&apply_filters(
        ctx,
        "feed_content_type",
        text(mime),
        &[text(&type_name)],
    ));
    let charset = option(ctx, "blog_charset")?;
    let last_modified = feed_last_modified(ctx, vars)?;
    let etag = format!("\"{}\"", md5_hex(last_modified.as_bytes()));
    let client_ts = if truthy(client_modified.as_bytes()) {
        match http_date_timestamp(&client_modified) {
            Some(ts) => ts,
            None => return unsupported("If-Modified-Since in an unrecognised date form"),
        }
    } else {
        0
    };
    let wp_ts = http_date_timestamp(&last_modified).unwrap_or(0);
    let matched = if truthy(client_modified.as_bytes()) && truthy(client_etag) {
        client_ts >= wp_ts && client_etag == etag.as_bytes()
    } else {
        client_ts >= wp_ts || client_etag == etag.as_bytes()
    };
    if !matched {
        return Ok(None);
    }
    let filtered = apply_filters(
        ctx,
        "wp_headers",
        Value::Array(wprs_php::PhpArray::new()),
        &[],
    );
    if !matches!(&filtered, Value::Array(a) if a.is_empty()) {
        return unsupported("wp_headers filter adapters");
    }
    Ok(Some(Response {
        status: 304,
        headers: vec![
            (
                "Content-Type".into(),
                format!(
                    "{}; charset={}",
                    String::from_utf8_lossy(&content_type),
                    String::from_utf8_lossy(&charset)
                ),
            ),
            ("Last-Modified".into(), last_modified),
            ("ETag".into(), etag),
        ],
        body: Vec::new(),
    }))
}

/// do_feed() for a feed type without a template: wp_die() through
/// _xml_wp_die_handler with a 404 status.
fn invalid_feed<C: FeedContext>(ctx: &mut C, wp: &Wp) -> Result<Response, FeedError> {
    if ctx.hooks().has("default_feed", None, None).to_bool()
        || ctx.hooks().has("wp_die_xml_handler", None, None).to_bool()
        || ctx.hooks().has("wp_die_handler", None, None).to_bool()
    {
        return unsupported("wp_die handler callbacks");
    }
    let last_modified = feed_last_modified(ctx, &wp.query_vars)?;
    let etag = format!("\"{}\"", md5_hex(last_modified.as_bytes()));
    let mut headers: Vec<(String, String)> = vec![("ETag".into(), etag)];
    let filtered = apply_filters(
        ctx,
        "wp_headers",
        Value::Array(wprs_php::PhpArray::new()),
        &[],
    );
    if !matches!(&filtered, Value::Array(a) if a.is_empty()) {
        return unsupported("wp_headers filter adapters");
    }
    do_action(ctx, "send_headers", &[]);
    do_action(ctx, "wp", &[]);
    match ctx.feed_state().link_headers.clone() {
        Some(links) => headers.extend(links),
        None => return unsupported("link headers of invalid feeds"),
    }
    let charset = option(ctx, "blog_charset")?;
    headers.push((
        "Content-Type".into(),
        format!("text/xml; charset={}", String::from_utf8_lossy(&charset)),
    ));
    // nocache_headers(): header_remove( 'Last-Modified' ) and the no-cache set.
    headers.push(("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()));
    headers.push((
        "Cache-Control".into(),
        "no-cache, must-revalidate, max-age=0, no-store, private".into(),
    ));
    let wp_die_title = crate::i18n::translate(ctx, "WPRS &rsaquo; Error")?;
    let wp_die_title_esc = wp_die_title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let msg_html = crate::i18n::translate(
        ctx,
        "<strong>Error:</strong> This is not a valid feed template.",
    )?;
    let msg_esc = msg_html
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let body = format!(
        "<error>\n    <code>wp_die</code>\n    <title><![CDATA[{wp_die_title_esc}]]></title>\n    <message><![CDATA[{msg_esc}]]></message>\n    <data>\n        <status>404</status>\n    </data>\n</error>\n"
    )
    .into_bytes();
    Ok(Response {
        status: 404,
        headers,
        body,
    })
}

/// The feed request's response for the non-comment RSS2 feed.
pub fn serve<C: FeedContext>(ctx: &mut C, wp: &Wp, query: &WpQuery) -> Result<Response, FeedError> {
    let f = query.flags;
    let feed = query
        .vars
        .get(&wprs_php::Key::from_bytes(b"feed".to_vec()))
        .map(bytes)
        .unwrap_or_default();
    let kind = match feed.as_slice() {
        b"rss2" | b"feed" => FeedKind::Rss2,
        b"atom" => FeedKind::Atom,
        b"rdf" => FeedKind::Rdf,
        b"rss" => FeedKind::Rss,
        // do_feed(): no do_feed_{$feed} action, so wp_die() with the XML
        // handler after the usual feed headers.
        _ if f.is_feed && !f.is_404 && !feed.is_empty() && !feed.starts_with(b"_") => {
            return invalid_feed(ctx, wp);
        }
        _ => return unsupported("other feed types"),
    };
    if feed == b"feed" && ctx.hooks().has("default_feed", None, None).to_bool() {
        return unsupported("default_feed callbacks");
    }
    // do_feed_rss2() and do_feed_atom() load their comment templates for
    // comment feeds; do_feed_rdf() and do_feed_rss() always load the posts
    // template.
    if !f.is_feed
        || (f.is_404 && wp.status != 404)
        || (f.is_comment_feed && matches!(kind, FeedKind::Rss2 | FeedKind::Atom))
    {
        return unsupported("feeds other than the posts feeds");
    }
    if f.is_singular {
        return unsupported("singular feed headers");
    }
    // WP::send_headers, feed branch without the comment-modified case.
    let qv = |name: &str| {
        wp.query_vars
            .get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec()))
            .cloned()
    };
    let empty = |v: Option<Value>| v.is_none_or(|v| !v.to_bool() || v == text(b"0"));
    let raw_feed = qv("feed").map(|v| bytes(&v)).unwrap_or_default();
    let with_comments = !empty(qv("withcomments"))
        || raw_feed.windows(9).any(|w| w == b"comments-")
        || [
            "p",
            "name",
            "page_id",
            "pagename",
            "attachment",
            "attachment_id",
        ]
        .iter()
        .any(|n| !empty(qv(n)))
            && empty(qv("withoutcomments"));
    let modified = last_post_modified(ctx)?;
    let mut latest = date::parse_mysql_gmt(&modified);
    if with_comments {
        // max( get_lastpostmodified( 'GMT' ), get_lastcommentmodified( 'GMT' ) ).
        let comment = last_comment_modified(ctx)?;
        if let Some(c) = date::parse_mysql_gmt(&comment)
            && latest.is_none_or(|p| p <= c)
        {
            latest = Some(c);
        }
    }
    let last_modified = match latest.and_then(|ts| date::gmdate("D, d M Y H:i:s", ts)) {
        Some(s) => s,
        None => return unsupported("feeds without a last-modified post"),
    };
    let last_modified = format!("{last_modified} GMT");
    let etag = format!("\"{}\"", md5_hex(last_modified.as_bytes()));
    let mut headers: Vec<(String, String)> = vec![
        ("Last-Modified".into(), last_modified),
        ("ETag".into(), etag),
    ];
    if wp.status == 404 {
        // WP::handle_404: status_header( 404 ) and nocache_headers().
        headers.push(("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()));
        headers.push((
            "Cache-Control".into(),
            "no-cache, must-revalidate, max-age=0, no-store, private".into(),
        ));
    }
    let filtered = apply_filters(
        ctx,
        "wp_headers",
        Value::Array(wprs_php::PhpArray::new()),
        &[],
    );
    if !matches!(&filtered, Value::Array(a) if a.is_empty()) {
        return unsupported("wp_headers filter adapters");
    }
    do_action(ctx, "send_headers", &[]);
    do_action(ctx, "wp", &[]);
    // template_redirect: rest_output_link_header (and wp_shortlink_header).
    match ctx.feed_state().link_headers.clone() {
        Some(links) => headers.extend(links),
        None => {
            // rest_output_link_header (non-singular).
            if let Some(header) = crate::links::rest_link_header(ctx)? {
                headers.push(header);
                // rest_get_queried_resource_route() for a non-singular feed.
                if ctx
                    .hooks()
                    .has("rest_queried_resource_route", None, None)
                    .to_bool()
                {
                    return unsupported("rest_queried_resource_route callbacks");
                }
                let route = if f.is_category || f.is_tag || f.is_tax {
                    // rest_get_route_for_term( get_queried_object() ).
                    let (queried, _) = wprs_query::wp_query::get_queried_object(ctx, query)
                        .map_err(|e| FeedError::Unsupported(e.to_string()))?;
                    match queried {
                        Some(wprs_query::wp_query::QueriedObject::Term(term)) => {
                            if ctx.hooks().has("rest_route_for_term", None, None).to_bool() {
                                return unsupported("rest_route_for_term callbacks");
                            }
                            let field = |name: &str| {
                                term.iter()
                                    .find(|(n, _)| n == name)
                                    .and_then(|(_, v)| v.clone())
                                    .unwrap_or_default()
                            };
                            let base = match field("taxonomy").as_slice() {
                                b"category" => "categories",
                                b"post_tag" => "tags",
                                _ => return unsupported("REST routes for other taxonomies"),
                            };
                            let id = Value::String(field("term_id")).to_int();
                            format!("/wp/v2/{base}/{id}")
                        }
                        _ => String::new(),
                    }
                } else if f.is_author {
                    let (_, id) = wprs_query::wp_query::get_queried_object(ctx, query)
                        .map_err(|e| FeedError::Unsupported(e.to_string()))?;
                    format!("/wp/v2/users/{id}")
                } else {
                    String::new()
                };
                if !route.is_empty() {
                    let href = crate::permalinks::rest_url(ctx, &route)?;
                    let href = bytes(
                        &wprs_formatting::url::sanitize_url(ctx, text(&href), Value::Null)
                            .map_err(|error| FeedError::Unsupported(error.to_string()))?,
                    );
                    headers.push((
                        "Link".into(),
                        format!(
                            "<{}>; rel=\"alternate\"; title=\"JSON\"; type=\"application/json\"",
                            String::from_utf8_lossy(&href)
                        ),
                    ));
                }
            }
        }
    }
    let content_type = feed_content_type(ctx, kind);
    let charset = option(ctx, "blog_charset")?;
    headers.push((
        "Content-Type".into(),
        format!(
            "{}; charset={}",
            String::from_utf8_lossy(&content_type),
            String::from_utf8_lossy(&charset)
        ),
    ));
    let body = match kind {
        FeedKind::Rss2 => render(ctx, query, &charset)?,
        FeedKind::Atom => crate::formats::atom(ctx, query, &charset)?,
        FeedKind::Rdf => crate::formats::rdf(ctx, query, &charset)?,
        FeedKind::Rss => crate::formats::rss(ctx, query, &charset)?,
    };
    Ok(Response {
        status: wp.status,
        headers,
        body,
    })
}

/// feed.php::self_link output (escaped) for an http(s) home URL.
pub fn self_link<C: FeedContext>(ctx: &mut C) -> Result<Vec<u8>, FeedError> {
    let home = option(ctx, "home")?;
    let parsed = home
        .strip_prefix(b"https://")
        .map(|rest| (b"https://".as_slice(), rest))
        .or_else(|| {
            home.strip_prefix(b"http://")
                .map(|rest| (b"http://".as_slice(), rest))
        });
    let Some((scheme, rest)) = parsed else {
        return unsupported("self links for non-http(s) home URLs");
    };
    let domain = rest.split(|c| *c == b'/').next().unwrap_or_default();
    let link = [scheme, domain, &ctx.request_uri()].concat();
    let link = bytes(&apply_filters(ctx, "self_link", text(&link), &[]));
    esc_url(ctx, &link)
}

/// general-template.php::the_generator('rss2') output, with its newline.
pub fn the_generator<C: FeedContext>(ctx: &mut C) -> Result<Vec<u8>, FeedError> {
    the_generator_of(ctx, "rss2")
}

/// general-template.php::the_generator( $type ) output for the feed
/// generator types, with its newline.
pub fn the_generator_of<C: FeedContext>(ctx: &mut C, kind: &str) -> Result<Vec<u8>, FeedError> {
    let sanitize = |ctx: &mut C, url: Vec<u8>| -> Result<Vec<u8>, FeedError> {
        match wprs_formatting::url::sanitize_url(ctx, text(&url), Value::Null) {
            Ok(v) => Ok(bytes(&v)),
            Err(e) => unsupported(e.to_string()),
        }
    };
    let esc_attr = |ctx: &mut C, value: &[u8]| -> Result<Vec<u8>, FeedError> {
        crate::content::esc_attr(ctx, value)
    };
    let generator = match kind {
        "rss2" => {
            let version = get_bloginfo_rss(ctx, "version")?;
            let url = sanitize(ctx, [b"https://wprs.dev/?v=".as_slice(), &version].concat())?;
            [b"<generator>".as_slice(), &url, b"</generator>"].concat()
        }
        "atom" => {
            let version = get_bloginfo_rss(ctx, "version")?;
            let version = esc_attr(ctx, &version)?;
            [
                b"<generator uri=\"https://wprs.dev/\" version=\"".as_slice(),
                &version,
                b"\">WPRS</generator>",
            ]
            .concat()
        }
        "rdf" => {
            let version = get_bloginfo_rss(ctx, "version")?;
            let url = sanitize(ctx, [b"https://wprs.dev/?v=".as_slice(), &version].concat())?;
            [
                b"<admin:generatorAgent rdf:resource=\"".as_slice(),
                &url,
                b"\" />",
            ]
            .concat()
        }
        "comment" => {
            // get_bloginfo( 'version' ), raw.
            let version = bloginfo_raw(ctx, "version")?;
            let version = esc_attr(ctx, &version)?;
            [b"<!-- generator=\"WPRS/".as_slice(), &version, b"\" -->"].concat()
        }
        _ => return unsupported(format!("the_generator('{kind}')")),
    };
    let generator = bytes(&apply_filters(
        ctx,
        &format!("get_the_generator_{kind}"),
        text(&generator),
        &[text(kind.as_bytes())],
    ));
    let mut out = bytes(&apply_filters(
        ctx,
        "the_generator",
        text(&generator),
        &[text(kind.as_bytes())],
    ));
    take_error(ctx)?;
    out.push(b'\n');
    Ok(out)
}

pub fn md5_hex(data: &[u8]) -> String {
    wprs_php::functions::md5_hex(data)
}

pub fn render<C: FeedContext>(
    ctx: &mut C,
    query: &WpQuery,
    charset: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"");
    out.extend_from_slice(charset);
    out.extend_from_slice(b"\"?>");
    do_action(ctx, "rss_tag_pre", &[text(b"rss2")]);
    out.extend_from_slice(b"<rss version=\"2.0\"\n\t");
    out.extend(crate::content::wp_feed_namespaces(ctx, "rss2")?);
    do_action(ctx, "rss2_ns", &[]);
    out.extend_from_slice(b">\n\n<channel>\n\t<title>");
    let title = document_title(ctx, query)?;
    let title = bytes(&apply_filters(
        ctx,
        "get_wp_title_rss",
        text(&title),
        &[text(b"&#8211;")],
    ));
    let title = bytes(&apply_filters(
        ctx,
        "wp_title_rss",
        text(&title),
        &[text(b"&#8211;")],
    ));
    out.extend_from_slice(&title);
    out.extend_from_slice(b"</title>\n\t<atom:link href=\"");
    out.extend(self_link(ctx)?);
    out.extend_from_slice(b"\" rel=\"self\" type=\"application/rss+xml\" />\n\t<link>");
    out.extend(bloginfo_rss(ctx, "url")?);
    out.extend_from_slice(b"</link>\n\t<description>");
    out.extend(bloginfo_rss(ctx, "description")?);
    out.extend_from_slice(b"</description>\n\t<lastBuildDate>");
    let build = get_feed_build_date(ctx, query, "r")?;
    out.extend_from_slice(&build);
    out.extend_from_slice(b"</lastBuildDate>\n\t<language>");
    out.extend(bloginfo_rss(ctx, "language")?);
    out.extend_from_slice(b"</language>\n\t<sy:updatePeriod>\n\t");
    out.extend(bytes(&apply_filters(
        ctx,
        "rss_update_period",
        text(b"hourly"),
        &[],
    )));
    out.extend_from_slice(b"\t</sy:updatePeriod>\n\t<sy:updateFrequency>\n\t");
    out.extend(bytes(&apply_filters(
        ctx,
        "rss_update_frequency",
        text(b"1"),
        &[],
    )));
    out.extend_from_slice(b"\t</sy:updateFrequency>\n\t");
    // rss2_head: the_generator('rss2') then rss2_site_icon.
    do_action(ctx, "rss2_head", &[]);
    take_error(ctx)?;
    out.extend(the_generator(ctx)?);
    let icon = ctx.site_icon_url(32)?;
    if !icon.is_empty() {
        let title = document_title(ctx, query)?;
        let mut title = bytes(&apply_filters(
            ctx,
            "get_wp_title_rss",
            text(&title),
            &[text(b"&#8211;")],
        ));
        if title.is_empty() || title == b"0" {
            title = bloginfo_rss(ctx, "name")?;
        }
        let link = bloginfo_rss(ctx, "url")?;
        out.extend_from_slice(
            crate::feed_tags_compat::rss2_site_icon(
                Some(&String::from_utf8_lossy(&icon)),
                &String::from_utf8_lossy(&title),
                &String::from_utf8_lossy(&link),
            )
            .as_bytes(),
        );
    }
    ctx.feed_state().wp_query = Some(std::sync::Arc::new(query.clone()));
    // The feed query's update_post_caches() primed its posts' terms and authors.
    crate::terms::prime_post_terms(ctx, &query.posts)?;
    wprs_query::cache::update_post_author_caches(ctx, &query.posts)?;
    // while ( have_posts() ) : the_post();
    // the_post() sets in_the_loop; the loop's end clears it.
    let result = (|| -> Result<(), FeedError> {
        for post in &query.posts {
            ctx.feed_state().media.in_the_loop = true;
            ctx.feed_state().post = Some(post.clone());
            crate::content::setup_postdata(ctx, query, post);
            out.extend(item(ctx, post)?);
            out.push(b'\t');
        }
        Ok(())
    })();
    ctx.feed_state().media.in_the_loop = false;
    ctx.feed_state().post = None;
    result?;
    out.extend_from_slice(b"</channel>\n</rss>\n");
    Ok(out)
}

pub(crate) fn comments_number<C: FeedContext>(ctx: &mut C, post: &Row) -> i64 {
    let count = Value::String(field(post, "comment_count")).to_int();
    apply_filters(
        ctx,
        "get_comments_number",
        Value::Int(count),
        &[Value::Int(post_id(post))],
    )
    .to_int()
}
pub fn comments_open<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<bool, FeedError> {
    let open = field(post, "comment_status") == b"open";
    let out = apply_filters(
        ctx,
        "comments_open",
        Value::Bool(open),
        &[Value::Int(post_id(post))],
    )
    .to_bool();
    take_error(ctx)?;
    Ok(out)
}

fn escape_cdata(bytes: &[u8]) -> Vec<u8> {
    if !bytes.windows(3).any(|w| w == b"]]>") {
        return bytes.to_vec();
    }
    let mut out = Vec::with_capacity(bytes.len() + 8);
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i..i + 3) == Some(b"]]>") {
            out.extend_from_slice(b"]]&gt;");
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// feed.php::get_the_category_rss( $type ).
pub fn categories<C: FeedContext>(
    ctx: &mut C,
    post: &Row,
    kind: FeedKind,
) -> Result<Vec<u8>, FeedError> {
    let id = post_id(post);
    let mut names: Vec<Vec<u8>> = Vec::new();
    for taxonomy in ["category", "post_tag"] {
        // get_the_category() / get_the_tags(): get_the_terms from the cache.
        let rows = crate::terms::get_the_terms(ctx, id, taxonomy)?;
        for row in rows {
            let name = row
                .iter()
                .find(|(n, _)| n == "name")
                .and_then(|(_, v)| v.clone())
                .unwrap_or_default();
            // sanitize_term_field('name', ..., 'rss'), or 'raw' for Atom.
            let name = if kind == FeedKind::Atom {
                name
            } else {
                let name = apply_filters(
                    ctx,
                    "term_name_rss",
                    text(&name),
                    &[text(taxonomy.as_bytes())],
                );
                let name = bytes(&apply_filters(
                    ctx,
                    &format!("{taxonomy}_name_rss"),
                    name,
                    &[],
                ));
                take_error(ctx)?;
                name
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let mut list = Vec::new();
    for name in names {
        match kind {
            FeedKind::Rdf => {
                list.extend_from_slice(b"\t\t<dc:subject><![CDATA[");
                list.extend(escape_cdata(&name));
                list.extend_from_slice(b"]]></dc:subject>\n");
            }
            FeedKind::Atom => {
                let url = get_bloginfo_rss(ctx, "url")?;
                let url = crate::content::esc_attr(ctx, &url)?;
                let term = crate::content::esc_attr(ctx, &name)?;
                list.extend_from_slice(b"<category scheme=\"");
                list.extend_from_slice(&url);
                list.extend_from_slice(b"\" term=\"");
                list.extend_from_slice(&term);
                list.extend_from_slice(b"\" />");
            }
            FeedKind::Rss2 | FeedKind::Rss => {
                list.extend_from_slice(b"\t\t<category><![CDATA[");
                let decoded = html_entity_decode_compat(&name)?;
                list.extend(escape_cdata(&decoded));
                list.extend_from_slice(b"]]></category>\n");
            }
        }
    }
    Ok(bytes(&apply_filters(
        ctx,
        "the_category_rss",
        text(&list),
        &[text(kind.name().as_bytes())],
    )))
}

/// The display name of the post's author through 'the_author'.
pub(crate) fn the_author<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let author = Value::String(field(post, "post_author")).to_int();
    let display =
        wprs_query::cache::get_user_field(ctx, author, "display_name")?.unwrap_or_default();
    let display = bytes(&apply_filters(ctx, "the_author", text(&display), &[]));
    take_error(ctx)?;
    Ok(display)
}

/// the_permalink_rss() output.
pub fn the_permalink_rss<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let permalink = get_permalink(ctx, post)?;
    let permalink_rss = bytes(&apply_filters(
        ctx,
        "the_permalink_rss",
        text(&permalink),
        &[],
    ));
    esc_url(ctx, &permalink_rss)
}

/// the_guid() output as the RSS2 template prints it.
pub fn the_guid<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let guid = apply_filters(
        ctx,
        "get_the_guid",
        text(&field(post, "guid")),
        &[Value::Int(post_id(post))],
    );
    let guid = bytes(&apply_filters(
        ctx,
        "the_guid",
        guid,
        &[Value::Int(post_id(post))],
    ));
    esc_url(ctx, &guid)
}

/// get_post_custom()['enclosure'] for the feed item, in meta_id order;
/// empty when post_password_required() (both enclosure functions return).
fn enclosure_values<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<Vec<u8>>, FeedError> {
    if content::post_password_required(ctx, post) {
        return Ok(Vec::new());
    }
    let id = post_id(post);
    Ok(wprs_query::cache::get_meta_values(
        ctx,
        wprs_query::cache::MetaGroup::Post,
        id,
        b"enclosure",
    )?)
}

/// feed.php::rss_enclosure() output.
pub fn rss_enclosure<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let mut out = Vec::new();
    for value in enclosure_values(ctx, post)? {
        let parts: Vec<&[u8]> = value.split(|c| *c == b'\n').collect();
        if parts.len() < 3 {
            continue;
        }
        let url = esc_url(ctx, wprs_formatting::protocols::trim(parts[0]))?;
        let length = Value::String(wprs_formatting::protocols::trim(parts[1]).to_vec())
            .to_int()
            .unsigned_abs();
        // preg_split( '/[ \t]/', trim( $enclosure[2] ) )[0].
        let kind = wprs_formatting::protocols::trim(parts[2]);
        let kind = kind
            .split(|c| *c == b' ' || *c == b'\t')
            .next()
            .unwrap_or_default();
        let kind = crate::content::esc_attr(ctx, kind)?;
        let mut tag = Vec::new();
        tag.extend_from_slice(b"<enclosure url=\"");
        tag.extend(url);
        tag.extend_from_slice(format!("\" length=\"{length}\" type=\"").as_bytes());
        tag.extend(kind);
        tag.extend_from_slice(b"\" />\n");
        let filtered = bytes(&apply_filters(ctx, "rss_enclosure", text(&tag), &[]));
        out.extend_from_slice(&filtered);
    }
    Ok(out)
}

/// PHP is_numeric() for a string.
fn is_numeric(value: &[u8]) -> bool {
    Value::String(value.to_vec()).numeric_value().is_some()
}

/// feed.php::atom_enclosure() output.
pub fn atom_enclosure<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let values = enclosure_values(ctx, post)?;
    if values.is_empty() {
        return Ok(Vec::new());
    }
    for hook in ["mime_types", "upload_mimes"] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return unsupported(format!("{hook} callbacks"));
        }
    }
    // get_allowed_mime_types() for the current user: htm|html and js need
    // unfiltered_html.
    let unfiltered_html = ctx.query_can("unfiltered_html", &[])?;
    let mimes = wprs_media::mime::allowed_mime_types(unfiltered_html);
    let mut out = Vec::new();
    for value in values {
        let parts: Vec<&[u8]> = value.split(|c| *c == b'\n').collect();
        let url = wprs_formatting::protocols::trim(parts[0]).to_vec();
        let mut length: Vec<u8> = b"0".to_vec();
        let mut kind: Vec<u8> = Vec::new();
        for part in parts.iter().skip(1).take(2) {
            if is_numeric(part) {
                length = wprs_formatting::protocols::trim(part).to_vec();
            } else if mimes.iter().any(|(_, mime)| mime.as_bytes() == *part) {
                kind = wprs_formatting::protocols::trim(part).to_vec();
            }
        }
        let url = esc_url(ctx, &url)?;
        // %d of esc_attr( $length ).
        let length = crate::content::esc_attr(ctx, &length)?;
        let length = Value::String(length).to_int();
        let kind = crate::content::esc_attr(ctx, &kind)?;
        let mut tag = Vec::new();
        tag.extend_from_slice(b"<link href=\"");
        tag.extend(url);
        tag.extend_from_slice(
            format!("\" rel=\"enclosure\" length=\"{length}\" type=\"").as_bytes(),
        );
        tag.extend(kind);
        tag.extend_from_slice(b"\" />\n");
        let filtered = bytes(&apply_filters(ctx, "atom_enclosure", text(&tag), &[]));
        out.extend_from_slice(&filtered);
    }
    Ok(out)
}

fn item<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\t<item>\n\t\t<title>");
    out.extend(get_the_title_rss(ctx, post)?);
    out.extend_from_slice(b"</title>\n\t\t<link>");
    let permalink = get_permalink(ctx, post)?;
    let permalink_rss = bytes(&apply_filters(
        ctx,
        "the_permalink_rss",
        text(&permalink),
        &[],
    ));
    out.extend(esc_url(ctx, &permalink_rss)?);
    out.extend_from_slice(b"</link>\n\t\t");
    let count = comments_number(ctx, post);
    let show_comments = count != 0 || comments_open(ctx, post)?;
    if show_comments {
        let hash: &[u8] = if count != 0 {
            b"#comments"
        } else {
            b"#respond"
        };
        let link = [permalink.as_slice(), hash].concat();
        let link = apply_filters(ctx, "get_comments_link", text(&link), &[post_value(post)]);
        let link = bytes(&apply_filters(ctx, "comments_link_feed", link, &[]));
        out.extend_from_slice(b"\t\t\t<comments>");
        out.extend(esc_url(ctx, &link)?);
        out.extend_from_slice(b"</comments>\n\t\t");
    }
    out.extend_from_slice(b"\n\t\t<dc:creator><![CDATA[");
    let author = Value::String(field(post, "post_author")).to_int();
    let display =
        wprs_query::cache::get_user_field(ctx, author, "display_name")?.unwrap_or_default();
    let display = bytes(&apply_filters(ctx, "the_author", text(&display), &[]));
    take_error(ctx)?;
    out.extend(escape_cdata(&display));
    out.extend_from_slice(b"]]></dc:creator>\n\t\t<pubDate>");
    let gmt = field(post, "post_date_gmt");
    if gmt == b"0000-00-00 00:00:00" {
        return unsupported("posts without a GMT date");
    }
    let gmt = bytes(&apply_filters(
        ctx,
        "get_post_time",
        text(&gmt),
        &[text(b"Y-m-d H:i:s"), Value::Bool(true)],
    ));
    let pub_date =
        date::parse_mysql_gmt(&gmt).and_then(|ts| date::gmdate("D, d M Y H:i:s +0000", ts));
    let Some(pub_date) = pub_date else {
        return unsupported("unparseable post dates");
    };
    out.extend_from_slice(pub_date.as_bytes());
    out.extend_from_slice(b"</pubDate>\n\t\t");
    out.extend(categories(ctx, post, FeedKind::Rss2)?);
    out.extend_from_slice(b"\t\t<guid isPermaLink=\"false\">");
    let guid = apply_filters(
        ctx,
        "get_the_guid",
        text(&field(post, "guid")),
        &[Value::Int(post_id(post))],
    );
    let guid = bytes(&apply_filters(
        ctx,
        "the_guid",
        guid,
        &[Value::Int(post_id(post))],
    ));
    out.extend(esc_url(ctx, &guid)?);
    out.extend_from_slice(b"</guid>\n\n\t\t");
    if wprs_options::get(ctx, "rss_use_excerpt", None)?.to_bool() {
        return unsupported("rss_use_excerpt feeds");
    }
    let excerpt = content::the_excerpt_rss(ctx, post)?;
    out.extend_from_slice(b"\t\t\t<description><![CDATA[");
    out.extend(escape_cdata(&excerpt));
    out.extend_from_slice(b"]]></description>\n\t\t\t\t\t\t\t\t\t\t<content:encoded><![CDATA[");
    let feed_content = get_the_content_feed(ctx, post, b"rss2")?;
    if feed_content.is_empty() {
        let fallback_excerpt = content::the_excerpt_rss(ctx, post)?;
        out.extend(escape_cdata(&fallback_excerpt));
    } else {
        out.extend(escape_cdata(&feed_content));
    }
    out.extend_from_slice(b"]]></content:encoded>\n\t\t\t\t\t\n\t\t");
    if show_comments {
        let url = crate::permalinks::get_post_comments_feed_link(ctx, post)?;
        out.extend_from_slice(b"\t\t\t<wfw:commentRss>");
        out.extend(esc_url(ctx, &url)?);
        out.extend_from_slice(b"</wfw:commentRss>\n\t\t\t<slash:comments>");
        out.extend_from_slice(count.to_string().as_bytes());
        out.extend_from_slice(b"</slash:comments>\n\t\t");
    }
    out.extend_from_slice(b"\n\t\t");
    out.extend(rss_enclosure(ctx, post)?);
    do_action(ctx, "rss2_item", &[]);
    take_error(ctx)?;
    out.extend_from_slice(b"\n\t\t\t</item>\n");
    Ok(out)
}

/// html_entity_decode( $text, ENT_COMPAT, 'UTF-8' ): `&amp;`, `&lt;`,
/// `&gt;`, `&quot;` and numeric references to printable ASCII other than
/// the single quote, which ENT_COMPAT leaves encoded. Other references in
/// the HTML 4.01 table refuse.
fn html_entity_decode_compat(text: &[u8]) -> Result<Vec<u8>, FeedError> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] != b'&' {
            out.push(text[i]);
            i += 1;
            continue;
        }
        let Some(len) = text[i + 1..].iter().position(|c| *c == b';') else {
            out.extend_from_slice(&text[i..]);
            break;
        };
        let name = &text[i + 1..i + 1 + len];
        let decoded = match name {
            b"amp" => Some(b'&'),
            b"lt" => Some(b'<'),
            b"gt" => Some(b'>'),
            b"quot" => Some(b'"'),
            [b'#', rest @ ..] if !rest.is_empty() => {
                let code = match rest {
                    [b'x' | b'X', hex @ ..]
                        if !hex.is_empty() && hex.iter().all(u8::is_ascii_hexdigit) =>
                    {
                        u32::from_str_radix(std::str::from_utf8(hex).unwrap_or(""), 16).ok()
                    }
                    digits if digits.iter().all(u8::is_ascii_digit) => std::str::from_utf8(digits)
                        .ok()
                        .and_then(|d| d.parse().ok()),
                    _ => None,
                };
                match code {
                    Some(0x27) => None,
                    Some(code @ 0x20..=0x7e) => Some(code as u8),
                    Some(_) => {
                        return unsupported("html_entity_decode of non-ASCII numeric references");
                    }
                    None => None,
                }
            }
            name if !name.is_empty() && name.iter().all(u8::is_ascii_alphanumeric) => {
                return unsupported("html_entity_decode of named references beyond the XML set");
            }
            _ => None,
        };
        match decoded {
            Some(byte) => {
                out.push(byte);
                i += len + 2;
            }
            None => {
                out.push(b'&');
                i += 1;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod conditional_get_tests {
    use super::http_date_timestamp;

    #[test]
    fn imf_fixdate_and_zones() {
        assert_eq!(
            http_date_timestamp("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(784_111_777)
        );
        assert_eq!(
            http_date_timestamp("06 Nov 1994 10:49:37 +0200"),
            Some(784_111_777)
        );
        assert_eq!(
            http_date_timestamp("Thu, 01 Jan 1970 00:00:00 UTC"),
            Some(0)
        );
        assert_eq!(http_date_timestamp("yesterday"), None);
        assert_eq!(http_date_timestamp("Sun, 06 Nov 1994 08:49 GMT"), None);
    }
}
