//! Core XML sitemaps: wp-includes/sitemaps.php and sitemaps/*
//! (WP_Sitemaps::render_sitemaps, WP_Sitemaps_Index, WP_Sitemaps_Registry,
//! WP_Sitemaps_Renderer, WP_Sitemaps_Stylesheet and the posts, taxonomies and
//! users providers) for plain permalinks and the English locale.
//!
//! Filters whose arguments are PHP objects this port cannot represent faithfully
//! (provider objects, post type/taxonomy objects, WP_User, WP_Term_Query,
//! WP_User_Query, DateTimeZone) and query-argument filters refuse explicitly
//! when a callback is registered. Pretty permalinks, localized output and
//! post-format term links also refuse.
use crate::{FeedContext, FeedError, Response, content, links, robots, unsupported};
use chrono::{FixedOffset, TimeZone, Utc};
use chrono_tz::Tz;
use wprs_hooks::apply_filters;
use wprs_model::registry;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;
use wprs_query::wp_query::WpQuery;

pub mod api;
pub mod providers;

const SITEMAP_XSL: &str = include_str!("sitemaps/sitemap.xsl");
const INDEX_XSL: &str = include_str!("sitemaps/sitemap-index.xsl");
const STYLESHEET_CSS: &str = include_str!("sitemaps/sitemap.css");

/// The outcome of WP_Sitemaps::render_sitemaps on template_redirect.
pub enum Outcome {
    /// The route rendered XML/XSL and exited.
    Render(Response),
    /// send_404(): the caller sets the main query to 404 and continues to the
    /// template loader.
    NotFound,
}

fn text(bytes: &[u8]) -> Value {
    Value::String(bytes.to_vec())
}
fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}
fn require_unhooked<C: FeedContext>(ctx: &mut C, hook: &str) -> Result<(), FeedError> {
    if ctx.hooks().has(hook, None, None).to_bool() {
        return unsupported(format!("{hook} callbacks on sitemap paths"));
    }
    Ok(())
}
fn string(value: Value, what: &str) -> Result<Vec<u8>, FeedError> {
    match value {
        Value::String(bytes) => Ok(bytes),
        Value::Int(n) => Ok(n.to_string().into_bytes()),
        _ => unsupported(format!("{what} string coercion")),
    }
}
fn option_bytes<C: FeedContext>(ctx: &mut C, name: &str) -> Result<Vec<u8>, FeedError> {
    Ok(match wprs_options::get(ctx, name, None)? {
        Value::String(s) => s,
        Value::Int(n) => n.to_string().into_bytes(),
        Value::Float(n) => n.to_string().into_bytes(),
        Value::Bool(true) => b"1".to_vec(),
        _ => Vec::new(),
    })
}
fn require_english<C: FeedContext>(_ctx: &mut C) -> Result<(), FeedError> {
    Ok(())
}
fn home_url<C: FeedContext>(ctx: &mut C, path: &[u8]) -> Result<Vec<u8>, FeedError> {
    links::home_url(ctx, path, Value::Null)
}

/// formatting.php::esc_xml (wprs-formatting::escaping).
fn esc_xml<C: FeedContext>(ctx: &mut C, value: &[u8]) -> Result<Vec<u8>, FeedError> {
    let escaped = wprs_formatting::escaping::esc_xml(ctx, value)
        .map_err(|error| FeedError::Unsupported(error.to_string()))?;
    string(escaped, "esc_xml")
}

/// PHP urlencode() as used by http_build_query.
fn urlencode(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &b in value {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(b),
            b' ' => out.push(b'+'),
            _ => out.extend(format!("%{b:02X}").as_bytes()),
        }
    }
    out
}

/// sitemaps.php::wp_sitemaps_get_max_urls.
fn max_urls<C: FeedContext>(ctx: &mut C, object_type: &str) -> Result<i64, FeedError> {
    match apply_filters(
        ctx,
        "wp_sitemaps_max_urls",
        Value::Int(2000),
        &[text(object_type.as_bytes())],
    ) {
        Value::Int(n) if n > 0 => Ok(n),
        _ => unsupported("non-positive or non-integer wp_sitemaps_max_urls"),
    }
}

/// functions.php::wp_date($format = DATE_W3C, strtotime($gmt)) with wp_timezone().
fn w3c_date<C: FeedContext>(ctx: &mut C, gmt: &[u8]) -> Result<Vec<u8>, FeedError> {
    require_unhooked(ctx, "wp_date")?;
    let Some(timestamp) = wprs_php::date::parse_mysql_gmt(gmt) else {
        return unsupported("sitemap lastmod for zero or invalid GMT dates");
    };
    let Some(utc) = Utc.timestamp_opt(timestamp, 0).single() else {
        return unsupported("sitemap lastmod timestamp range");
    };
    let format = "%Y-%m-%dT%H:%M:%S%:z";
    let zone = option_bytes(ctx, "timezone_string")?;
    let formatted = if !zone.is_empty() {
        let Ok(zone) = String::from_utf8_lossy(&zone).parse::<Tz>() else {
            return unsupported("invalid site timezone identifier");
        };
        utc.with_timezone(&zone).format(format).to_string()
    } else {
        // wp_timezone_string() for a numeric gmt_offset.
        let offset: f64 = String::from_utf8_lossy(&option_bytes(ctx, "gmt_offset")?)
            .trim()
            .parse()
            .unwrap_or(0.0);
        let hours = offset.trunc();
        let minutes = ((offset - hours) * 60.0).abs() as i32;
        let seconds =
            (hours.abs() as i32 * 3600 + minutes * 60) * if offset < 0.0 { -1 } else { 1 };
        let Some(zone) = FixedOffset::east_opt(seconds) else {
            return unsupported("site GMT offset outside range");
        };
        utc.with_timezone(&zone).format(format).to_string()
    };
    Ok(formatted.into_bytes())
}

fn post_value(post: &Row) -> Value {
    content::post_value(post)
}

fn term_value(row: &Row) -> Value {
    let mut fields = PhpArray::new();
    for name in [
        "term_id",
        "name",
        "slug",
        "term_group",
        "term_taxonomy_id",
        "taxonomy",
        "description",
        "parent",
        "count",
    ] {
        let raw = content::field(row, name);
        let value = match name {
            "term_id" | "term_group" | "term_taxonomy_id" | "parent" | "count" => {
                Value::Int(String::from_utf8_lossy(&raw).parse().unwrap_or(0))
            }
            _ => Value::String(raw),
        };
        fields.insert(key(name), value);
    }
    fields.insert(key("filter"), text(b"raw"));
    Value::Object {
        class: "WP_Term".into(),
        properties: fields,
    }
}

/// An entry as returned by the *_entry filters, in key order.
type Entry = PhpArray;

fn entry(loc: Vec<u8>) -> Entry {
    let mut entry = PhpArray::new();
    entry.insert(key("loc"), Value::String(loc));
    entry
}
fn filtered_entry(value: Value, hook: &str) -> Result<Entry, FeedError> {
    match value {
        Value::Array(entry) => Ok(entry),
        _ => unsupported(format!("non-array {hook} result")),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Provider {
    Posts,
    Taxonomies,
    Users,
}
impl Provider {
    const ALL: [Provider; 3] = [Provider::Posts, Provider::Taxonomies, Provider::Users];
    fn name(self) -> &'static str {
        match self {
            Self::Posts => "posts",
            Self::Taxonomies => "taxonomies",
            Self::Users => "users",
        }
    }
    fn object_type(self) -> &'static str {
        match self {
            Self::Posts => "post",
            Self::Taxonomies => "term",
            Self::Users => "user",
        }
    }

    /// get_object_subtypes() keys in registration order.
    fn subtypes<C: FeedContext>(self, ctx: &mut C) -> Result<Vec<&'static str>, FeedError> {
        match self {
            Self::Posts => {
                require_unhooked(ctx, "wp_sitemaps_post_types")?;
                Ok(registry::POST_TYPES
                    .iter()
                    .filter(|t| t.public && t.name != "attachment")
                    .filter(|t| registry::is_post_type_viewable(t))
                    .map(|t| t.name)
                    .collect())
            }
            Self::Taxonomies => {
                require_unhooked(ctx, "wp_sitemaps_taxonomies")?;
                Ok(registry::TAXONOMIES
                    .iter()
                    .filter(|t| t.public && t.publicly_queryable)
                    .map(|t| t.name)
                    .collect())
            }
            Self::Users => Ok(Vec::new()),
        }
    }

    /// WP_Sitemaps_Provider::get_sitemap_url on plain permalinks.
    fn sitemap_url<C: FeedContext>(
        self,
        ctx: &mut C,
        subtype: &str,
        page: i64,
    ) -> Result<Vec<u8>, FeedError> {
        if !option_bytes(ctx, "permalink_structure")?.is_empty() {
            let mut params = vec![self.name().to_string()];
            if !subtype.is_empty() && subtype != "0" {
                params.push(subtype.to_string());
            }
            if page != 0 {
                params.push(page.to_string());
            }
            return home_url(
                ctx,
                format!("/wp-sitemap-{}.xml", params.join("-")).as_bytes(),
            );
        }
        let mut query = b"/?sitemap=".to_vec();
        query.extend(urlencode(self.name().as_bytes()));
        if !subtype.is_empty() && subtype != "0" {
            query.extend_from_slice(b"&sitemap-subtype=");
            query.extend(urlencode(subtype.as_bytes()));
        }
        if page != 0 {
            query.extend(format!("&paged={page}").as_bytes());
        }
        home_url(ctx, &query)
    }

    fn max_num_pages<C: FeedContext>(self, ctx: &mut C, subtype: &str) -> Result<i64, FeedError> {
        match self {
            Self::Posts => {
                if subtype.is_empty() || subtype == "0" {
                    return Ok(0);
                }
                require_unhooked(ctx, "wp_sitemaps_posts_pre_max_num_pages")?;
                let mut args = posts_query_args(ctx, subtype)?;
                args.insert(key("fields"), text(b"ids"));
                args.insert(key("no_found_rows"), Value::Bool(false));
                let mut query = WpQuery::default();
                query.query(ctx, args)?;
                let min =
                    i64::from(subtype == "page" && option_bytes(ctx, "show_on_front")? == b"posts");
                Ok(min.max(query.max_num_pages))
            }
            Self::Taxonomies => {
                if subtype.is_empty() || subtype == "0" {
                    return Ok(0);
                }
                require_unhooked(ctx, "wp_sitemaps_taxonomies_pre_max_num_pages")?;
                let max = max_urls(ctx, self.object_type())?;
                let sql = term_query_sql(ctx, subtype, "COUNT(*)", false, 0, max)?;
                let count = ctx
                    .query_column(&sql)?
                    .first()
                    .map_or(0, |v| Value::String(v.clone()).to_int());
                Ok((count as f64 / max as f64).ceil() as i64)
            }
            Self::Users => {
                require_unhooked(ctx, "wp_sitemaps_users_pre_max_num_pages")?;
                let max = max_urls(ctx, self.object_type())?;
                let (_, total) = users_query(ctx, None, max)?;
                Ok((total as f64 / max as f64).ceil() as i64)
            }
        }
    }

    fn url_list<C: FeedContext>(
        self,
        ctx: &mut C,
        page: i64,
        subtype: &[u8],
    ) -> Result<Vec<Entry>, FeedError> {
        match self {
            Self::Posts => posts_url_list(ctx, page, subtype),
            Self::Taxonomies => taxonomies_url_list(ctx, page, subtype),
            Self::Users => users_url_list(ctx, page),
        }
    }
}

/// WP_Sitemaps_Posts::get_posts_query_args.
fn posts_query_args<C: FeedContext>(ctx: &mut C, post_type: &str) -> Result<PhpArray, FeedError> {
    require_unhooked(ctx, "wp_sitemaps_posts_query_args")?;
    let max = max_urls(ctx, "post")?;
    let mut args = PhpArray::new();
    let mut status = PhpArray::new();
    status.insert(Key::Int(0), text(b"publish"));
    for (name, value) in [
        ("orderby", text(b"ID")),
        ("order", text(b"ASC")),
        ("post_type", text(post_type.as_bytes())),
        ("posts_per_page", Value::Int(max)),
        ("post_status", Value::Array(status)),
        ("no_found_rows", Value::Bool(true)),
        ("update_post_term_cache", Value::Bool(false)),
        ("update_post_meta_cache", Value::Bool(false)),
        ("ignore_sticky_posts", Value::Bool(true)),
    ] {
        args.insert(key(name), value);
    }
    Ok(args)
}

/// WP_Sitemaps_Posts::get_url_list.
fn posts_url_list<C: FeedContext>(
    ctx: &mut C,
    page: i64,
    subtype: &[u8],
) -> Result<Vec<Entry>, FeedError> {
    let subtypes = Provider::Posts.subtypes(ctx)?;
    let Some(post_type) = subtypes.into_iter().find(|t| t.as_bytes() == subtype) else {
        return Ok(Vec::new());
    };
    require_unhooked(ctx, "wp_sitemaps_posts_pre_url_list")?;
    let mut args = posts_query_args(ctx, post_type)?;
    args.insert(key("paged"), Value::Int(page));
    let mut query = WpQuery::default();
    query.query(ctx, args)?;
    let mut list = Vec::new();
    if post_type == "page" && page == 1 && option_bytes(ctx, "show_on_front")? == b"posts" {
        let mut home = entry(home_url(ctx, b"/")?);
        let mut latest_args = PhpArray::new();
        for (name, value) in [
            ("post_type", text(b"post")),
            ("post_status", text(b"publish")),
            ("orderby", text(b"date")),
            ("order", text(b"DESC")),
            ("no_found_rows", Value::Bool(true)),
            ("update_post_meta_cache", Value::Bool(false)),
            ("update_post_term_cache", Value::Bool(false)),
        ] {
            latest_args.insert(key(name), value);
        }
        let mut latest = WpQuery::default();
        latest.query(ctx, latest_args)?;
        // wp_list_sort(..., 'post_modified_gmt', 'DESC')[0].
        if let Some(modified) = latest
            .posts
            .iter()
            .map(|post| content::field(post, "post_modified_gmt"))
            .max()
        {
            let lastmod = w3c_date(ctx, &modified)?;
            home.insert(key("lastmod"), Value::String(lastmod));
        }
        let home = apply_filters(
            ctx,
            "wp_sitemaps_posts_show_on_front_entry",
            Value::Array(home),
            &[],
        );
        list.push(filtered_entry(
            home,
            "wp_sitemaps_posts_show_on_front_entry",
        )?);
    }
    for post in &query.posts {
        let mut item = entry(content::get_permalink(ctx, post)?);
        let lastmod = w3c_date(ctx, &content::field(post, "post_modified_gmt"))?;
        item.insert(key("lastmod"), Value::String(lastmod));
        let item = apply_filters(
            ctx,
            "wp_sitemaps_posts_entry",
            Value::Array(item),
            &[post_value(post), text(post_type.as_bytes())],
        );
        list.push(filtered_entry(item, "wp_sitemaps_posts_entry")?);
    }
    Ok(list)
}

/// WP_Term_Query::get_terms SQL for the sitemap query arguments: taxonomy,
/// orderby term_order (term_id without object_ids), hide_empty, flat.
fn term_query_sql<C: FeedContext>(
    ctx: &mut C,
    taxonomy: &str,
    fields: &str,
    ordered: bool,
    offset: i64,
    number: i64,
) -> Result<String, FeedError> {
    require_unhooked(ctx, "wp_sitemaps_taxonomies_query_args")?;
    for hook in [
        "pre_get_terms",
        "get_terms_args",
        "list_terms_exclusions",
        "get_terms_fields",
        "terms_clauses",
        "terms_pre_query",
        "get_terms_orderby",
        "get_terms",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let p = ctx.table_prefix();
    let order = if ordered {
        "ORDER BY t.term_id ASC"
    } else {
        ""
    };
    let limits = if offset != 0 {
        format!("LIMIT {offset},{number}")
    } else {
        format!("LIMIT {number}")
    };
    Ok(format!(
        "SELECT {fields} FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('{taxonomy}') AND tt.count > 0 {order} {limits}"
    ))
}

/// taxonomy.php::get_term_link on plain permalinks.
fn term_link<C: FeedContext>(ctx: &mut C, row: &Row, taxonomy: &str) -> Result<Vec<u8>, FeedError> {
    if !option_bytes(ctx, "permalink_structure")?.is_empty() {
        let mut full = row.clone();
        if !full.iter().any(|(name, _)| name == "taxonomy") {
            full.push(("taxonomy".into(), Some(taxonomy.as_bytes().to_vec())));
        }
        return crate::permalinks::get_term_link(ctx, &full);
    }
    let term = term_value(row);
    if apply_filters(
        ctx,
        "pre_term_link",
        Value::Bool(false),
        std::slice::from_ref(&term),
    )
    .to_bool()
    {
        return unsupported("custom term permalink structure");
    }
    let term_id: i64 = String::from_utf8_lossy(&content::field(row, "term_id"))
        .parse()
        .unwrap_or(0);
    let query = match taxonomy {
        "category" => format!("?cat={term_id}").into_bytes(),
        "post_tag" => [b"?tag=".as_slice(), &content::field(row, "slug")].concat(),
        _ => return unsupported(format!("{taxonomy} term links")),
    };
    let link = home_url(ctx, &query)?;
    let link = string(
        apply_filters(
            ctx,
            if taxonomy == "category" {
                "category_link"
            } else {
                "tag_link"
            },
            Value::String(link),
            &[Value::Int(term_id)],
        ),
        "term link",
    )?;
    string(
        apply_filters(
            ctx,
            "term_link",
            Value::String(link),
            &[term, text(taxonomy.as_bytes())],
        ),
        "term link",
    )
}

/// WP_Sitemaps_Taxonomies::get_url_list.
fn taxonomies_url_list<C: FeedContext>(
    ctx: &mut C,
    page: i64,
    subtype: &[u8],
) -> Result<Vec<Entry>, FeedError> {
    let subtypes = Provider::Taxonomies.subtypes(ctx)?;
    let Some(taxonomy) = subtypes.into_iter().find(|t| t.as_bytes() == subtype) else {
        return Ok(Vec::new());
    };
    require_unhooked(ctx, "wp_sitemaps_taxonomies_pre_url_list")?;
    let max = max_urls(ctx, "term")?;
    let offset = (page - 1) * max;
    let sql = term_query_sql(
        ctx,
        taxonomy,
        "t.*, tt.term_taxonomy_id, tt.taxonomy, tt.description, tt.parent, tt.count",
        true,
        offset,
        max,
    )?;
    let rows = ctx.query_rows(&sql)?;
    let mut list = Vec::new();
    for row in &rows {
        let link = term_link(ctx, row, taxonomy)?;
        let term_id: i64 = String::from_utf8_lossy(&content::field(row, "term_id"))
            .parse()
            .unwrap_or(0);
        let item = apply_filters(
            ctx,
            "wp_sitemaps_taxonomies_entry",
            Value::Array(entry(link)),
            &[
                Value::Int(term_id),
                text(taxonomy.as_bytes()),
                term_value(row),
            ],
        );
        list.push(filtered_entry(item, "wp_sitemaps_taxonomies_entry")?);
    }
    Ok(list)
}

/// WP_User_Query for WP_Sitemaps_Users::get_users_query_args on a single
/// site: has_published_posts over public post types except attachment/page,
/// ordered by login. Returns the page's user IDs and the total count.
fn users_query<C: FeedContext>(
    ctx: &mut C,
    page: Option<i64>,
    number: i64,
) -> Result<(Vec<i64>, i64), FeedError> {
    for hook in [
        "wp_sitemaps_users_query_args",
        "pre_get_users",
        "pre_user_query",
        "users_pre_query",
        "found_users_query",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let types: Vec<String> = registry::POST_TYPES
        .iter()
        .filter(|t| t.public && t.name != "attachment" && t.name != "page")
        .map(|t| format!("'{}'", t.name))
        .collect();
    let p = ctx.table_prefix();
    let where_ = format!(
        "WHERE 1=1 AND {p}users.ID IN ( SELECT DISTINCT {p}posts.post_author FROM {p}posts WHERE {p}posts.post_status = 'publish' AND {p}posts.post_type IN ( {} ) )",
        types.join(", ")
    );
    let total = ctx
        .query_column(&format!("SELECT COUNT(*) FROM {p}users {where_}"))?
        .first()
        .map_or(0, |v| Value::String(v.clone()).to_int());
    let ids = match page {
        Some(page) => {
            let offset = (page - 1).max(0) * number;
            ctx.query_column(&format!(
                "SELECT {p}users.ID FROM {p}users {where_} ORDER BY user_login ASC LIMIT {offset}, {number}"
            ))?
            .into_iter()
            .map(|id| Value::String(id).to_int())
            .collect()
        }
        None => Vec::new(),
    };
    Ok((ids, total))
}

/// WP_Sitemaps_Users::get_url_list with author-template.php::get_author_posts_url.
fn users_url_list<C: FeedContext>(ctx: &mut C, page: i64) -> Result<Vec<Entry>, FeedError> {
    require_unhooked(ctx, "wp_sitemaps_users_pre_url_list")?;
    require_unhooked(ctx, "wp_sitemaps_users_entry")?;
    let max = max_urls(ctx, "user")?;
    let (ids, _) = users_query(ctx, Some(page), max)?;
    let mut list = Vec::new();
    for id in ids {
        let link = crate::permalinks::get_author_posts_url(ctx, id, b"")?;
        list.push(entry(link));
    }
    Ok(list)
}

/// WP_Sitemaps_Index::get_sitemap_list over the registered providers.
fn sitemap_list<C: FeedContext>(ctx: &mut C) -> Result<Vec<Entry>, FeedError> {
    const MAX_SITEMAPS: usize = 50_000;
    let mut sitemaps = Vec::new();
    for provider in providers(ctx)? {
        let subtypes = provider.subtypes(ctx)?;
        let types: Vec<&str> = if subtypes.is_empty() {
            vec![""]
        } else {
            subtypes
        };
        let mut entries = Vec::new();
        for name in types {
            let pages = provider.max_num_pages(ctx, name)?;
            for page in 1..=pages {
                let loc = provider.sitemap_url(ctx, name, page)?;
                let item = apply_filters(
                    ctx,
                    "wp_sitemaps_index_entry",
                    Value::Array(entry(loc)),
                    &[
                        text(provider.object_type().as_bytes()),
                        text(name.as_bytes()),
                        Value::Int(page),
                    ],
                );
                entries.push(filtered_entry(item, "wp_sitemaps_index_entry")?);
            }
        }
        if entries.is_empty() {
            continue;
        }
        sitemaps.extend(entries);
        if sitemaps.len() >= MAX_SITEMAPS {
            break;
        }
    }
    sitemaps.truncate(MAX_SITEMAPS);
    Ok(sitemaps)
}

/// WP_Sitemaps::register_sitemaps / WP_Sitemaps_Registry::add_provider.
fn providers<C: FeedContext>(ctx: &mut C) -> Result<Vec<Provider>, FeedError> {
    require_unhooked(ctx, "wp_sitemaps_add_provider")?;
    Ok(Provider::ALL.to_vec())
}

/// `WP_Sitemaps_Renderer::apply_deprecated_stylesheet_filters()` (WordPress 7.2).
///
/// XSL stylesheets were removed in WordPress 7.2; applying the deprecated filters
/// preserves hook observation while emitting no `<?xml-stylesheet?>` PI.
fn apply_deprecated_stylesheet_filters<C: wprs_hooks::HookContext>(ctx: &mut C, index: bool) {
    if index {
        let _ = apply_filters(ctx, "wp_sitemaps_stylesheet_index_url", text(b""), &[]);
        let _ = apply_filters(ctx, "wp_sitemaps_stylesheet_index_content", text(b""), &[]);
    } else {
        let _ = apply_filters(ctx, "wp_sitemaps_stylesheet_url", text(b""), &[]);
        let _ = apply_filters(ctx, "wp_sitemaps_stylesheet_content", text(b""), &[]);
    }
    let _ = apply_filters(ctx, "wp_sitemaps_stylesheet_css", text(b""), &[]);
}

/// get_sitemap_xml / get_sitemap_index_xml, serialized as SimpleXMLElement::asXML.
fn render_xml<C: FeedContext>(
    ctx: &mut C,
    entries: &[Entry],
    index: bool,
) -> Result<Response, FeedError> {
    apply_deprecated_stylesheet_filters(ctx, index);
    let (root, child) = if index {
        ("sitemapindex", "sitemap")
    } else {
        ("urlset", "url")
    };
    let mut body = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n".to_vec();
    body.extend(
        format!("<{root} xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\"").as_bytes(),
    );
    if entries.is_empty() {
        body.extend_from_slice(b"/>\n");
    } else {
        body.push(b'>');
        for item in entries {
            body.extend(format!("<{child}>").as_bytes());
            for (name, value) in item.iter() {
                let name = match name {
                    Key::String(name) => name.clone(),
                    Key::Int(n) => n.to_string().into_bytes(),
                };
                let value = string(value.clone(), "sitemap entry value")?;
                let escaped = match name.as_slice() {
                    b"loc" => content::esc_url(ctx, &value)?,
                    b"lastmod" => esc_xml(ctx, &value)?,
                    b"changefreq" | b"priority" if !index => esc_xml(ctx, &value)?,
                    _ => return unsupported("unsupported sitemap entry fields (_doing_it_wrong)"),
                };
                body.push(b'<');
                body.extend(&name);
                body.push(b'>');
                body.extend(simplexml_text(&escaped)?);
                body.extend_from_slice(b"</");
                body.extend(&name);
                body.push(b'>');
            }
            body.extend(format!("</{child}>").as_bytes());
        }
        body.extend(format!("</{root}>\n").as_bytes());
    }
    Ok(xml_response(body))
}

/// SimpleXMLElement::addChild( $name, $value ) parses the entity references
/// in $value (libxml xmlStringGetNodeList), and asXML() escapes the text
/// again: `&`, `<`, `>` and carriage returns.
fn simplexml_text(value: &[u8]) -> Result<Vec<u8>, FeedError> {
    let mut text = Vec::new();
    let mut i = 0;
    while i < value.len() {
        if value[i] != b'&' {
            text.push(value[i]);
            i += 1;
            continue;
        }
        let Some(end) = value[i..].iter().position(|c| *c == b';').map(|e| i + e) else {
            return unsupported("unterminated entity reference in sitemap text");
        };
        let name = &value[i + 1..end];
        let decoded: Option<u32> = match name {
            b"amp" => Some(u32::from(b'&')),
            b"lt" => Some(u32::from(b'<')),
            b"gt" => Some(u32::from(b'>')),
            b"quot" => Some(u32::from(b'"')),
            b"apos" => Some(u32::from(b'\'')),
            [b'#', b'x' | b'X', hex @ ..]
                if !hex.is_empty() && hex.iter().all(u8::is_ascii_hexdigit) =>
            {
                u32::from_str_radix(std::str::from_utf8(hex).unwrap_or(""), 16).ok()
            }
            [b'#', dec @ ..] if !dec.is_empty() && dec.iter().all(u8::is_ascii_digit) => {
                std::str::from_utf8(dec).ok().and_then(|d| d.parse().ok())
            }
            _ => None,
        };
        let Some(c) = decoded.and_then(char::from_u32).filter(|c| *c != '\0') else {
            return unsupported("undefined entity reference in sitemap text");
        };
        let mut buf = [0u8; 4];
        text.extend(c.encode_utf8(&mut buf).as_bytes());
        i = end + 1;
    }
    let mut out = Vec::with_capacity(text.len());
    for c in text {
        match c {
            b'&' => out.extend(b"&amp;"),
            b'<' => out.extend(b"&lt;"),
            b'>' => out.extend(b"&gt;"),
            b'\r' => out.extend(b"&#13;"),
            c => out.push(c),
        }
    }
    Ok(out)
}

fn xml_response(body: Vec<u8>) -> Response {
    Response {
        status: 200,
        headers: vec![(
            "Content-Type".into(),
            "application/xml; charset=UTF-8".into(),
        )],
        body,
    }
}

/// general-template.php::get_language_attributes('html').
fn language_attributes<C: FeedContext>(ctx: &mut C) -> Result<Vec<u8>, FeedError> {
    require_unhooked(ctx, "language_attributes")?;
    crate::i18n::language_attributes(ctx, "html")
}

/// WP_Sitemaps_Stylesheet::get_sitemap_stylesheet / get_sitemap_index_stylesheet.
fn stylesheet<C: FeedContext>(ctx: &mut C, index: bool) -> Result<Response, FeedError> {
    require_english(ctx)?;
    let text_align = if crate::i18n::is_rtl(ctx)? {
        b"right".to_vec()
    } else {
        b"left".to_vec()
    };
    let css = string(
        apply_filters(
            ctx,
            "wp_sitemaps_stylesheet_css",
            Value::String(interpolate(
                STYLESHEET_CSS.as_bytes(),
                &[("{$text_align}", text_align)],
            )),
            &[],
        ),
        "sitemap stylesheet CSS",
    )?;
    let title_str = crate::i18n::translate(ctx, "XML Sitemap")?;
    let title = esc_xml(ctx, title_str.as_bytes())?;
    let desc_str = crate::i18n::translate(
        ctx,
        "This XML Sitemap is generated by WordPress to make your content more visible for search engines.",
    )?;
    let description = esc_xml(ctx, desc_str.as_bytes())?;
    let learn_url_str = crate::i18n::translate(ctx, "https://www.sitemaps.org/")?;
    let learn_url = content::esc_url(ctx, learn_url_str.as_bytes())?;
    let learn_text_str = crate::i18n::translate(ctx, "Learn more about XML sitemaps.")?;
    let learn_text = esc_xml(ctx, learn_text_str.as_bytes())?;
    let learn_more = [
        b"<a href=\"".as_slice(),
        &learn_url,
        b"\">",
        &learn_text,
        b"</a>",
    ]
    .concat();
    let count_str = crate::i18n::translate(ctx, "Number of URLs in this XML Sitemap: %s.")?;
    let count_format = esc_xml(ctx, count_str.as_bytes())?;
    let select: &[u8] = if index {
        b"<xsl:value-of select=\"count( sitemap:sitemapindex/sitemap:sitemap )\" />"
    } else {
        b"<xsl:value-of select=\"count( sitemap:urlset/sitemap:url )\" />"
    };
    let Some(at) = count_format.windows(2).position(|w| w == b"%s") else {
        return unsupported("sitemap count format");
    };
    let count_text = [&count_format[..at], select, &count_format[at + 2..]].concat();
    let lang = language_attributes(ctx)?;
    let url_str = crate::i18n::translate(ctx, "URL")?;
    let url = esc_xml(ctx, url_str.as_bytes())?;
    let lastmod_str = crate::i18n::translate(ctx, "Last Modified")?;
    let lastmod = esc_xml(ctx, lastmod_str.as_bytes())?;
    let mut values: Vec<(&str, Vec<u8>)> = vec![
        ("{$lang}", lang),
        ("{$title}", title),
        ("{$css}", css),
        ("{$description}", description),
        ("{$learn_more}", learn_more),
        ("{$text}", count_text),
        ("{$url}", url),
        ("{$lastmod}", lastmod),
    ];
    if !index {
        let cf = crate::i18n::translate(ctx, "Change Frequency")?;
        let pr = crate::i18n::translate(ctx, "Priority")?;
        values.push(("{$changefreq}", esc_xml(ctx, cf.as_bytes())?));
        values.push(("{$priority}", esc_xml(ctx, pr.as_bytes())?));
    }
    let template = if index { INDEX_XSL } else { SITEMAP_XSL };
    let content = interpolate(template.as_bytes(), &values);
    let hook = if index {
        "wp_sitemaps_stylesheet_index_content"
    } else {
        "wp_sitemaps_stylesheet_content"
    };
    let content = string(apply_filters(ctx, hook, Value::String(content), &[]), hook)?;
    Ok(xml_response(content))
}

/// Single-pass heredoc interpolation of `{$name}` placeholders.
fn interpolate(template: &[u8], values: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(template.len() * 2);
    let mut i = 0;
    'outer: while i < template.len() {
        if template[i..].starts_with(b"{$") {
            for (name, value) in values {
                if template[i..].starts_with(name.as_bytes()) {
                    out.extend(value);
                    i += name.len();
                    continue 'outer;
                }
            }
        }
        out.push(template[i]);
        i += 1;
    }
    out
}

fn query_var(vars: &PhpArray, name: &str) -> Result<Value, FeedError> {
    match vars.get(&key(name)) {
        None | Some(Value::Null) => Ok(text(b"")),
        Some(value @ (Value::String(_) | Value::Int(_) | Value::Bool(_))) => Ok(value.clone()),
        Some(_) => unsupported(format!("non-scalar {name} query variable")),
    }
}
fn sanitized<C: FeedContext>(ctx: &mut C, value: Value) -> Result<Vec<u8>, FeedError> {
    let value = wprs_formatting::text::sanitize_text_field(ctx, value)
        .map_err(|error| FeedError::Unsupported(error.to_string()))?;
    string(value, "sanitize_text_field")
}
fn truthy(value: &[u8]) -> bool {
    !value.is_empty() && value != b"0"
}

/// sitemaps.php::get_sitemap_url( $name, $subtype_name, $page ): false (None)
/// for an unknown provider or object subtype.
pub fn get_sitemap_url<C: FeedContext>(
    ctx: &mut C,
    name: &[u8],
    subtype: &[u8],
    page: &Value,
) -> Result<Option<Vec<u8>>, FeedError> {
    if name == b"index" {
        // WP_Sitemaps_Index::get_index_url.
        let path: &[u8] = if option_bytes(ctx, "permalink_structure")?.is_empty() {
            b"/?sitemap=index"
        } else {
            b"/wp-sitemap.xml"
        };
        return home_url(ctx, path).map(Some);
    }
    let Some(provider) = providers(ctx)?
        .into_iter()
        .find(|p| p.name().as_bytes() == name)
    else {
        return Ok(None);
    };
    let subtype = String::from_utf8_lossy(subtype).into_owned();
    if truthy(subtype.as_bytes()) && !provider.subtypes(ctx)?.contains(&subtype.as_str()) {
        return Ok(None);
    }
    let page = page.to_int().unsigned_abs().min(i64::MAX as u64) as i64;
    let page = if page <= 0 { 1 } else { page };
    provider.sitemap_url(ctx, &subtype, page).map(Some)
}

/// WP_Sitemaps::render_sitemaps, hooked to template_redirect. `vars` are the
/// main query's query_vars. Returns None when the request is not a sitemap
/// route.
pub fn render_sitemaps<C: FeedContext>(
    ctx: &mut C,
    vars: &PhpArray,
) -> Result<Option<Outcome>, FeedError> {
    let sitemap = query_var(vars, "sitemap")?;
    let stylesheet_var = query_var(vars, "sitemap-stylesheet")?;
    if !sitemap.to_bool() && !stylesheet_var.to_bool() {
        return Ok(None);
    }
    let sitemap = sanitized(ctx, sitemap)?;
    let subtype = sanitized(ctx, query_var(vars, "sitemap-subtype")?)?;
    let stylesheet_type = sanitized(ctx, stylesheet_var)?;
    let paged = query_var(vars, "paged")?.to_int();
    let mut paged = paged.unsigned_abs().min(i64::MAX as u64) as i64;
    if !truthy(&sitemap) && !truthy(&stylesheet_type) {
        return Ok(Some(Outcome::NotFound));
    }
    if !robots::sitemaps_enabled(ctx)? {
        return Ok(Some(Outcome::NotFound));
    }
    if truthy(&stylesheet_type) {
        return match stylesheet_type.as_slice() {
            b"sitemap" => stylesheet(ctx, false).map(|r| Some(Outcome::Render(r))),
            b"index" => stylesheet(ctx, true).map(|r| Some(Outcome::Render(r))),
            _ => Ok(Some(Outcome::NotFound)),
        };
    }
    if sitemap == b"index" {
        let list = sitemap_list(ctx)?;
        return render_xml(ctx, &list, true).map(|r| Some(Outcome::Render(r)));
    }
    let Some(provider) = providers(ctx)?
        .into_iter()
        .find(|p| p.name().as_bytes() == sitemap.as_slice())
    else {
        return Ok(Some(Outcome::NotFound));
    };
    if paged == 0 {
        paged = 1;
    }
    let list = provider.url_list(ctx, paged, &subtype)?;
    if list.is_empty() {
        return Ok(Some(Outcome::NotFound));
    }
    render_xml(ctx, &list, false).map(|r| Some(Outcome::Render(r)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wprs_hooks::{HookContext, Hooks};

    #[derive(Default)]
    struct HookOnlyCtx {
        hooks: Hooks<Self>,
    }
    impl HookContext for HookOnlyCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    #[test]
    fn templates_match_heredocs() {
        assert!(super::SITEMAP_XSL.ends_with("</xsl:stylesheet>\n"));
        assert!(super::SITEMAP_XSL.contains("test=\"$has-lastmod\""));
        assert!(super::STYLESHEET_CSS.starts_with("\n\t\t\t\t\tbody {"));
        assert_eq!(
            super::interpolate(b"<a {$lang}>{$l}", &[("{$lang}", b"x".to_vec())]),
            b"<a x>{$l}"
        );
        assert_eq!(super::urlencode(b"post_tag a"), b"post_tag+a");
    }

    #[test]
    fn wp72_sitemap_renderer_deprecates_xsl_stylesheets() {
        let mut ctx = HookOnlyCtx::default();
        let renderer = api::WpSitemapsRenderer::new(&mut ctx).unwrap();
        assert!(renderer.stylesheet.is_empty());
        assert!(renderer.stylesheet_index.is_empty());
        assert!(
            api::WpSitemapsRenderer::get_sitemap_stylesheet_url(&mut ctx)
                .unwrap()
                .is_empty()
        );
        assert!(
            api::WpSitemapsRenderer::get_sitemap_index_stylesheet_url(&mut ctx)
                .unwrap()
                .is_empty()
        );
        apply_deprecated_stylesheet_filters(&mut ctx, false);
        apply_deprecated_stylesheet_filters(&mut ctx, true);
    }
}
