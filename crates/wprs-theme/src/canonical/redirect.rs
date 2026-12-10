//! canonical.php::redirect_canonical for sites with pretty permalinks.
use crate::{ThemeContext, ThemeError};
use wprs_feeds::permalinks as pl;
use wprs_feeds::{FeedContext, Response, content};
use wprs_formatting::query_arg::add_query_arg;
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;
use wprs_query::wp_query::{QueriedObject, WpQuery, post_field, post_id};

fn text(value: &[u8]) -> Value {
    Value::String(value.to_vec())
}
fn unsupported<T>(part: &str) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}
fn string(value: Value) -> Result<Vec<u8>, ThemeError> {
    match value {
        Value::String(s) => Ok(s),
        Value::Bool(false) | Value::Null => Ok(Vec::new()),
        _ => unsupported("canonical filter string coercion"),
    }
}

#[derive(Clone, Default, Debug)]
struct Url {
    scheme: Vec<u8>,
    host: Vec<u8>,
    port: Vec<u8>,
    path: Vec<u8>,
    query: Vec<u8>,
}

/// parse_url for an absolute http(s) URL (fragment dropped).
fn parse_url(url: &[u8]) -> Url {
    let mut out = Url::default();
    let mut rest = url;
    if let Some(at) = rest.windows(3).position(|w| w == b"://") {
        out.scheme = rest[..at].to_vec();
        rest = &rest[at + 3..];
        let end = rest
            .iter()
            .position(|c| matches!(c, b'/' | b'?' | b'#'))
            .unwrap_or(rest.len());
        let authority = &rest[..end];
        match authority.iter().rposition(|c| *c == b':') {
            Some(i)
                if authority[i + 1..].iter().all(u8::is_ascii_digit) && i + 1 < authority.len() =>
            {
                out.host = authority[..i].to_vec();
                out.port = authority[i + 1..].to_vec();
            }
            _ => out.host = authority.to_vec(),
        }
        rest = &rest[end..];
    }
    if let Some(at) = rest.iter().position(|c| *c == b'#') {
        rest = &rest[..at];
    }
    match rest.iter().position(|c| *c == b'?') {
        Some(at) => {
            out.path = rest[..at].to_vec();
            out.query = rest[at + 1..].to_vec();
        }
        None => out.path = rest.to_vec(),
    }
    out
}

fn remove_args<C: FeedContext>(
    ctx: &mut C,
    keys: &[&str],
    query: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let args: Vec<(Vec<u8>, Value)> = keys
        .iter()
        .map(|k| (k.as_bytes().to_vec(), Value::Bool(false)))
        .collect();
    add_query_arg(ctx, &args, query).map_err(|e| ThemeError::Unsupported(e.0.into()))
}

/// canonical.php::_remove_qs_args_if_not_in_url.
pub fn remove_if_not_in_url<C: FeedContext>(
    ctx: &mut C,
    query: &[u8],
    keys: &[&str],
    url: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let parsed = parse_url(url);
    if parsed.query.is_empty() {
        return remove_args(ctx, keys, query);
    }
    let Some(args) = wprs_php::functions::parse_str(&parsed.query) else {
        return unsupported("array canonical query arguments");
    };
    let mut query = query.to_vec();
    for k in keys {
        if args.get(&Key::from_bytes(k.as_bytes().to_vec())).is_none() {
            query = remove_args(ctx, &[k], &query)?;
        }
    }
    Ok(query)
}

fn var<'a>(main: &'a WpQuery, name: &str) -> Option<&'a Value> {
    main.vars.get(&Key::from_bytes(name.as_bytes().to_vec()))
}
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !(s.is_empty() || s == b"0"),
        Some(v) => v.to_bool(),
    }
}
fn var_int(main: &WpQuery, name: &str) -> i64 {
    var(main, name).map_or(0, Value::to_int)
}
fn var_bytes(main: &WpQuery, name: &str) -> Vec<u8> {
    match var(main, name) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Int(n)) => n.to_string().into_bytes(),
        _ => Vec::new(),
    }
}
fn get_has(get: &PhpArray, name: &str) -> bool {
    truthy(get.get(&Key::from_bytes(name.as_bytes().to_vec())))
}

fn load_post<C: FeedContext>(ctx: &mut C, id: i64) -> Result<Option<Row>, ThemeError> {
    Ok(wprs_query::cache::get_post(ctx, id)?)
}

/// post.php::is_post_publicly_viewable given get_post_status( $post ).
pub(crate) fn publicly_viewable<C: FeedContext>(
    ctx: &mut C,
    post: &Row,
    status: &[u8],
) -> Result<bool, ThemeError> {
    for filter in ["is_post_type_viewable", "is_post_status_viewable"] {
        if ctx.hooks().has(filter, None, None).to_bool() {
            return unsupported("is_post_*_viewable filter callbacks");
        }
    }
    let kind = post_field(post, "post_type").unwrap_or_default();
    // Core statuses are _builtin with publicly_queryable unset, so
    // is_post_status_viewable reduces to `public`, never for trash.
    Ok(wprs_model::registry::post_type(kind)
        .is_some_and(wprs_model::registry::is_post_type_viewable)
        && wprs_model::registry::post_status(status).is_some_and(|s| s.public && s.name != "trash"))
}

type Queried = (Option<QueriedObject>, i64);

/// WP_Query::get_queried_object(), computed on first use like the source's
/// lazily filled `$queried_object`.
fn queried<'a, C: FeedContext>(
    ctx: &mut C,
    main: &WpQuery,
    cache: &'a mut Option<Queried>,
) -> Result<&'a Queried, ThemeError> {
    if cache.is_none() {
        *cache = Some(wprs_query::wp_query::get_queried_object(ctx, main)?);
    }
    Ok(cache.as_ref().expect("queried object cache"))
}

/// WP_Query::is_front_page(); is_page( page_on_front ) reads the queried
/// object only when the query is a page.
fn is_front_page<C: FeedContext>(
    ctx: &mut C,
    main: &WpQuery,
    cache: &mut Option<Queried>,
) -> Result<bool, ThemeError> {
    let show = wprs_options::get(ctx, "show_on_front", None)?;
    if show == text(b"posts") && main.flags.is_home {
        return Ok(true);
    }
    let front = wprs_options::get(ctx, "page_on_front", None)?;
    if show != text(b"page") || !front.to_bool() || !main.flags.is_page {
        return Ok(false);
    }
    let front = front.to_int();
    Ok(queried(ctx, main, cache)?.1 == front)
}

/// category.php::get_category_by_path( $path ) with a full match: the
/// category's term ID, or None.
fn get_category_by_path<C: ThemeContext>(
    ctx: &mut C,
    path: &[u8],
) -> Result<Option<i64>, ThemeError> {
    for hook in [
        "get_terms_args",
        "get_terms",
        "terms_clauses",
        "get_term",
        "get_category",
    ] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return unsupported("get_category_by_path term filters");
        }
    }
    let sanitize = |ctx: &mut C, title: &[u8]| -> Result<Vec<u8>, ThemeError> {
        wprs_formatting::slug::sanitize_title::<C, std::convert::Infallible>(ctx, title, b"")
            .map_err(|e| ThemeError::Unsupported(format!("sanitize_title: {e:?}")))
    };
    let encoded = wprs_formatting::query_arg::rawurlencode(&wprs_php::functions::urldecode(path));
    let encoded = String::from_utf8_lossy(&encoded)
        .replace("%2F", "/")
        .replace("%20", " ");
    let paths = format!("/{}", encoded.trim_matches('/'));
    let leaf = paths.rsplit('/').next().unwrap_or_default();
    let leaf = sanitize(ctx, leaf.as_bytes())?;
    let mut full_path = Vec::new();
    for dir in paths.split('/') {
        if !dir.is_empty() {
            full_path.push(b'/');
        }
        full_path.extend(sanitize(ctx, dir.as_bytes())?);
    }
    let p = ctx.table_prefix();
    let slug = String::from_utf8(wprs_db::esc_sql(&leaf))
        .map_err(|_| ThemeError::Unsupported("non-UTF-8 category slugs".into()))?;
    let rows = ctx.query_rows(&format!(
        "SELECT t.term_id, t.slug, tt.parent FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('category') AND t.slug IN ('{slug}') ORDER BY t.name ASC"
    ))?;
    let int = |row: &Row, name: &str| {
        Value::String(post_field(row, name).unwrap_or_default().to_vec()).to_int()
    };
    for category in &rows {
        let mut path = [b"/".as_slice(), &leaf].concat();
        let (mut id, mut parent) = (int(category, "term_id"), int(category, "parent"));
        let mut depth = 0;
        while parent != 0 && parent != id {
            depth += 1;
            if depth > 64 {
                return unsupported("cyclic category parents");
            }
            let Some(row) = ctx
                .query_rows(&format!(
                    "SELECT t.term_id, t.slug, tt.parent FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy = 'category' AND t.term_id = {parent} LIMIT 1"
                ))?
                .into_iter()
                .next()
            else {
                return unsupported("get_category_by_path with a missing parent");
            };
            path = [
                b"/".as_slice(),
                post_field(&row, "slug").unwrap_or_default(),
                &path,
            ]
            .concat();
            (id, parent) = (int(&row, "term_id"), int(&row, "parent"));
        }
        if path == full_path {
            return Ok(Some(int(category, "term_id")));
        }
    }
    Ok(None)
}

/// post.php::get_post_status for a loaded post row.
fn get_post_status<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, ThemeError> {
    let kind = post_field(post, "post_type").unwrap_or_default();
    let mut status = post_field(post, "post_status").unwrap_or_default().to_vec();
    if kind == b"attachment" && status == b"inherit" {
        let parent =
            Value::String(post_field(post, "post_parent").unwrap_or_default().to_vec()).to_int();
        let parent_post = if parent == 0 {
            None
        } else {
            load_post(ctx, parent)?
        };
        status = match parent_post {
            None => b"publish".to_vec(),
            Some(_) if post_id(post) == parent => b"publish".to_vec(),
            Some(parent_post) => {
                if get_post_status(ctx, &parent_post)? == b"trash" {
                    let p = ctx.table_prefix();
                    let rows = ctx.query_rows(&format!(
                        "SELECT meta_value FROM {p}postmeta WHERE post_id = {parent} AND meta_key = '_wp_trash_meta_status' ORDER BY meta_id ASC LIMIT 1"
                    ))?;
                    // get_post_meta( ..., true ): first value, or '' when absent.
                    let value = match rows.first().and_then(|row| post_field(row, "meta_value")) {
                        Some(stored) => wprs_php::storage::decode_stored(stored),
                        None => text(b""),
                    };
                    match value {
                        v if !v.to_bool() => b"publish".to_vec(),
                        Value::String(s) => s,
                        _ => return unsupported("non-string trash status meta"),
                    }
                } else {
                    get_post_status(ctx, &parent_post)?
                }
            }
        };
    } else if kind == b"attachment"
        && !matches!(status.as_slice(), b"private" | b"trash" | b"auto-draft")
    {
        status = b"publish".to_vec();
    }
    string(apply_filters(
        ctx,
        "get_post_status",
        text(&status),
        &[content::post_value(post)],
    ))
}

/// canonical.php::redirect_guess_404_permalink.
pub fn redirect_guess_404_permalink<C: FeedContext>(
    ctx: &mut C,
    main: &WpQuery,
) -> Result<Option<Vec<u8>>, ThemeError> {
    if matches!(
        apply_filters(
            ctx,
            "do_redirect_guess_404_permalink",
            Value::Bool(true),
            &[]
        ),
        Value::Bool(false)
    ) {
        return Ok(None);
    }
    let pre = apply_filters(ctx, "pre_redirect_guess_404_permalink", Value::Null, &[]);
    if !matches!(pre, Value::Null) {
        return match pre {
            Value::Bool(false) => Ok(None),
            other => Ok(Some(other.to_string_bytes())),
        };
    }
    let name = var_bytes(main, "name");
    if name.is_empty() || name == b"0" {
        return Ok(None);
    }
    let types: Vec<&str> = wprs_model::registry::POST_TYPES
        .iter()
        .filter(|t| !t.exclude_from_search && wprs_model::registry::is_post_type_viewable(t))
        .map(|t| t.name)
        .collect();
    let quote = |b: &[u8]| -> Result<String, ThemeError> {
        String::from_utf8(wprs_db::esc_sql(b))
            .map(|s| format!("'{s}'"))
            .map_err(|_| ThemeError::Unsupported("non-UTF-8 canonical SQL".into()))
    };
    let strict_guess = apply_filters(
        ctx,
        "strict_redirect_guess_404_permalink",
        Value::Bool(false),
        &[],
    )
    .to_bool();
    let mut r#where = if strict_guess {
        format!("post_name = {}", quote(&name)?)
    } else {
        let mut like = Vec::new();
        for c in &name {
            if matches!(c, b'%' | b'_' | b'\\') {
                like.push(b'\\');
            }
            like.push(*c);
        }
        like.extend(b"%");
        format!("post_name LIKE {}", quote(&like)?)
    };
    match var(main, "post_type") {
        Some(Value::Array(arr)) if !arr.is_empty() => {
            let mut matched = Vec::new();
            for (_, v) in arr.iter() {
                let pt = v.to_string_bytes();
                if let Some(&t) = types.iter().find(|t| t.as_bytes() == pt.as_slice()) {
                    matched.push(format!("'{t}'"));
                }
            }
            if matched.is_empty() {
                return Ok(None);
            }
            r#where += &format!(" AND post_type IN ({})", matched.join(", "));
        }
        _ => {
            let post_type = var_bytes(main, "post_type");
            if !post_type.is_empty() && post_type != b"0" {
                if !types.iter().any(|t| t.as_bytes() == post_type.as_slice()) {
                    return Ok(None);
                }
                r#where += &format!(" AND post_type = {}", quote(&post_type)?);
            } else {
                let list: Vec<String> = types.iter().map(|t| format!("'{t}'")).collect();
                r#where += &format!(" AND post_type IN ({})", list.join(", "));
            }
        }
    }
    for (name, function) in [
        ("year", "YEAR(post_date)"),
        ("monthnum", "MONTH(post_date)"),
        ("day", "DAYOFMONTH(post_date)"),
    ] {
        let value = var_int(main, name);
        if value != 0 {
            r#where += &format!(" AND {function} = {value}");
        }
    }
    let p = ctx.table_prefix();
    let rows = ctx.query_rows(&format!(
        "SELECT ID FROM {p}posts WHERE {} AND post_status IN ('publish')",
        r#where
    ))?;
    let Some(first) = rows.first() else {
        return Ok(None);
    };
    let id = Value::String(post_field(first, "ID").unwrap_or_default().to_vec()).to_int();
    let Some(post) = load_post(ctx, id)? else {
        return Ok(None);
    };
    if truthy(var(main, "feed")) {
        let feed_str = String::from_utf8_lossy(&var_bytes(main, "feed")).into_owned();
        return Ok(Some(pl::get_post_comments_feed_link_for(
            ctx, &post, &feed_str,
        )?));
    }
    let page = var_int(main, "page");
    if page > 1 {
        let link = pl::trailingslashit(pl::get_permalink(ctx, &post)?);
        let tail = pl::user_trailingslashit(ctx, page.to_string().into_bytes(), "single_paged")?;
        return Ok(Some([link, tail].concat()));
    }
    Ok(Some(pl::get_permalink(ctx, &post)?))
}

/// canonical.php::wp_redirect_admin_locations: returns the redirect target URL
/// when `is_404 && using_permalinks()` and `request_uri` matches an admin or
/// login shorthand path, or `None` otherwise.
pub fn wp_redirect_admin_locations<C: FeedContext>(
    ctx: &mut C,
    is_404: bool,
    request_uri: &[u8],
) -> Result<Option<Vec<u8>>, ThemeError> {
    let rw = pl::rewrite(ctx)?;
    if !(is_404 && rw.using_permalinks()) {
        return Ok(None);
    }
    let relative_path = |base_url: &[u8], suffix: &str| -> Vec<u8> {
        let mut url = base_url.to_vec();
        if !suffix.is_empty() {
            while url.ends_with(b"/") {
                url.pop();
            }
            url.push(b'/');
            url.extend_from_slice(suffix.trim_start_matches('/').as_bytes());
        }
        // set_url_scheme( $url, 'relative' ): strip scheme://authority
        if let Some(pos) = url.windows(2).position(|w| w == b"//") {
            let after_slashes = &url[pos + 2..];
            if let Some(slash) = after_slashes.iter().position(|&b| b == b'/') {
                after_slashes[slash..].to_vec()
            } else {
                Vec::new()
            }
        } else {
            url
        }
    };
    let home = wprs_options::get(ctx, "home", None)
        .map_err(wprs_feeds::FeedError::from)?
        .to_string_bytes();
    let siteurl = wprs_options::get(ctx, "siteurl", None)
        .map_err(wprs_feeds::FeedError::from)?
        .to_string_bytes();
    let trimmed = pl::untrailingslashit(request_uri.to_vec());
    let admins = [
        relative_path(&home, "wp-admin"),
        relative_path(&home, "dashboard"),
        relative_path(&home, "admin"),
        relative_path(&siteurl, "dashboard"),
        relative_path(&siteurl, "admin"),
    ];
    if admins.iter().any(|p| p == &trimmed) {
        return Ok(Some(wprs_feeds::links::admin_url(ctx, b"")?));
    }
    let logins = [
        relative_path(&home, "wp-login.php"),
        relative_path(&home, "login.php"),
        relative_path(&home, "login"),
        relative_path(&siteurl, "login"),
    ];
    if logins.iter().any(|p| p == &trimmed) {
        let mut login_url = siteurl;
        while login_url.ends_with(b"/") {
            login_url.pop();
        }
        login_url.extend_from_slice(b"/wp-login.php");
        let login_url = apply_filters(
            ctx,
            "site_url",
            Value::String(login_url),
            &[text(b"wp-login.php"), text(b"login"), Value::Null],
        )
        .to_string_bytes();
        let login_url = apply_filters(
            ctx,
            "login_url",
            Value::String(login_url),
            &[text(b""), Value::Bool(false)],
        )
        .to_string_bytes();
        return Ok(Some(login_url));
    }
    Ok(None)
}

fn checkdate(month: i64, day: i64, year: i64) -> bool {
    if !(1..=12).contains(&month) || !(1..=32767).contains(&year) || day < 1 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    day <= days
}

/// preg_replace for a fixed-suffix pattern: removes one trailing match of
/// `/<name>/?[0-9]+?(/+)?$` style endings handled by the callers.
fn strip_suffix_pagination(path: &[u8], base: &str) -> Option<Vec<u8>> {
    // "#/$base/?[0-9]+?(/+)?$#"
    let mut end = path.len();
    while end > 0 && path[end - 1] == b'/' {
        end -= 1;
    }
    let mut digits = end;
    while digits > 0 && path[digits - 1].is_ascii_digit() {
        digits -= 1;
    }
    if digits == end {
        return None;
    }
    let mut cut = digits;
    if cut > 0 && path[cut - 1] == b'/' {
        cut -= 1;
    }
    let b = base.as_bytes();
    if cut > b.len() && &path[cut - b.len()..cut] == b && path[cut - b.len() - 1] == b'/' {
        let mut out = path[..cut - b.len()].to_vec();
        out.push(b'/');
        return Some(out);
    }
    None
}

/// "#/(comments/?)?(feed|rss2?|rdf|atom)(/+|$)#" anywhere at the end.
fn strip_feed_suffix(path: &[u8]) -> Option<Vec<u8>> {
    let mut end = path.len();
    while end > 0 && path[end - 1] == b'/' {
        end -= 1;
    }
    for word in [&b"feed"[..], b"rss2", b"rss", b"rdf", b"atom"] {
        if end > word.len()
            && &path[end - word.len()..end] == word
            && path[end - word.len() - 1] == b'/'
        {
            let mut start = end - word.len() - 1;
            // optional "comments/"
            let before = &path[..start];
            let trimmed_len = before.len();
            let mut cut = start;
            for pre in [&b"/comments/"[..], b"/comments"] {
                if trimmed_len >= pre.len() && before.ends_with(pre) {
                    cut = trimmed_len - pre.len();
                    break;
                }
            }
            if cut != start {
                start = cut;
            }
            let mut out = path[..start].to_vec();
            out.push(b'/');
            return Some(out);
        }
    }
    None
}

/// "#/{$base}-[0-9]+(/+)?$#".
fn strip_comment_page(path: &[u8], base: &str) -> Option<Vec<u8>> {
    let mut end = path.len();
    while end > 0 && path[end - 1] == b'/' {
        end -= 1;
    }
    let mut digits = end;
    while digits > 0 && path[digits - 1].is_ascii_digit() {
        digits -= 1;
    }
    if digits == end || digits == 0 || path[digits - 1] != b'-' {
        return None;
    }
    let cut = digits - 1;
    let b = base.as_bytes();
    if cut > b.len() && &path[cut - b.len()..cut] == b && path[cut - b.len() - 1] == b'/' {
        let mut out = path[..cut - b.len()].to_vec();
        out.push(b'/');
        return Some(out);
    }
    None
}

/// canonical.php::redirect_canonical( null, true ) for plain and pretty
/// permalinks; the `$wp_rewrite->using_permalinks()` branch is skipped on
/// plain permalinks, as in the source.
pub fn redirect_canonical<C: ThemeContext>(
    ctx: &mut C,
    main: &mut WpQuery,
) -> Result<Option<Response>, ThemeError> {
    // Outside wp-admin, a published post needs no preview without a valid
    // preview nonce: $wp_query->is_preview = false. A preview_id and
    // preview_nonce pair that reaches here is valid: _show_post_preview()
    // already died on an invalid one.
    if main.flags.is_preview && var_int(main, "p") != 0 {
        let id = var_int(main, "p");
        if let Some(post) = load_post(ctx, id)?
            && get_post_status(ctx, &post)? == b"publish"
        {
            let get = crate::comments::get_params(ctx)?;
            let isset = |name: &str| {
                get.get(&Key::from_bytes(name.as_bytes().to_vec()))
                    .is_some_and(|v| !matches!(v, Value::Null))
            };
            if !(isset("preview_id") && isset("preview_nonce")) {
                main.flags.is_preview = false;
            }
        }
    }
    let main: &WpQuery = main;
    let f = main.flags;
    if f.is_admin || f.is_search || f.is_preview || f.is_trackback || f.is_favicon {
        return Ok(None);
    }
    let host = ctx.request_host();
    if host.is_empty() {
        return unsupported("canonical request without Host");
    }
    let requested = [b"http://".as_slice(), &host, &ctx.request_uri()].concat();
    let mut immediate = None;
    let target = canonical_url(ctx, main, &requested, &mut immediate)?;
    // An old feed file redirects at once: wp_redirect( ..., 301 ); die().
    if let Some(feed) = immediate {
        return crate::canonical::redirect_response(ctx, main, &feed);
    }
    let Some(target) = target else {
        return Ok(None);
    };
    // Protect against chained redirects: redirect_canonical( $redirect_url, false ).
    if canonical_url(ctx, main, &target, &mut immediate)?.is_some() || immediate.is_some() {
        return Ok(None);
    }
    crate::canonical::redirect_response(ctx, main, &target)
}

/// canonical.php::redirect_canonical( $requested_url, false ).
pub fn redirect_canonical_url<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    requested_url: &[u8],
) -> Result<Option<Vec<u8>>, ThemeError> {
    let f = main.flags;
    if f.is_admin || f.is_search || f.is_preview || f.is_trackback || f.is_favicon {
        return Ok(None);
    }
    let mut immediate = None;
    let target = canonical_url(ctx, main, requested_url, &mut immediate)?;
    Ok(immediate.or(target))
}

/// The body of redirect_canonical( $requested_url, false ) after the
/// admin/search/preview/trackback/favicon check: the filtered redirect URL,
/// or None where the source returns null.
fn canonical_url<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    requested_url: &[u8],
    immediate: &mut Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, ThemeError> {
    let rw = pl::rewrite(ctx)?;
    let f = main.flags;
    let mut requested = requested_url.to_vec();
    let original = parse_url(&requested);
    // $_GET is the current request's, whatever URL is being checked.
    let uri = ctx.request_uri();
    let get_query = uri
        .iter()
        .position(|c| *c == b'?')
        .map_or(&b""[..], |at| &uri[at + 1..]);
    let get_query = match get_query.iter().position(|c| *c == b'#') {
        Some(at) => &get_query[..at],
        None => get_query,
    };
    let get = match wprs_php::functions::parse_str(get_query) {
        Some(g) => g,
        None => wprs_php::functions::parse_str_arrays(get_query),
    };
    let mut cache: Option<Queried> = None;
    let mut redirect = original.clone();
    // trailing %C2%A0 (non-breaking space) is dropped.
    while redirect.path.len() >= 6
        && redirect.path[redirect.path.len() - 6..].eq_ignore_ascii_case(b"%C2%A0")
    {
        let n = redirect.path.len() - 6;
        redirect.path.truncate(n);
    }
    if truthy(var(main, "preview")) {
        redirect.query = remove_args(ctx, &["preview"], &redirect.query)?;
    }
    let mut redirect_url: Option<Vec<u8>> = None;
    let mut redirect_obj: Option<Row> = None;
    let mut post_id_q = var_int(main, "p");
    if f.is_feed && post_id_q != 0 {
        let post = load_post(ctx, post_id_q)?;
        if let Some(post) = post {
            let url = pl::get_post_comments_feed_link(ctx, &post)?;
            redirect.query = remove_if_not_in_url(
                ctx,
                &redirect.query,
                &[
                    "p",
                    "page_id",
                    "attachment_id",
                    "pagename",
                    "name",
                    "post_type",
                    "feed",
                ],
                &url,
            )?;
            redirect.path = parse_url(&url).path;
            redirect_obj = Some(post);
            redirect_url = Some(url);
        }
    }
    if f.is_singular && main.post_count < 1 && post_id_q != 0 {
        let p = ctx.table_prefix();
        let rows = ctx.query_rows(&format!(
            "SELECT post_type, post_parent FROM {p}posts WHERE ID = {post_id_q}"
        ))?;
        if let Some(vars) = rows.first() {
            if post_field(vars, "post_type") == Some(b"revision") {
                let parent =
                    Value::String(post_field(vars, "post_parent").unwrap_or_default().to_vec())
                        .to_int();
                if parent > 0 {
                    post_id_q = parent;
                }
            }
            if let Some(post) = load_post(ctx, post_id_q)? {
                let url = pl::get_permalink(ctx, &post)?;
                redirect.query = remove_if_not_in_url(
                    ctx,
                    &redirect.query,
                    &[
                        "p",
                        "page_id",
                        "attachment_id",
                        "pagename",
                        "name",
                        "post_type",
                    ],
                    &url,
                )?;
                redirect_obj = Some(post);
                redirect_url = Some(url);
            }
        }
    }
    if f.is_404 {
        let id = var_int(main, "p")
            .max(var_int(main, "page_id"))
            .max(var_int(main, "attachment_id"));
        if id != 0
            && let Some(post) = load_post(ctx, id)?
        {
            let kind = post_field(&post, "post_type").unwrap_or_default();
            let public = wprs_model::registry::post_type(kind).is_some_and(|t| t.public);
            if public && post_field(&post, "post_status") != Some(b"auto-draft") {
                let url = pl::get_permalink(ctx, &post)?;
                redirect.query = remove_if_not_in_url(
                    ctx,
                    &redirect.query,
                    &[
                        "p",
                        "page_id",
                        "attachment_id",
                        "pagename",
                        "name",
                        "post_type",
                    ],
                    &url,
                )?;
                redirect_obj = Some(post);
                redirect_url = Some(url);
            }
        }
        let (year, month, day) = (
            var_int(main, "year"),
            var_int(main, "monthnum"),
            var_int(main, "day"),
        );
        if year != 0 && month != 0 && day != 0 {
            if !checkdate(month, day, year) {
                let url = pl::get_month_link(ctx, &year.to_string(), month)?;
                redirect.query =
                    remove_if_not_in_url(ctx, &redirect.query, &["year", "monthnum", "day"], &url)?;
                redirect_url = Some(url);
            }
        } else if year != 0 && month != 0 && month > 12 {
            let url = pl::get_year_link(ctx, &year.to_string())?;
            redirect.query =
                remove_if_not_in_url(ctx, &redirect.query, &["year", "monthnum"], &url)?;
            redirect_url = Some(url);
        }
        if truthy(var(main, "page")) {
            let target = match &queried(ctx, main, &mut cache)?.0 {
                Some(QueriedObject::Post(p)) => Some(post_id(p)),
                _ => main.posts.first().map(post_id),
            };
            if let Some(id) = target
                && let Some(post) = load_post(ctx, id)?
            {
                redirect_url = Some(pl::get_permalink(ctx, &post)?);
                redirect_obj = Some(post);
                let page = var_int(main, "page").to_string();
                let trim: Vec<u8> = [page.as_bytes(), b"/"].concat();
                while redirect.path.last().is_some_and(|c| trim.contains(c)) {
                    redirect.path.pop();
                }
                redirect.query = remove_args(ctx, &["page"], &redirect.query)?;
            }
        }
        if redirect_url.is_none() {
            redirect_url = redirect_guess_404_permalink(ctx, main)?;
            if let Some(url) = &redirect_url {
                redirect.query = remove_if_not_in_url(
                    ctx,
                    &redirect.query,
                    &[
                        "page",
                        "feed",
                        "p",
                        "page_id",
                        "attachment_id",
                        "pagename",
                        "name",
                        "post_type",
                    ],
                    url,
                )?;
            }
        }
    } else if rw.using_permalinks() {
        let (queried_obj, queried_id) = queried(ctx, main, &mut cache)?.clone();
        if f.is_attachment
            && main.query.iter().all(
                |(k, _)| matches!(k, Key::String(k) if k == b"attachment" || k == b"attachment_id"),
            )
            && redirect_url.is_none()
        {
            if get_has(&get, "attachment_id") {
                if let Some(post) = load_post(ctx, var_int(main, "attachment_id"))? {
                    let url = pl::get_attachment_link(ctx, &post)?;
                    if !url.is_empty() {
                        redirect.query = remove_args(ctx, &["attachment_id"], &redirect.query)?;
                    }
                    redirect_obj = Some(post);
                    redirect_url = Some(url).filter(|u| !u.is_empty());
                }
            } else if let Some(post) = main.posts.first().cloned() {
                // get_attachment_link() and get_post() for the global post.
                redirect_url = Some(pl::get_attachment_link(ctx, &post)?).filter(|u| !u.is_empty());
                redirect_obj = Some(post);
            }
        } else if f.is_single && get_has(&get, "p") && redirect_url.is_none() {
            let id = var_int(main, "p");
            if let Some(post) = load_post(ctx, id)? {
                let url = pl::get_permalink(ctx, &post)?;
                redirect.query = remove_args(ctx, &["p", "post_type"], &redirect.query)?;
                redirect_obj = Some(post);
                redirect_url = Some(url);
            }
        } else if f.is_single && get_has(&get, "name") && redirect_url.is_none() {
            if let Some(post) = load_post(ctx, queried_id)? {
                let url = pl::get_permalink(ctx, &post)?;
                redirect.query = remove_args(ctx, &["name"], &redirect.query)?;
                redirect_obj = Some(post);
                redirect_url = Some(url);
            }
        } else if f.is_page && get_has(&get, "page_id") && redirect_url.is_none() {
            let id = var_int(main, "page_id");
            if let Some(post) = load_post(ctx, id)? {
                let url = pl::get_permalink(ctx, &post)?;
                redirect.query = remove_args(ctx, &["page_id"], &redirect.query)?;
                redirect_obj = Some(post);
                redirect_url = Some(url);
            }
        } else if f.is_page
            && !f.is_feed
            && redirect_url.is_none()
            && wprs_options::get(ctx, "show_on_front", None)? == text(b"page")
            && queried_id == wprs_options::get(ctx, "page_on_front", None)?.to_int()
        {
            redirect_url = Some(wprs_feeds::links::home_url(ctx, b"/", Value::Null)?);
        } else if f.is_home
            && get_has(&get, "page_id")
            && redirect_url.is_none()
            && wprs_options::get(ctx, "show_on_front", None)? == text(b"page")
            && var_int(main, "page_id") == wprs_options::get(ctx, "page_for_posts", None)?.to_int()
        {
            // get_permalink( page_for_posts ), get_post( page_for_posts ).
            let id = wprs_options::get(ctx, "page_for_posts", None)?.to_int();
            if let Some(post) = load_post(ctx, id)? {
                let url = pl::get_permalink(ctx, &post)?;
                if !url.is_empty() {
                    redirect.query = remove_args(ctx, &["page_id"], &redirect.query)?;
                }
                redirect_obj = Some(post);
                redirect_url = Some(url);
            }
        } else if get_has(&get, "m") && (f.is_year || f.is_month || f.is_day) {
            let m = var_bytes(main, "m");
            let s = |a: usize, b: usize| String::from_utf8_lossy(&m[a..b]).into_owned();
            let n = |a: usize, b: usize| s(a, b).parse::<i64>().unwrap_or(0);
            redirect_url = match m.len() {
                4 => Some(pl::get_year_link(ctx, &s(0, 4))?),
                6 => Some(pl::get_month_link(ctx, &s(0, 4), n(4, 6))?),
                8 => Some(pl::get_day_link(ctx, &s(0, 4), n(4, 6), n(6, 8))?),
                _ => None,
            };
            if redirect_url.is_some() {
                redirect.query = remove_args(ctx, &["m"], &redirect.query)?;
            }
        } else if f.is_date {
            let (year, month, day) = (
                var_int(main, "year"),
                var_int(main, "monthnum"),
                var_int(main, "day"),
            );
            if f.is_day && year != 0 && month != 0 && get_has(&get, "day") {
                redirect_url = Some(pl::get_day_link(ctx, &year.to_string(), month, day)?);
                redirect.query = remove_args(ctx, &["year", "monthnum", "day"], &redirect.query)?;
            } else if f.is_month && year != 0 && get_has(&get, "monthnum") {
                redirect_url = Some(pl::get_month_link(ctx, &year.to_string(), month)?);
                redirect.query = remove_args(ctx, &["year", "monthnum"], &redirect.query)?;
            } else if f.is_year && get_has(&get, "year") {
                redirect_url = Some(pl::get_year_link(ctx, &year.to_string())?);
                redirect.query = remove_args(ctx, &["year"], &redirect.query)?;
            }
        } else if f.is_author
            && get_has(&get, "author")
            && matches!(get.get(&Key::from_bytes(b"author".to_vec())), Some(Value::String(s)) if !s.is_empty() && s.iter().all(u8::is_ascii_digit))
        {
            let author = var_int(main, "author");
            let p = ctx.table_prefix();
            let user = ctx.query_rows(&format!(
                "SELECT ID, user_nicename FROM {p}users WHERE ID = {author}"
            ))?;
            if let Some(user) = user.first() {
                let published = ctx.query_rows(&format!(
                    "SELECT ID FROM {p}posts WHERE {p}posts.post_author = {author} AND {p}posts.post_status = 'publish' LIMIT 1"
                ))?;
                if !published.is_empty() {
                    let nicename = post_field(user, "user_nicename")
                        .unwrap_or_default()
                        .to_vec();
                    redirect_url = Some(pl::get_author_posts_url(ctx, author, &nicename)?);
                    redirect.query = remove_args(ctx, &["author"], &redirect.query)?;
                }
            }
        } else if f.is_category || f.is_tag || f.is_tax {
            // Terms (tags/categories).
            let term_count: usize = main
                .tax_query
                .queried_terms
                .iter()
                .map(|(_, terms, _)| terms.len())
                .sum();
            if let Some(QueriedObject::Term(term)) = &queried_obj
                && term_count <= 1
                && truthy(Some(&Value::String(
                    post_field(term, "term_id").unwrap_or_default().to_vec(),
                )))
                && !redirect.query.is_empty()
            {
                // Strip taxonomy query vars off the URL.
                let mut remove: Vec<&str> = vec!["term", "taxonomy"];
                if f.is_category {
                    remove.extend(["category_name", "cat"]);
                } else if f.is_tag {
                    remove.extend(["tag", "tag_id"]);
                } else {
                    // Custom taxonomies will have a custom query var, remove those too.
                    let taxonomy = post_field(term, "taxonomy").unwrap_or_default();
                    let Some(tax_obj) = wprs_model::registry::taxonomy(taxonomy) else {
                        return unsupported("canonical redirects for unregistered taxonomies");
                    };
                    if let Some(query_var) = tax_obj.query_var {
                        remove.push(query_var);
                    }
                }
                // Every query var comes from $_GET (none from the rewrite);
                // otherwise the source's isset() on the list of rewrite vars
                // never matches a name and nothing is removed.
                let query_keys_in_get = main.query.iter().all(|(k, _)| get.get(k).is_some());
                if query_keys_in_get {
                    let url = pl::get_term_link(ctx, term)?;
                    redirect.query = remove_args(ctx, &remove, &redirect.query)?;
                    let parsed = parse_url(&url);
                    if !parsed.query.is_empty() {
                        // Taxonomy accessible via ?taxonomy=...&term=... or any custom query var.
                        let Some(query_vars) = wprs_php::functions::parse_str(&parsed.query) else {
                            return unsupported("array canonical query arguments");
                        };
                        let mut args = Vec::new();
                        for (k, v) in query_vars.iter() {
                            args.push((key_bytes(k), v.clone()));
                        }
                        redirect.query = add_query_arg(ctx, &args, &redirect.query)
                            .map_err(|e| ThemeError::Unsupported(e.0.into()))?;
                    } else {
                        // Taxonomy is accessible via a "pretty URL".
                        redirect.path = parsed.path;
                    }
                }
            }
        } else if f.is_single
            && rw.permalink_structure.contains("%category%")
            && truthy(var(main, "category_name"))
        {
            let category = get_category_by_path(ctx, &var_bytes(main, "category_name"))?;
            let in_term = match category {
                Some(term_id) => wprs_feeds::terms::get_the_terms(ctx, queried_id, "category")?
                    .iter()
                    .any(|row| {
                        post_field(row, "term_id")
                            .is_some_and(|id| Value::String(id.to_vec()).to_int() == term_id)
                    }),
                None => false,
            };
            if !in_term && let Some(post) = load_post(ctx, queried_id)? {
                redirect_url = Some(pl::get_permalink(ctx, &post)?);
                redirect_obj = Some(post);
            } else if !in_term {
                // get_permalink( 0 ) / get_post( 0 ) fall back to the global
                // post, which register_globals() left null when the query
                // found no post: both return false.
                redirect_url = None;
                redirect_obj = None;
            }
        }
        if f.is_singular && truthy(var(main, "page")) {
            let page = var_int(main, "page");
            if redirect_url.is_none()
                && let Some(post) = load_post(ctx, queried_id)?
            {
                redirect_url = Some(pl::get_permalink(ctx, &post)?);
                redirect_obj = Some(post);
            }
            if page > 1 {
                let mut url = pl::trailingslashit(redirect_url.clone().unwrap_or_default());
                if is_front_page(ctx, main, &mut cache)? {
                    let tail = pl::user_trailingslashit(
                        ctx,
                        format!("{}/{page}", rw.pagination_base).into_bytes(),
                        "paged",
                    )?;
                    url.extend(tail);
                } else {
                    let tail = pl::user_trailingslashit(
                        ctx,
                        page.to_string().into_bytes(),
                        "single_paged",
                    )?;
                    url.extend(tail);
                }
                redirect_url = Some(url);
            }
            redirect.query = remove_args(ctx, &["page"], &redirect.query)?;
        }
        if truthy(var(main, "sitemap")) {
            redirect_url = wprs_feeds::sitemaps::get_sitemap_url(
                ctx,
                &var_bytes(main, "sitemap"),
                &var_bytes(main, "sitemap-subtype"),
                var(main, "paged").unwrap_or(&Value::Null),
            )?;
            redirect.query = remove_args(
                ctx,
                &["sitemap", "sitemap-subtype", "paged"],
                &redirect.query,
            )?;
        } else if truthy(var(main, "paged")) || f.is_feed || truthy(var(main, "cpage")) {
            let paged = var_int(main, "paged");
            let feed = var_bytes(main, "feed");
            let cpage = var_int(main, "cpage");
            let comments_base = rw.comments_pagination_base;
            loop {
                let before = redirect.path.clone();
                let mut changed = false;
                if let Some(p) = strip_suffix_pagination(&redirect.path, rw.pagination_base) {
                    redirect.path = p;
                    changed = true;
                }
                if let Some(p) = strip_feed_suffix(&redirect.path) {
                    redirect.path = p;
                    changed = true;
                }
                if let Some(p) = strip_comment_page(&redirect.path, comments_base) {
                    redirect.path = p;
                    changed = true;
                }
                if !changed || before == redirect.path {
                    break;
                }
            }
            let mut addl: Vec<u8> = Vec::new();
            let feeds: [&[u8]; 5] = [b"feed", b"rdf", b"rss", b"rss2", b"atom"];
            let default_feed: &[u8] = b"rss2";
            if f.is_feed && feeds.contains(&feed.as_slice()) {
                if !f.is_singular && truthy(var(main, "withcomments")) {
                    addl.extend(b"comments/");
                }
                let format: &[u8] = if (default_feed == b"rss" && feed == b"feed") || feed == b"rss"
                {
                    if default_feed == b"rss2" {
                        b""
                    } else {
                        b"rss2"
                    }
                } else if default_feed == feed.as_slice() || feed == b"feed" {
                    b""
                } else {
                    &feed
                };
                let tail =
                    pl::user_trailingslashit(ctx, [b"feed/".as_slice(), format].concat(), "feed")?;
                addl.extend(tail);
                redirect.query = remove_args(ctx, &["feed"], &redirect.query)?;
            } else if f.is_feed && feed == b"old" {
                // basename( $redirect['path'] ) among the old feed files.
                let path = &redirect.path;
                let end = path.iter().rposition(|c| *c != b'/').map_or(0, |i| i + 1);
                let start = path[..end]
                    .iter()
                    .rposition(|c| *c == b'/')
                    .map_or(0, |i| i + 1);
                let name = &path[start..end];
                let target = match name {
                    b"wp-atom.php" => Some("atom"),
                    b"wp-commentsrss2.php" => Some("comments_rss2"),
                    b"wp-feed.php" => Some(std::str::from_utf8(default_feed).unwrap_or("rss2")),
                    b"wp-rdf.php" => Some("rdf"),
                    b"wp-rss.php" | b"wp-rss2.php" => Some("rss2"),
                    _ => None,
                };
                if let Some(target) = target {
                    *immediate = Some(pl::get_feed_link(ctx, target)?);
                    return Ok(None);
                }
            }
            if paged > 0 {
                redirect.query = remove_args(ctx, &["paged"], &redirect.query)?;
                if !f.is_feed {
                    if !f.is_single {
                        if !addl.is_empty() {
                            addl = pl::trailingslashit(addl);
                        }
                        if paged > 1 {
                            let tail = pl::user_trailingslashit(
                                ctx,
                                format!("{}/{paged}", rw.pagination_base).into_bytes(),
                                "paged",
                            )?;
                            addl.extend(tail);
                        }
                    }
                } else if paged > 1 {
                    redirect.query = add_query_arg(
                        ctx,
                        &[(b"paged".to_vec(), Value::Int(paged))],
                        &redirect.query,
                    )
                    .map_err(|e| ThemeError::Unsupported(e.0.into()))?;
                }
            }
            let default_comments_page = match wprs_options::get(ctx, "default_comments_page", None)?
            {
                Value::String(s) => s,
                _ => Vec::new(),
            };
            let page_comments = wprs_options::get(ctx, "page_comments", None)?.to_bool();
            if page_comments
                && ((default_comments_page == b"newest" && cpage > 0)
                    || (default_comments_page != b"newest" && cpage > 1))
            {
                if !addl.is_empty() {
                    addl = pl::trailingslashit(addl);
                }
                let tail = pl::user_trailingslashit(
                    ctx,
                    format!("{comments_base}-{cpage}").into_bytes(),
                    "commentpaged",
                )?;
                addl.extend(tail);
                redirect.query = remove_args(ctx, &["cpage"], &redirect.query)?;
            }
            // '|/index.php/?$|' -> '/'
            if let Some(stripped) = redirect.path.strip_suffix(b"/index.php/") {
                redirect.path = [stripped, b"/"].concat();
            } else if let Some(stripped) = redirect.path.strip_suffix(b"/index.php") {
                redirect.path = [stripped, b"/"].concat();
            }
            redirect.path = pl::user_trailingslashit(ctx, redirect.path.clone(), "")?;
            if !addl.is_empty()
                && rw.using_index_permalinks()
                && !redirect
                    .path
                    .windows(rw.index.len() + 2)
                    .any(|w| w == [b"/", rw.index.as_bytes(), b"/"].concat().as_slice())
            {
                redirect.path = [
                    pl::trailingslashit(redirect.path.clone()),
                    rw.index.as_bytes().to_vec(),
                    b"/".to_vec(),
                ]
                .concat();
            }
            if !addl.is_empty() {
                redirect.path = [pl::trailingslashit(redirect.path.clone()), addl].concat();
            }
            redirect_url = Some(
                [
                    redirect.scheme.as_slice(),
                    b"://",
                    &redirect.host,
                    &redirect.path,
                ]
                .concat(),
            );
        }
        if redirect.path.ends_with(b"wp-register.php") {
            return unsupported("wp-register.php redirects");
        }
    }
    let mut is_attachment_redirect = false;
    if f.is_attachment && !wprs_options::get(ctx, "wp_attachment_pages_enabled", None)?.to_bool() {
        // get_post( 0 ) is the global post: the main query's first post.
        let attachment_id = match var_int(main, "attachment_id") {
            0 => main.posts.first().map_or(0, post_id),
            id => id,
        };
        let attachment_post = load_post(ctx, attachment_id)?;
        let attachment_parent_id = attachment_post.as_ref().map_or(0, |p| {
            Value::String(post_field(p, "post_parent").unwrap_or_default().to_vec()).to_int()
        });
        let attachment_url = crate::attachment::wp_get_attachment_url(ctx, attachment_id)?;
        if attachment_url != redirect_url {
            // If an attachment is attached to a post, it inherits the parent
            // post's status. Fetch the parent post to check its status later.
            if attachment_parent_id != 0 {
                redirect_obj = load_post(ctx, attachment_parent_id)?;
            }
            redirect_url = attachment_url;
        }
        is_attachment_redirect = true;
    }
    // Query arguments that survive are appended to the redirect URL.
    redirect.query = strip_leading_query_noise(&redirect.query);
    if let Some(url) = &redirect_url
        && !php_empty(&redirect.query)
    {
        let Some(mut parsed) = wprs_php::functions::parse_str(&redirect.query) else {
            return unsupported("array canonical query arguments");
        };
        let target = parse_url(url);
        if truthy(parsed.get(&Key::from_bytes(b"name".to_vec()))) && !php_empty(&target.query) {
            let Some(rq) = wprs_php::functions::parse_str(&target.query) else {
                return unsupported("array canonical query arguments");
            };
            if !truthy(rq.get(&Key::from_bytes(b"name".to_vec()))) {
                parsed.remove(&Key::from_bytes(b"name".to_vec()));
            }
        }
        // array_combine( rawurlencode_deep( keys ), rawurlencode_deep( values ) ).
        let mut args = Vec::new();
        for (k, v) in parsed.iter() {
            let Value::String(v) = v else {
                return unsupported("array canonical query values");
            };
            args.push((
                wprs_formatting::query_arg::rawurlencode(&key_bytes(k)),
                Value::String(wprs_formatting::query_arg::rawurlencode(v)),
            ));
        }
        let updated =
            add_query_arg(ctx, &args, url).map_err(|e| ThemeError::Unsupported(e.0.into()))?;
        redirect_url = Some(updated);
    }
    if let Some(url) = &redirect_url {
        redirect = parse_url(url);
    }
    let home = parse_url(&wprs_feeds::links::home_url(ctx, b"", Value::Null)?);
    let mut user_home_path = home.path.clone();
    if !home.host.is_empty() {
        redirect.host = home.host.clone();
    } else if let Ok(site_val) = wprs_options::get(ctx, "siteurl", None) {
        let site = parse_url(&site_val.to_string_bytes());
        if !site.host.is_empty() {
            redirect.host = site.host;
        }
    }
    if user_home_path.is_empty() {
        user_home_path = b"/".to_vec();
    }
    redirect.port = home.port.clone();
    // '|/index.php/*?$|' -> '/'
    {
        let mut trimmed = redirect.path.clone();
        while trimmed.last() == Some(&b'/') {
            trimmed.pop();
        }
        if let Some(stripped) = trimmed.strip_suffix(rw.index.as_bytes())
            && stripped.last() == Some(&b'/')
        {
            redirect.path = [stripped, b""].concat();
            if redirect.path.is_empty() {
                redirect.path = b"/".to_vec();
            }
        }
    }
    // Remove trailing spaces and end punctuation from the path.
    redirect.path = preg(
        &[b"#(".as_slice(), PUNCTUATION_PATTERN, b")+$#"].concat(),
        b"",
        &redirect.path,
    )?;
    if !php_empty(&redirect.query) {
        // Remove trailing spaces and end punctuation from certain terminating query string args.
        redirect.query = preg(
            &[
                b"#((^|&)(p|page_id|cat|tag)=[^&]*?)(".as_slice(),
                PUNCTUATION_PATTERN,
                b")+$#",
            ]
            .concat(),
            b"$1",
            &redirect.query,
        )?;
        // Clean up empty query strings.
        let cleaned = preg(b"#(^|&)(p|page_id|cat|tag)=?(&|$)#", b"&", &redirect.query)?;
        redirect.query = trim_ampersands(&cleaned);
        // Redirect obsolete feeds.
        redirect.query = preg(b"#(^|&)feed=rss(&|$)#", b"$1feed=rss2$2", &redirect.query)?;
        // Remove redundant leading ampersands.
        redirect.query = preg(b"#^\\??&*?#", b"", &redirect.query)?;
    }
    if !rw.using_index_permalinks() {
        redirect.path = replace_all(&redirect.path, format!("/{}/", rw.index).as_bytes(), b"/");
    }
    if rw.using_permalinks()
        && !is_attachment_redirect
        && !f.is_404
        && (!is_front_page(ctx, main, &mut cache)? || var_int(main, "paged") > 1)
    {
        let kind = if var_int(main, "paged") > 0 {
            "paged"
        } else if f.is_single {
            "single"
        } else if f.is_category {
            "category"
        } else if f.is_page {
            "page"
        } else if f.is_day {
            "day"
        } else if f.is_month {
            "month"
        } else if f.is_year {
            "year"
        } else if f.is_home {
            "home"
        } else {
            ""
        };
        redirect.path = pl::user_trailingslashit(ctx, redirect.path.clone(), kind)?;
    } else if is_front_page(ctx, main, &mut cache)? {
        redirect.path = pl::trailingslashit(redirect.path.clone());
    }
    if f.is_robots || truthy(var(main, "sitemap")) || truthy(var(main, "sitemap-stylesheet")) {
        redirect.path = pl::untrailingslashit(redirect.path.clone());
    }
    if redirect.path.windows(2).any(|w| w == b"//") {
        let mut out = Vec::new();
        for c in &redirect.path {
            if !(*c == b'/' && out.last() == Some(&b'/')) {
                out.push(*c);
            }
        }
        redirect.path = out;
    }
    if pl::trailingslashit(redirect.path.clone()) == pl::trailingslashit(user_home_path.clone()) {
        redirect.path = pl::trailingslashit(redirect.path.clone());
    }
    // Never reflect an untrusted Host header into canonical redirects.
    // Only preserve original.host casing when it matches the canonical host
    // (avoiding case-only redirect loops); otherwise always keep redirect.host
    // derived from home_url / siteurl.
    apply_canonical_host(&original.host, &home.scheme, &mut redirect);
    let compare = |u: &Url| {
        let mut parts = vec![u.host.clone(), u.path.clone()];
        if !php_empty(&u.port) {
            parts.push(u.port.clone());
        }
        if !php_empty(&u.query) {
            parts.push(u.query.clone());
        }
        parts
    };
    if compare(&original) != compare(&redirect) {
        let mut url = [redirect.scheme.as_slice(), b"://", &redirect.host].concat();
        if !php_empty(&redirect.port) {
            url.push(b':');
            url.extend(&redirect.port);
        }
        url.extend(&redirect.path);
        if !php_empty(&redirect.query) {
            url.push(b'?');
            url.extend(&redirect.query);
        }
        redirect_url = Some(url);
    }
    let Some(mut target) = redirect_url.filter(|url| !php_empty(url)) else {
        return Ok(None);
    };
    if target == requested {
        return Ok(None);
    }
    // Hex-encoded octets are case-insensitive.
    if requested.contains(&b'%') {
        requested = lowercase_octets(&requested);
    }
    let mut filtered_input = text(&target);
    if let Some(obj) = &redirect_obj {
        let status = get_post_status(ctx, obj)?;
        let private = wprs_model::registry::post_status(&status).is_some_and(|s| s.private);
        // Private post statuses only redirect if the user can read them; other
        // posts only if publicly viewable.
        let readable_private =
            private && ctx.theme_can("read_post", &[Value::Int(post_id(obj))])?;
        if !readable_private && !publicly_viewable(ctx, obj, &status)? {
            filtered_input = Value::Bool(false);
        }
    }
    target = string(apply_filters(
        ctx,
        "redirect_canonical",
        filtered_input,
        &[text(&requested)],
    ))?;
    // Yes, again -- in case the filter aborted the request.
    if php_empty(&target) || strip_fragment_from_url(&target) == strip_fragment_from_url(&requested)
    {
        return Ok(None);
    }
    Ok(Some(target))
}

/// The punctuation alternation redirect_canonical builds with preg_quote.
const PUNCTUATION_PATTERN: &[u8] = b" |%20|!|%21|\"|%22|'|%27|\\(|%28|\\)|%29|,|%2C|\\.|%2E|;|%3B|\\{|%7B|\\}|%7D|%E2%80%9C|%E2%80%9D";

fn preg(pattern: &[u8], replacement: &[u8], subject: &[u8]) -> Result<Vec<u8>, ThemeError> {
    wprs_php::pcre::preg_replace(pattern, replacement, subject, None)
        .map(|(out, _)| out)
        .map_err(|e| ThemeError::Unsupported(format!("canonical pattern: {e}")))
}

/// trim( $query, '&' ).
fn trim_ampersands(query: &[u8]) -> Vec<u8> {
    let start = query.iter().position(|c| *c != b'&').unwrap_or(query.len());
    let end = query
        .iter()
        .rposition(|c| *c != b'&')
        .map_or(start, |e| e + 1);
    query[start..end].to_vec()
}

/// PHP empty() for a string.
fn php_empty(value: &[u8]) -> bool {
    value.is_empty() || value == b"0"
}

fn key_bytes(key: &Key) -> Vec<u8> {
    match key {
        Key::Int(n) => n.to_string().into_bytes(),
        Key::String(s) => s.clone(),
    }
}

/// preg_replace_callback( '|%[a-fA-F0-9][a-fA-F0-9]|', 'lowercase_octets', ... ).
pub fn lowercase_octets(url: &[u8]) -> Vec<u8> {
    let mut out = url.to_vec();
    let mut i = 0;
    while i + 2 < out.len() {
        if out[i] == b'%' && out[i + 1].is_ascii_hexdigit() && out[i + 2].is_ascii_hexdigit() {
            out[i + 1] = out[i + 1].to_ascii_lowercase();
            out[i + 2] = out[i + 2].to_ascii_lowercase();
            i += 3;
        } else {
            i += 1;
        }
    }
    out
}

/// canonical.php::strip_fragment_from_url.
pub fn strip_fragment_from_url(url: &[u8]) -> Vec<u8> {
    let Value::Array(parts) = wprs_formatting::url_parse::wp_parse_url(url, -1) else {
        return url.to_vec();
    };
    let part = |name: &[u8]| match parts.get(&Key::from_bytes(name.to_vec())) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Int(n)) => n.to_string().into_bytes(),
        _ => Vec::new(),
    };
    let host = part(b"host");
    if php_empty(&host) {
        return url.to_vec();
    }
    let mut out = Vec::new();
    let scheme = part(b"scheme");
    if !php_empty(&scheme) {
        out.extend(scheme);
        out.push(b':');
    }
    out.extend(b"//");
    out.extend(host);
    for (name, prefix) in [(&b"port"[..], &b":"[..]), (b"path", b""), (b"query", b"?")] {
        let value = part(name);
        if !php_empty(&value) {
            out.extend(prefix);
            out.extend(value);
        }
    }
    out
}

fn strip_leading_query_noise(query: &[u8]) -> Vec<u8> {
    // preg_replace('#^\??&*?#', '', ...)
    let mut i = 0;
    if query.first() == Some(&b'?') {
        i = 1;
    }
    query[i..].to_vec()
}

fn replace_all(subject: &[u8], search: &[u8], with: &[u8]) -> Vec<u8> {
    wprs_formatting::query_arg::replace_all(subject, search, with)
}

fn apply_canonical_host(original_host: &[u8], home_scheme: &[u8], redirect: &mut Url) {
    let original_low = original_host.to_ascii_lowercase();
    let redirect_low = redirect.host.to_ascii_lowercase();
    if original_low == redirect_low {
        redirect.host = original_host.to_vec();
    } else if !home_scheme.is_empty() {
        redirect.scheme = home_scheme.to_vec();
    }
}

#[cfg(test)]
mod host_tests {
    use super::*;

    #[test]
    fn canonical_redirect_never_reflects_untrusted_host_header() {
        // Untrusted Host differs from home_url host: must keep canonical home host.
        let mut redirect = parse_url(b"http://example.com/hello-world/");
        apply_canonical_host(b"evil.invalid", b"https", &mut redirect);
        assert_eq!(redirect.host, b"example.com");
        assert_eq!(redirect.scheme, b"https");

        // www. variant differs from home_url host: must keep canonical home host.
        let mut redirect_www = parse_url(b"http://example.com/hello-world/");
        apply_canonical_host(b"www.example.com", b"http", &mut redirect_www);
        assert_eq!(redirect_www.host, b"example.com");

        // Case-only match preserves original casing to avoid loops.
        let mut redirect_case = parse_url(b"http://example.com/hello-world/");
        apply_canonical_host(b"EXAMPLE.COM", b"http", &mut redirect_case);
        assert_eq!(redirect_case.host, b"EXAMPLE.COM");
    }
}
