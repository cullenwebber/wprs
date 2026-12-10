//! wp-includes/template-canvas.php: the full block-theme document around
//! get_the_block_template_html, with the wp_head and wp_footer output the
//! bundled theme produces (styles queue, feeds, REST discovery, script
//! modules, fonts and the emoji loader).
use crate::styles::{Style, Styles, print_styles};
use crate::{ThemeContext, ThemeError};
use serde_json::Value as Json;
use wprs_feeds::content;
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::wp_query::{QueriedObject, WpQuery, get_queried_object, post_id};

fn unsupported<T>(part: &str) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

fn require_unhooked<C: ThemeContext>(ctx: &mut C, hook: &str) -> Result<(), ThemeError> {
    if ctx.hooks().has(hook, None, None).to_bool() {
        return unsupported(&format!("{hook} callbacks"));
    }
    Ok(())
}

pub(crate) fn option<C: ThemeContext>(ctx: &mut C, name: &str) -> Result<Vec<u8>, ThemeError> {
    Ok(match wprs_options::get(ctx, name, None)? {
        Value::String(s) => s,
        Value::Int(i) => i.to_string().into_bytes(),
        Value::Bool(true) => b"1".to_vec(),
        _ => Vec::new(),
    })
}

fn string(value: Value) -> Result<Vec<u8>, ThemeError> {
    match value {
        Value::String(s) => Ok(s),
        Value::Null | Value::Bool(false) => Ok(Vec::new()),
        _ => unsupported("non-string filter results in the page head"),
    }
}

fn esc_attr<C: ThemeContext>(ctx: &mut C, value: &[u8]) -> Result<Vec<u8>, ThemeError> {
    Ok(content::esc_attr(ctx, value)?)
}

fn esc_url<C: ThemeContext>(ctx: &mut C, value: &[u8]) -> Result<Vec<u8>, ThemeError> {
    Ok(content::esc_url(ctx, value)?)
}

/// get_bloginfo( $show, 'display' ).
pub(crate) fn bloginfo_display<C: ThemeContext>(
    ctx: &mut C,
    show: &str,
    option_name: &str,
) -> Result<Vec<u8>, ThemeError> {
    let raw = option(ctx, option_name)?;
    string(apply_filters(
        ctx,
        "bloginfo",
        Value::String(raw),
        &[Value::String(show.as_bytes().to_vec())],
    ))
}

pub(crate) fn home<C: ThemeContext>(ctx: &mut C, path: &str) -> Result<Vec<u8>, ThemeError> {
    Ok(content::home_url(ctx, path.as_bytes())?)
}

pub(crate) fn site_url<C: ThemeContext>(ctx: &mut C, path: &str) -> Result<Vec<u8>, ThemeError> {
    require_unhooked(ctx, "site_url")?;
    let mut url = option(ctx, "siteurl")?;
    if !(url.starts_with(b"http://") || url.starts_with(b"https://")) {
        return unsupported("non-HTTP(S) siteurl in the page head");
    }
    if !path.is_empty() {
        url.push(b'/');
        url.extend(path.trim_start_matches('/').as_bytes());
    }
    Ok(url)
}

/// get_rest_url() on plain permalinks.
pub(crate) fn rest_url<C: ThemeContext>(ctx: &mut C, route: &str) -> Result<Vec<u8>, ThemeError> {
    require_unhooked(ctx, "rest_url")?;
    if !option(ctx, "permalink_structure")?.is_empty() {
        return Ok(wprs_feeds::permalinks::rest_url(ctx, route)?);
    }
    let route = if route.is_empty() { "/" } else { route };
    let route = format!("/{}", route.trim_start_matches('/'));
    home(ctx, &format!("index.php?rest_route={route}"))
}

fn paged(main: &WpQuery, name: &str) -> i64 {
    main.vars
        .get(&Key::from_bytes(name.as_bytes().to_vec()))
        .map_or(0, Value::to_int)
}

pub(crate) fn search_query<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    escape: bool,
) -> Result<Vec<u8>, ThemeError> {
    let s = match main.vars.get(&Key::from_bytes(b"s".to_vec())) {
        Some(Value::String(s)) => s.clone(),
        _ => Vec::new(),
    };
    let s = string(apply_filters(
        ctx,
        "get_search_query",
        Value::String(s),
        &[],
    ))?;
    if escape { esc_attr(ctx, &s) } else { Ok(s) }
}

/// get_the_date( $format ) of the global post.
fn the_date<C: ThemeContext>(ctx: &mut C, pattern: Option<&str>) -> Result<Vec<u8>, ThemeError> {
    let Some(post) = ctx.feed_state().post.clone() else {
        return Ok(Vec::new());
    };
    let format = match pattern {
        Some(p) => p.to_owned(),
        None => crate::date::date_format(ctx)?,
    };
    let date = crate::date::post_datetime(ctx, &content::field(&post, "post_date"))?;
    let formatted = crate::date::format(ctx, &date, &format)?;
    string(apply_filters(
        ctx,
        "get_the_date",
        Value::String(formatted.into_bytes()),
        &[
            Value::String(pattern.unwrap_or("").as_bytes().to_vec()),
            content::post_value(&post),
        ],
    ))
}

fn term_field(row: &wprs_query::Row, name: &str) -> Vec<u8> {
    content::field(row, name)
}

fn user_display_name<C: ThemeContext>(ctx: &mut C, id: i64) -> Result<Vec<u8>, ThemeError> {
    Ok(wprs_query::cache::get_user_field(ctx, id, "display_name")?.unwrap_or_default())
}

pub(crate) fn user_nicename<C: ThemeContext>(
    ctx: &mut C,
    id: i64,
) -> Result<Option<Vec<u8>>, ThemeError> {
    Ok(wprs_query::cache::get_user_field(ctx, id, "user_nicename")?)
}

/// wp_get_document_title for a posts feed (get_wp_title_rss), computed by
/// the theme because the feed crate has no queried-object title helpers.
/// The global post is the query's first post, as WP::register_globals sets.
pub fn feed_document_title<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
) -> Result<Vec<u8>, ThemeError> {
    let saved = ctx.feed_state().post.clone();
    ctx.feed_state().post = main.posts.first().cloned();
    let result = (|| {
        let (queried, _) = get_queried_object(ctx, main)?;
        document_title(ctx, main, &queried)
    })();
    ctx.feed_state().post = saved;
    result
}

/// wp_post_preview_js(): the inline script naming the preview window.
pub(crate) fn post_preview_js_tag<C: ThemeContext>(
    ctx: &mut C,
    post: &wprs_query::Row,
) -> Result<Vec<u8>, ThemeError> {
    let buffer = format!(
        "\t<script>\n\t( function() {{\n\t\tvar query = document.location.search;\n\n\t\tif ( query && query.indexOf( 'preview=true' ) !== -1 ) {{\n\t\t\twindow.name = 'wp-preview-{}';\n\t\t}}\n\n\t\tif ( window.addEventListener ) {{\n\t\t\twindow.addEventListener( 'pagehide', function() {{ window.name = ''; }} );\n\t\t}}\n\t}}());\n\t//# sourceURL=wp_post_preview_js\t</script>\n\t",
        post_id(post)
    );
    let script = wprs_scripts::wp_remove_surrounding_empty_script_tags(&buffer)
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?;
    wprs_scripts::wp_get_inline_script_tag(ctx, &script, Vec::new())
        .map_err(|e| ThemeError::Unsupported(e.to_string()))
}

/// wp_get_shortlink( $id, $context, $allow_slugs ).
pub fn wp_get_shortlink<C: ThemeContext>(
    ctx: &mut C,
    id: i64,
    context: &str,
    allow_slugs: bool,
    queried_post: Option<&wprs_query::Row>,
) -> Result<Vec<u8>, ThemeError> {
    let pre = apply_filters(
        ctx,
        "pre_get_shortlink",
        Value::Bool(false),
        &[
            Value::Int(id),
            Value::String(context.as_bytes().to_vec()),
            Value::Bool(allow_slugs),
        ],
    );
    if !matches!(pre, Value::Bool(false)) {
        return Ok(match pre {
            Value::String(s) => s,
            Value::Null => Vec::new(),
            other => other.to_string_bytes(),
        });
    }

    let post_row = if context == "query" {
        queried_post.cloned()
    } else if context == "post" {
        if let Some(p) = queried_post {
            Some(p.clone())
        } else if id > 0 {
            wprs_feeds::permalinks::post_row(ctx, id)?
        } else {
            ctx.feed_state().post.clone()
        }
    } else {
        None
    };

    let mut shortlink = Vec::new();
    if let Some(post) = post_row {
        let pid = post_id(&post);
        if pid != 0 {
            let post_type = content::field(&post, "post_type");
            if post_type == b"page"
                && option(ctx, "show_on_front")? == b"page"
                && Value::String(option(ctx, "page_on_front")?).to_int() == pid
            {
                shortlink = home(ctx, "/")?;
            } else if wprs_model::registry::post_type(&post_type).is_some_and(|t| t.public) {
                shortlink = home(ctx, &format!("?p={pid}"))?;
            }
        }
    }

    let filtered = apply_filters(
        ctx,
        "get_shortlink",
        Value::String(shortlink),
        &[
            Value::Int(id),
            Value::String(context.as_bytes().to_vec()),
            Value::Bool(allow_slugs),
        ],
    );
    Ok(match filtered {
        Value::String(s) => s,
        Value::Null | Value::Bool(false) => Vec::new(),
        other => other.to_string_bytes(),
    })
}

/// wp_get_shortlink( 0, 'query' ) for the queried post: home_url( '/' ) for
/// the static front page, else `?p=ID` for public post types.
fn shortlink<C: ThemeContext>(ctx: &mut C, post: &wprs_query::Row) -> Result<Vec<u8>, ThemeError> {
    wp_get_shortlink(ctx, 0, "query", true, Some(post))
}

/// get_taxonomy( $taxonomy )->labels->singular_name for public taxonomies.
pub(crate) fn taxonomy_singular_name<C: ThemeContext>(
    ctx: &mut C,
    taxonomy: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let translated = match taxonomy {
        b"category" => {
            wprs_feeds::i18n::translate_context(ctx, "Category", "taxonomy singular name")?
        }
        b"post_tag" => wprs_feeds::i18n::translate_context(ctx, "Tag", "taxonomy singular name")?,
        b"post_format" => wprs_feeds::i18n::translate_context(ctx, "Format", "post format")?,
        _ => return unsupported("labels of other taxonomies"),
    };
    Ok(translated.into_bytes())
}

/// Localize a `post_format` term display name (`_post_format_get_term()`).
fn localized_term_name<C: ThemeContext>(
    ctx: &mut C,
    term: &wprs_query::Row,
) -> Result<Vec<u8>, ThemeError> {
    let raw = term_field(term, "name");
    if term_field(term, "taxonomy") == b"post_format" {
        let s = String::from_utf8_lossy(&raw);
        return Ok(wprs_feeds::i18n::translate_context(ctx, &s, "Post format")?.into_bytes());
    }
    Ok(raw)
}

/// WP_Query::is_front_page() for the main query and its queried object.
pub(crate) fn is_front_page<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    queried: &Option<QueriedObject>,
) -> Result<bool, ThemeError> {
    let show = option(ctx, "show_on_front")?;
    if show == b"posts" && main.flags.is_home {
        return Ok(true);
    }
    let front = option(ctx, "page_on_front")?;
    if show != b"page" || !Value::String(front.clone()).to_bool() {
        return Ok(false);
    }
    // is_page( get_option( 'page_on_front' ) ).
    if !main.flags.is_page {
        return Ok(false);
    }
    let Some(QueriedObject::Post(post)) = queried else {
        return Ok(false);
    };
    Ok(content::field(post, "ID") == front
        || content::field(post, "post_title") == front
        || content::field(post, "post_name") == front)
}

/// wp_get_document_title.
pub fn document_title<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    queried: &Option<QueriedObject>,
) -> Result<Vec<u8>, ThemeError> {
    let pre = string(apply_filters(
        ctx,
        "pre_get_document_title",
        Value::String(Vec::new()),
        &[],
    ))?;
    if !pre.is_empty() && pre != b"0" {
        return Ok(pre);
    }
    let f = main.flags;
    let front = is_front_page(ctx, main, queried)?;
    let title: Vec<u8> = if f.is_404 {
        wprs_feeds::i18n::translate(ctx, "Page not found")?.into_bytes()
    } else if f.is_search {
        let s = search_query(ctx, main, true)?;
        let s_str = String::from_utf8_lossy(&s);
        let tpl = wprs_feeds::i18n::translate(ctx, "Search Results for &#8220;%s&#8221;")?;
        wprs_feeds::i18n::sprintf_str(&tpl, &[&s_str]).into_bytes()
    } else if front {
        bloginfo_display(ctx, "name", "blogname")?
    } else if f.is_post_type_archive {
        return unsupported("document titles for post type archives");
    } else if f.is_tax {
        // single_term_title( '', false ).
        match queried {
            Some(QueriedObject::Term(term)) => {
                let term_name = localized_term_name(ctx, term)?;
                string(apply_filters(
                    ctx,
                    "single_term_title",
                    Value::String(term_name),
                    &[],
                ))?
            }
            _ => Vec::new(),
        }
    } else if f.is_home || f.is_singular {
        // single_post_title: the queried object's title, if it has one.
        match queried {
            Some(QueriedObject::Post(post)) => string(apply_filters(
                ctx,
                "single_post_title",
                Value::String(content::field(post, "post_title")),
                &[content::post_value(post)],
            ))?,
            _ => Vec::new(),
        }
    } else if f.is_category || f.is_tag {
        match queried {
            Some(QueriedObject::Term(term)) => {
                let hook = if f.is_category {
                    "single_cat_title"
                } else {
                    "single_tag_title"
                };
                string(apply_filters(
                    ctx,
                    hook,
                    Value::String(term_field(term, "name")),
                    &[],
                ))?
            }
            _ => Vec::new(),
        }
    } else if f.is_author {
        match queried {
            Some(QueriedObject::User(id)) => user_display_name(ctx, *id)?,
            _ => Vec::new(),
        }
    } else if f.is_year {
        let fmt = wprs_feeds::i18n::translate_context(ctx, "Y", "yearly archives date format")?;
        the_date(ctx, Some(&fmt))?
    } else if f.is_month {
        let fmt = wprs_feeds::i18n::translate_context(ctx, "F Y", "monthly archives date format")?;
        the_date(ctx, Some(&fmt))?
    } else if f.is_day {
        the_date(ctx, None)?
    } else {
        Vec::new()
    };
    let mut parts = PhpArray::new();
    parts.insert(Key::from_bytes(b"title".to_vec()), Value::String(title));
    let page = paged(main, "paged").max(paged(main, "page"));
    if page >= 2 && !f.is_404 {
        let tpl = wprs_feeds::i18n::translate(ctx, "Page %s")?;
        let page_str = page.to_string();
        parts.insert(
            Key::from_bytes(b"page".to_vec()),
            Value::String(wprs_feeds::i18n::sprintf_str(&tpl, &[&page_str]).into_bytes()),
        );
    }
    if front {
        parts.insert(
            Key::from_bytes(b"tagline".to_vec()),
            Value::String(bloginfo_display(ctx, "description", "blogdescription")?),
        );
    } else {
        parts.insert(
            Key::from_bytes(b"site".to_vec()),
            Value::String(bloginfo_display(ctx, "name", "blogname")?),
        );
    }
    let sep = string(apply_filters(
        ctx,
        "document_title_separator",
        Value::String(b"-".to_vec()),
        &[],
    ))?;
    let filtered_parts = match apply_filters(ctx, "document_title_parts", Value::Array(parts), &[])
    {
        Value::Array(arr) => arr,
        _ => return unsupported("non-array document_title_parts"),
    };
    let mut non_empty: Vec<Vec<u8>> = Vec::new();
    for (_, val) in filtered_parts.iter() {
        let s = val.to_string_bytes();
        if !s.is_empty() && s != b"0" {
            non_empty.push(s);
        }
    }
    let joined = non_empty.join([b" ".as_slice(), &sep, b" "].concat().as_slice());
    string(apply_filters(
        ctx,
        "document_title",
        Value::String(joined),
        &[],
    ))
}

/// wp_robots with the default core filters.
pub(crate) fn robots<C: ThemeContext>(ctx: &mut C, main: &WpQuery) -> Result<Vec<u8>, ThemeError> {
    require_unhooked(ctx, "wp_robots")?;
    let public = wprs_options::get(ctx, "blog_public", None)?.to_bool();
    let mut directives: Vec<String> = Vec::new();
    // wp_robots_noindex, wp_robots_noindex_embeds, wp_robots_noindex_search
    // (wp_robots_no_robots), then wp_robots_max_image_preview_large.
    if !public || main.flags.is_embed || main.flags.is_search {
        directives.push("noindex".into());
        directives.push(if public { "follow" } else { "nofollow" }.into());
    }
    if public {
        directives.push("max-image-preview:large".into());
    }
    if crate::customize_preview::is_active(ctx) && !directives.iter().any(|d| d == "noindex") {
        directives.push("noindex".into());
        directives.push(if public { "follow" } else { "nofollow" }.into());
    }
    // default-filters.php adds wp_robots_no_robots for comment reply links
    // and unapproved comment previews (isset on both query arguments).
    let get = crate::comments::get_params(ctx)?;
    let isset = |name: &str| {
        get.get(&Key::from_bytes(name.as_bytes().to_vec()))
            .is_some()
    };
    if (isset("replytocom") || (isset("unapproved") && isset("moderation-hash")))
        && !directives.iter().any(|d| d == "noindex")
    {
        directives.push("noindex".into());
        directives.push(if public { "follow" } else { "nofollow" }.into());
    }
    if directives.is_empty() {
        return Ok(Vec::new());
    }
    let content = esc_attr(ctx, directives.join(", ").as_bytes())?;
    Ok([
        b"<meta name='robots' content='".as_slice(),
        &content,
        b"' />\n",
    ]
    .concat())
}

fn feed_link_tag<C: ThemeContext>(
    ctx: &mut C,
    title: &[u8],
    href: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let title = esc_attr(ctx, title)?;
    let href = esc_url(ctx, href)?;
    Ok([
        b"<link rel=\"alternate\" type=\"application/rss+xml\" title=\"".as_slice(),
        &title,
        b"\" href=\"",
        &href,
        b"\" />\n",
    ]
    .concat())
}

/// feed_links and feed_links_extra on plain permalinks.
pub(crate) fn feeds<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    queried: &Option<QueriedObject>,
) -> Result<Vec<u8>, ThemeError> {
    let mut out = feed_links(ctx)?;
    out.extend(feed_links_extra(ctx, main, queried)?);
    Ok(out)
}

/// Minimal sprintf for feed link titles supporting `%1$s`..`%9$s`, `%s`, `%%`.
fn format_feed_title(template: &[u8], args: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(template.len() + 32);
    let mut i = 0;
    let mut seq = 0usize;
    while i < template.len() {
        if template[i] == b'%' && i + 1 < template.len() {
            if template[i + 1] == b'%' {
                out.push(b'%');
                i += 2;
                continue;
            }
            if template[i + 1] == b's' {
                if let Some(arg) = args.get(seq) {
                    out.extend_from_slice(arg);
                }
                seq += 1;
                i += 2;
                continue;
            }
            if i + 3 < template.len()
                && template[i + 1].is_ascii_digit()
                && template[i + 2] == b'$'
                && template[i + 3] == b's'
            {
                let idx = (template[i + 1] - b'0') as usize;
                if idx >= 1
                    && let Some(arg) = args.get(idx - 1)
                {
                    out.extend_from_slice(arg);
                }
                i += 4;
                continue;
            }
        }
        out.push(template[i]);
        i += 1;
    }
    out
}

fn feed_arg_bytes(args: &PhpArray, key: &[u8]) -> Vec<u8> {
    args.get(&Key::String(key.to_vec()))
        .map(Value::to_string_bytes)
        .unwrap_or_default()
}

fn merge_feed_args(defaults: &[(&[u8], &[u8])], overrides: &PhpArray) -> PhpArray {
    let mut merged = PhpArray::new();
    for (k, v) in defaults {
        merged.insert(Key::String(k.to_vec()), Value::String(v.to_vec()));
    }
    for (k, v) in overrides.iter() {
        merged.insert(k.clone(), v.clone());
    }
    merged
}

/// feed_links(): the posts and comments feeds.
pub fn feed_links<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    feed_links_with(ctx, &PhpArray::new())
}

/// feed_links( $args ): the posts and comments feeds with optional `$args`.
pub fn feed_links_with<C: ThemeContext>(
    ctx: &mut C,
    args: &PhpArray,
) -> Result<Vec<u8>, ThemeError> {
    for hook in ["default_feed", "feed_content_type"] {
        require_unhooked(ctx, hook)?;
    }
    let sep_t = wprs_feeds::i18n::translate_context(ctx, "&raquo;", "feed link")?;
    let feed_t = wprs_feeds::i18n::translate(ctx, "%1$s %2$s Feed")?;
    let coms_t = wprs_feeds::i18n::translate(ctx, "%1$s %2$s Comments Feed")?;
    let merged = merge_feed_args(
        &[
            (b"separator", sep_t.as_bytes()),
            (b"feedtitle", feed_t.as_bytes()),
            (b"comstitle", coms_t.as_bytes()),
        ],
        args,
    );
    let args = match apply_filters(ctx, "feed_links_args", Value::Array(merged), &[]) {
        Value::Array(arr) => arr,
        _ => return unsupported("non-array feed_links_args result"),
    };
    let name = option(ctx, "blogname")?;
    let sep = feed_arg_bytes(&args, b"separator");
    let mut out = Vec::new();
    if apply_filters(ctx, "feed_links_show_posts_feed", Value::Bool(true), &[]).to_bool() {
        let posts = wprs_feeds::permalinks::get_feed_link(ctx, "")?;
        let title = format_feed_title(&feed_arg_bytes(&args, b"feedtitle"), &[&name, &sep]);
        out.extend(feed_link_tag(ctx, &title, &posts)?);
    }
    if apply_filters(ctx, "feed_links_show_comments_feed", Value::Bool(true), &[]).to_bool() {
        let comments = wprs_feeds::permalinks::get_feed_link(ctx, "comments_rss2")?;
        let title = format_feed_title(&feed_arg_bytes(&args, b"comstitle"), &[&name, &sep]);
        out.extend(feed_link_tag(ctx, &title, &comments)?);
    }
    Ok(out)
}

/// feed_links_extra(): the feed of the current view.
pub fn feed_links_extra<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    queried: &Option<QueriedObject>,
) -> Result<Vec<u8>, ThemeError> {
    feed_links_extra_with(ctx, main, queried, &PhpArray::new())
}

/// feed_links_extra( $args ): the feed of the current view with optional `$args`.
pub fn feed_links_extra_with<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    queried: &Option<QueriedObject>,
    args: &PhpArray,
) -> Result<Vec<u8>, ThemeError> {
    for hook in ["default_feed", "feed_content_type"] {
        require_unhooked(ctx, hook)?;
    }
    let f = main.flags;
    if !(f.is_singular
        || f.is_post_type_archive
        || f.is_category
        || f.is_tag
        || f.is_tax
        || f.is_author
        || f.is_search)
        && !ctx.hooks().observes_filter("feed_links_extra_args")
        && !ctx.hooks().observes_filter("gettext")
        && !ctx.hooks().observes_filter("gettext_with_context")
    {
        ctx.hooks()
            .record_unobserved_filter("feed_links_extra_args");
        return Ok(Vec::new());
    }
    let sep_t = wprs_feeds::i18n::translate_context(ctx, "&raquo;", "feed link")?;
    let single_t = wprs_feeds::i18n::translate(ctx, "%1$s %2$s %3$s Comments Feed")?;
    let cat_t = wprs_feeds::i18n::translate(ctx, "%1$s %2$s %3$s Category Feed")?;
    let tag_t = wprs_feeds::i18n::translate(ctx, "%1$s %2$s %3$s Tag Feed")?;
    let tax_t = wprs_feeds::i18n::translate(ctx, "%1$s %2$s %3$s %4$s Feed")?;
    let author_t = wprs_feeds::i18n::translate(ctx, "%1$s %2$s Posts by %3$s Feed")?;
    let search_t =
        wprs_feeds::i18n::translate(ctx, "%1$s %2$s Search Results for &#8220;%3$s&#8221; Feed")?;
    let posttype_t = wprs_feeds::i18n::translate(ctx, "%1$s %2$s %3$s Feed")?;
    let merged = merge_feed_args(
        &[
            (b"separator", sep_t.as_bytes()),
            (b"singletitle", single_t.as_bytes()),
            (b"cattitle", cat_t.as_bytes()),
            (b"tagtitle", tag_t.as_bytes()),
            (b"taxtitle", tax_t.as_bytes()),
            (b"authortitle", author_t.as_bytes()),
            (b"searchtitle", search_t.as_bytes()),
            (b"posttypetitle", posttype_t.as_bytes()),
        ],
        args,
    );
    let args = match apply_filters(ctx, "feed_links_extra_args", Value::Array(merged), &[]) {
        Value::Array(arr) => arr,
        _ => return unsupported("non-array feed_links_extra_args result"),
    };
    let name = option(ctx, "blogname")?;
    let sep = feed_arg_bytes(&args, b"separator");
    let mut out = Vec::new();
    let f = main.flags;
    let extra: Option<(Vec<u8>, Vec<u8>)> = if f.is_singular {
        let Some(QueriedObject::Post(post)) = queried else {
            return Ok(out);
        };
        let show_comments_feed =
            apply_filters(ctx, "feed_links_show_comments_feed", Value::Bool(true), &[]);
        let show_post_comments_feed = apply_filters(
            ctx,
            "feed_links_extra_show_post_comments_feed",
            show_comments_feed,
            &[],
        )
        .to_bool();
        if !show_post_comments_feed {
            None
        } else {
            let id = post_id(post);
            let comments = content::field(post, "comment_status") == b"open";
            let comments = apply_filters(
                ctx,
                "comments_open",
                Value::Bool(comments),
                &[Value::Int(id)],
            )
            .to_bool();
            let pings = content::field(post, "ping_status") == b"open";
            let pings =
                apply_filters(ctx, "pings_open", Value::Bool(pings), &[Value::Int(id)]).to_bool();
            let open = comments || pings;
            let count = Value::String(content::field(post, "comment_count")).to_int();
            if open || count > 0 {
                // feed_links_extra: the_title_attribute( array( 'echo' => false ) ).
                let title = content::the_title_attribute(ctx, post)?;
                let link = wprs_feeds::permalinks::get_post_comments_feed_link(ctx, post)?;
                if !link.is_empty() {
                    let full_title = format_feed_title(
                        &feed_arg_bytes(&args, b"singletitle"),
                        &[&name, &sep, &title],
                    );
                    Some((full_title, link))
                } else {
                    None
                }
            } else {
                None
            }
        }
    } else if f.is_post_type_archive {
        let show_post_type_archive_feed = apply_filters(
            ctx,
            "feed_links_extra_show_post_type_archive_feed",
            Value::Bool(true),
            &[],
        )
        .to_bool();
        if !show_post_type_archive_feed {
            None
        } else {
            return unsupported("feed links for post type archives");
        }
    } else if f.is_category {
        let show_category_feed = apply_filters(
            ctx,
            "feed_links_extra_show_category_feed",
            Value::Bool(true),
            &[],
        )
        .to_bool();
        if show_category_feed {
            match queried {
                Some(QueriedObject::Term(term)) => {
                    let link = wprs_feeds::permalinks::get_term_feed_link(ctx, term)?;
                    let tname = term_field(term, "name");
                    let title = format_feed_title(
                        &feed_arg_bytes(&args, b"cattitle"),
                        &[&name, &sep, &tname],
                    );
                    Some((title, link))
                }
                _ => None,
            }
        } else {
            None
        }
    } else if f.is_tag {
        let show_tag_feed = apply_filters(
            ctx,
            "feed_links_extra_show_tag_feed",
            Value::Bool(true),
            &[],
        )
        .to_bool();
        if show_tag_feed {
            match queried {
                Some(QueriedObject::Term(term)) => {
                    let link = wprs_feeds::permalinks::get_term_feed_link(ctx, term)?;
                    let tname = term_field(term, "name");
                    let title = format_feed_title(
                        &feed_arg_bytes(&args, b"tagtitle"),
                        &[&name, &sep, &tname],
                    );
                    Some((title, link))
                }
                _ => None,
            }
        } else {
            None
        }
    } else if f.is_tax {
        let show_tax_feed = apply_filters(
            ctx,
            "feed_links_extra_show_tax_feed",
            Value::Bool(true),
            &[],
        )
        .to_bool();
        if show_tax_feed {
            match queried {
                Some(QueriedObject::Term(term)) => {
                    let singular = taxonomy_singular_name(ctx, &term_field(term, "taxonomy"))?;
                    let link = wprs_feeds::permalinks::get_term_feed_link(ctx, term)?;
                    let tname = localized_term_name(ctx, term)?;
                    let title = format_feed_title(
                        &feed_arg_bytes(&args, b"taxtitle"),
                        &[&name, &sep, &tname, &singular],
                    );
                    Some((title, link))
                }
                _ => None,
            }
        } else {
            None
        }
    } else if f.is_author {
        let show_author_feed = apply_filters(
            ctx,
            "feed_links_extra_show_author_feed",
            Value::Bool(true),
            &[],
        )
        .to_bool();
        if show_author_feed {
            let id = paged(main, "author");
            let display = user_display_name(ctx, id)?;
            let link = wprs_feeds::permalinks::get_author_feed_link(ctx, id)?;
            let title = format_feed_title(
                &feed_arg_bytes(&args, b"authortitle"),
                &[&name, &sep, &display],
            );
            Some((title, link))
        } else {
            None
        }
    } else if f.is_search {
        let show_search_feed = apply_filters(
            ctx,
            "feed_links_extra_show_search_feed",
            Value::Bool(true),
            &[],
        )
        .to_bool();
        if show_search_feed {
            let raw = search_query(ctx, main, false)?;
            let link = wprs_feeds::permalinks::get_search_feed_link(ctx, &raw)?;
            let title =
                format_feed_title(&feed_arg_bytes(&args, b"searchtitle"), &[&name, &sep, &raw]);
            Some((title, link))
        } else {
            None
        }
    } else {
        None
    };
    if let Some((title, href)) = extra {
        out.extend(feed_link_tag(ctx, &title, &href)?);
    }
    Ok(out)
}

/// The script modules the rendered blocks enqueued: the wp_head import map
/// and preloads, and the wp_footer module tags and script module data.
pub(crate) fn modules<C: ThemeContext>(ctx: &mut C) -> Result<(Vec<u8>, Vec<u8>), ThemeError> {
    if ctx.theme_state().script_modules.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let head = crate::script_modules::head(ctx)?;
    let mut foot = crate::script_modules::footer(ctx)?;
    foot.extend(script_module_data(ctx)?);
    if ctx.theme_state().lightbox_overlay {
        foot.extend(crate::lightbox::overlay(ctx)?);
    }
    Ok((head, foot))
}

/// print_script_module_data (wp_footer, priority 10).
pub(crate) fn script_module_data<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let mut foot = Vec::new();
    // print_script_module_data: script_module_data_{$id} for every queued
    // or imported module; only the interactivity data is ported.
    let queue = ctx.theme_state().script_modules.clone();
    let mut ids = queue.clone();
    for id in crate::script_modules::import_ids(&queue) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    for id in &ids {
        if id != "@wordpress/interactivity" {
            require_unhooked(ctx, &format!("script_module_data_{id}"))?;
        }
    }
    if ids.iter().any(|id| id == "@wordpress/interactivity") {
        require_unhooked(ctx, "script_module_data_@wordpress/interactivity")?;
        if let Some(data) = crate::interactivity::script_module_data(ctx)
            && data.as_object().is_some_and(|d| !d.is_empty())
        {
            let charset = option(ctx, "blog_charset")?;
            if !matches!(charset.to_ascii_lowercase().as_slice(), b"utf-8" | b"utf8") {
                return unsupported("script module data for non-UTF-8 charsets");
            }
            let json = serde_json::to_string(&data)
                .unwrap()
                .replace('<', "\\u003C")
                .replace('>', "\\u003E");
            foot.extend(b"<script id=\"wp-script-module-data-@wordpress/interactivity\" type=\"application/json\">\n");
            foot.extend(json.as_bytes());
            foot.extend(b"\n</script>\n");
        }
    }
    Ok(foot)
}

fn json_str_hex_tag(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    serde_json::to_string(&*s)
        .unwrap_or_else(|_| "\"\"".to_owned())
        .replace('<', "\\u003C")
        .replace('>', "\\u003E")
}

/// _print_emoji_detection_script.
pub fn emoji_detection_script<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let mut out = Vec::new();
    let base_url = string(apply_filters(
        ctx,
        "emoji_url",
        Value::String(b"https://s.w.org/images/core/emoji/17.0.2/72x72/".to_vec()),
        &[],
    ))?;
    let ext = string(apply_filters(
        ctx,
        "emoji_ext",
        Value::String(b".png".to_vec()),
        &[],
    ))?;
    let svg_url = string(apply_filters(
        ctx,
        "emoji_svg_url",
        Value::String(b"https://s.w.org/images/core/emoji/17.0.2/svg/".to_vec()),
        &[],
    ))?;
    let svg_ext = string(apply_filters(
        ctx,
        "emoji_svg_ext",
        Value::String(b".svg".to_vec()),
        &[],
    ))?;
    let concat_default = site_url(ctx, "wp-includes/js/wp-emoji-release.min.js?ver=7.2")?;
    let concat = string(apply_filters(
        ctx,
        "script_loader_src",
        Value::String(concat_default),
        &[Value::String(b"concatemoji".to_vec())],
    ))?;
    let settings = format!(
        "{{\"baseUrl\":{},\"ext\":{},\"svgUrl\":{},\"svgExt\":{},\"source\":{{\"concatemoji\":{}}}}}",
        json_str_hex_tag(&base_url),
        json_str_hex_tag(&ext),
        json_str_hex_tag(&svg_url),
        json_str_hex_tag(&svg_ext),
        json_str_hex_tag(&concat),
    );
    out.extend(
        format!(
            "<script id=\"wp-emoji-settings\" type=\"application/json\">\n{settings}\n</script>\n"
        )
        .as_bytes(),
    );
    let loader_url = site_url(ctx, "wp-includes/js/wp-emoji-loader.min.js")?;
    out.extend(
        format!(
            "<script type=\"module\">\n{}\n//# sourceURL={}\n</script>\n",
            crate::assets::EMOJI_LOADER.trim_end(),
            String::from_utf8_lossy(&loader_url)
        )
        .as_bytes(),
    );
    Ok(out)
}

/// Cached wrapper for [`font_faces`] keyed by `(ResolvedData, theme_uri)`.
/// Checks the same unhooked guards before reusing cached `@font-face` markup.
fn font_faces_cached<C: ThemeContext>(
    ctx: &mut C,
    resolved: &crate::theme_json::ResolvedData,
) -> Result<Vec<u8>, ThemeError> {
    require_unhooked(ctx, "wp_theme_json_get_font_families")?;
    require_unhooked(ctx, "font_face_font_display")?;
    require_unhooked(ctx, "theme_file_uri")?;
    let theme_uri = crate::patterns::template_directory_uri(ctx)?;
    if let Some(cached) = resolved.cached_font_faces(&theme_uri) {
        return Ok(cached);
    }
    let out = font_faces(ctx, resolved.data())?;
    resolved.store_font_faces(theme_uri, out.clone());
    Ok(out)
}

/// wp_print_font_faces for the theme.json font families
/// (WP_Font_Face_Resolver::get_fonts_from_theme_json and WP_Font_Face).
pub(crate) fn font_faces<C: ThemeContext>(
    ctx: &mut C,
    merged: &Json,
) -> Result<Vec<u8>, ThemeError> {
    require_unhooked(ctx, "wp_theme_json_get_font_families")?;
    let mut families = Vec::new();
    for origin in ["default", "theme", "custom"] {
        families.extend(
            merged["settings"]["typography"]["fontFamilies"][origin]
                .as_array()
                .into_iter()
                .flatten()
                .cloned(),
        );
    }
    print_font_faces(ctx, &families)
}

/// wp_print_font_faces for both admin_print_styles callbacks:
/// wp_print_font_faces() (the theme.json families) followed by
/// wp_print_font_faces_from_style_variations().
pub fn admin_font_faces<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    use std::collections::HashMap;
    use std::sync::{Arc, OnceLock, RwLock};
    type VariationFontCache = RwLock<HashMap<&'static str, Arc<Vec<Json>>>>;
    static VARIATION_FONTS: OnceLock<VariationFontCache> = OnceLock::new();

    let resolved = crate::global_styles::merged_resolved(ctx)?;
    let mut out = font_faces_cached(ctx, &resolved)?;
    // A classic or drop-in theme (no bundled theme.json) has no style variations.
    if crate::classic::loaded(ctx).is_some() || ctx.theme_state().dropin_stylesheet.is_some() {
        return Ok(out);
    }
    let theme = crate::bundled::active(ctx)?;
    let cache = VARIATION_FONTS.get_or_init(Default::default);
    let families = if let Some(hit) = cache.read().expect("variation fonts").get(theme.stylesheet) {
        Arc::clone(hit)
    } else {
        // WP_Font_Face_Resolver::get_fonts_from_style_variations: every theme
        // style variation (no blockTypes) in ksort()ed path order contributes its
        // settings.typography.fontFamilies.theme list.
        let mut parsed = Vec::new();
        for (_, source) in theme.style_variations.iter().copied() {
            let variation: Json = serde_json::from_str(source)
                .map_err(|_| ThemeError::Unsupported("invalid style variation JSON".into()))?;
            if variation.get("blockTypes").is_some() {
                continue;
            }
            // new WP_Theme_JSON( $variation ) keys the file's preset list by
            // the 'theme' origin.
            let list = &variation["settings"]["typography"]["fontFamilies"];
            if list.is_object() {
                return Err(ThemeError::Unsupported(
                    "origin-keyed variation presets".into(),
                ));
            }
            parsed.extend(list.as_array().into_iter().flatten().cloned());
        }
        let arc = Arc::new(parsed);
        let mut guard = cache.write().expect("variation fonts");
        Arc::clone(guard.entry(theme.stylesheet).or_insert(arc))
    };
    out.extend(print_font_faces(ctx, &families)?);
    Ok(out)
}

/// wp_print_font_faces( $fonts ) for theme font families.
fn print_font_faces<C: ThemeContext>(
    ctx: &mut C,
    families: &[Json],
) -> Result<Vec<u8>, ThemeError> {
    require_unhooked(ctx, "font_face_font_display")?;
    require_unhooked(ctx, "theme_file_uri")?;
    let theme_uri = crate::patterns::template_directory_uri(ctx)?;
    let php_empty = |value: &Json| match value {
        Json::Null => true,
        Json::Bool(b) => !b,
        Json::Number(n) => n.as_f64() == Some(0.0),
        Json::String(s) => s.is_empty() || s == "0",
        Json::Array(a) => a.is_empty(),
        Json::Object(o) => o.is_empty(),
    };
    let mut rules = Vec::new();
    // WP_Font_Face_Resolver::parse_settings, per family.
    {
        for family in families {
            let Some(faces) = family["fontFace"].as_array().filter(|f| !f.is_empty()) else {
                continue;
            };
            if php_empty(&family["fontFamily"]) {
                continue;
            }
            // maybe_parse_name_from_comma_separated_list.
            let Some(definition) = family["fontFamily"].as_str() else {
                return unsupported("non-string font family definitions");
            };
            let name = definition
                .split(',')
                .next()
                .unwrap_or_default()
                .trim()
                .trim_matches(|c| c == '"' || c == '\'');
            if name.is_empty() {
                continue;
            }
            for face in faces {
                let Some(map) = face.as_object() else {
                    return unsupported("non-object font faces");
                };
                // convert_font_face_properties: font-family is appended, the
                // src placeholders resolve, then keys become kebab-case (a
                // renamed key moves to the end; an existing one keeps its slot).
                let mut props: Vec<(String, Json)> =
                    map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                match props.iter_mut().find(|(k, _)| k == "font-family") {
                    Some(entry) => entry.1 = Json::String(name.into()),
                    None => props.push(("font-family".into(), Json::String(name.into()))),
                }
                if let Some((_, src)) = props.iter_mut().find(|(k, _)| k == "src")
                    && !php_empty(src)
                {
                    let list = match src {
                        Json::String(s) => vec![Json::String(s.clone())],
                        Json::Array(a) => a.clone(),
                        _ => return unsupported("font face src values"),
                    };
                    *src = Json::Array(
                        list.into_iter()
                            .map(
                                |url| match url.as_str().and_then(|u| u.strip_prefix("file:./")) {
                                    Some(path) => Json::String(format!(
                                        "{theme_uri}/{}",
                                        path.trim_start_matches('/')
                                    )),
                                    None => url,
                                },
                            )
                            .collect(),
                    );
                }
                let keys: Vec<String> = props.iter().map(|(k, _)| k.clone()).collect();
                for key in keys {
                    if !key.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-') {
                        return unsupported("font face property names");
                    }
                    let kebab: String = key
                        .chars()
                        .flat_map(|c| {
                            if c.is_ascii_uppercase() {
                                vec!['-', c.to_ascii_lowercase()]
                            } else {
                                vec![c]
                            }
                        })
                        .collect();
                    if kebab == key {
                        continue;
                    }
                    let at = props.iter().position(|(k, _)| *k == key).unwrap();
                    let (_, value) = props.remove(at);
                    match props.iter_mut().find(|(k, _)| *k == kebab) {
                        Some(entry) => entry.1 = value,
                        None => props.push((kebab, value)),
                    }
                }
                // validate_font_face_declarations: wp_parse_args over the defaults.
                let mut face: Vec<(String, Json)> = vec![
                    ("font-family".into(), Json::String(String::new())),
                    ("font-style".into(), Json::String("normal".into())),
                    ("font-weight".into(), Json::String("400".into())),
                    ("font-display".into(), Json::String("fallback".into())),
                ];
                for (key, value) in props {
                    match face.iter_mut().find(|(k, _)| *k == key) {
                        Some(entry) => entry.1 = value,
                        None => face.push((key, value)),
                    }
                }
                let get = |face: &[(String, Json)], key: &str| {
                    face.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
                };
                let family_value = get(&face, "font-family").unwrap_or(Json::Null);
                if php_empty(&family_value) || !family_value.is_string() {
                    continue;
                }
                let src = get(&face, "src").unwrap_or(Json::Null);
                let sources: Vec<String> = match &src {
                    Json::String(s) if !s.is_empty() && s != "0" => vec![s.clone()],
                    Json::Array(a) if !a.is_empty() => {
                        let mut out = Vec::new();
                        for item in a {
                            match item.as_str() {
                                Some(s) if !s.is_empty() && s != "0" => out.push(s.to_string()),
                                _ => return unsupported("invalid font face sources"),
                            }
                        }
                        out
                    }
                    _ => continue,
                };
                let weight = get(&face, "font-weight").unwrap_or(Json::Null);
                if !weight.is_string() && !weight.is_i64() {
                    continue;
                }
                let display = get(&face, "font-display").unwrap_or(Json::Null);
                if !matches!(
                    display.as_str(),
                    Some("auto" | "block" | "fallback" | "swap" | "optional")
                ) {
                    face.iter_mut()
                        .find(|(k, _)| k == "font-display")
                        .unwrap()
                        .1 = Json::String("fallback".into());
                }
                face.retain(|(k, _)| {
                    matches!(
                        k.as_str(),
                        "ascent-override"
                            | "descent-override"
                            | "font-display"
                            | "font-family"
                            | "font-stretch"
                            | "font-style"
                            | "font-weight"
                            | "font-variant"
                            | "font-feature-settings"
                            | "font-variation-settings"
                            | "line-gap-override"
                            | "size-adjust"
                            | "src"
                            | "unicode-range"
                    )
                });
                // order_src: data URIs, then woff2, woff, ttf, eot, otf
                // (one URL per extension, the last one winning).
                let mut ordered: Vec<String> = Vec::new();
                let mut by_format: Vec<(String, String)> = Vec::new();
                for url in &sources {
                    if url.trim().starts_with("data:") {
                        return unsupported("data URI font sources");
                    }
                    let file = url.rsplit('/').next().unwrap_or(url);
                    let ext = file.rsplit_once('.').map_or("", |(_, e)| e).to_string();
                    match by_format.iter_mut().find(|(e, _)| *e == ext) {
                        Some(entry) => entry.1 = url.clone(),
                        None => by_format.push((ext, url.clone())),
                    }
                }
                for (ext, format) in [
                    ("woff2", "woff2"),
                    ("woff", "woff"),
                    ("ttf", "truetype"),
                    ("eot", "embedded-opentype"),
                    ("otf", "opentype"),
                ] {
                    if let Some((_, url)) =
                        by_format.iter().find(|(e, u)| e == ext && !u.is_empty())
                    {
                        ordered.push(format!("url('{url}') format('{format}')"));
                    }
                }
                // build_font_face_css.
                let mut css = String::new();
                for (key, value) in &face {
                    let text = match key.as_str() {
                        "src" => ordered.join(", "),
                        "font-family" => {
                            let family = value.as_str().unwrap_or_default();
                            if family.contains(' ') && !family.contains(['"', '\'']) {
                                format!("\"{family}\"")
                            } else {
                                family.to_string()
                            }
                        }
                        _ => match value {
                            Json::String(s) => s.clone(),
                            Json::Number(n) => n.to_string(),
                            _ if php_empty(value) => String::new(),
                            _ => return unsupported("font face property values"),
                        },
                    };
                    if !text.is_empty() && text != "0" {
                        css.push_str(&format!("{key}:{text};"));
                    }
                }
                if css.contains(['<', '>']) {
                    return unsupported("font face CSS needing wp_strip_all_tags");
                }
                rules.push(format!("@font-face{{{css}}}"));
            }
        }
    }
    if rules.is_empty() {
        return Ok(Vec::new());
    }
    Ok(format!(
        "<style class=\"wp-fonts-local\">\n{}\n</style>\n",
        rules.join("\n")
    )
    .into_bytes())
}

/// sanitize_html_class() without a fallback: %-encoded octets are removed,
/// then everything but A-Z, a-z, 0-9, _ and - (sanitize_html_class
/// callbacks are refused by the caller).
pub(crate) fn sanitize_html_class_plain(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < value.len() {
        if value[i] == b'%'
            && value.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
            && value.get(i + 2).is_some_and(u8::is_ascii_hexdigit)
        {
            i += 3;
            continue;
        }
        out.push(value[i]);
        i += 1;
    }
    sanitize_class(&out)
}

fn sanitize_class(value: &[u8]) -> Vec<u8> {
    value
        .iter()
        .copied()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        .collect()
}

/// get_body_class() for the bundled block theme.
pub(crate) fn body_class<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    queried: &Option<QueriedObject>,
) -> Result<Vec<u8>, ThemeError> {
    Ok(body_classes(ctx, main, queried)?.join(&b' '))
}

/// get_body_class() without extra classes. The bundled block theme supports
/// responsive-embeds and neither a custom background nor a custom logo; a
/// classic theme reads its own supports and theme mods, and its
/// `body_class` filter callbacks run.
pub(crate) fn body_classes<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    queried: &Option<QueriedObject>,
) -> Result<Vec<Vec<u8>>, ThemeError> {
    let classic = crate::classic::loaded(ctx);
    require_unhooked(ctx, "sanitize_html_class")?;
    let f = main.flags;
    let mut classes: Vec<Vec<u8>> = Vec::new();
    if wprs_feeds::i18n::is_rtl(ctx)? {
        classes.push(b"rtl".to_vec());
    }
    if is_front_page(ctx, main, queried)? {
        classes.push(b"home".to_vec());
    }
    if f.is_home {
        classes.push(b"blog".to_vec());
    }
    if f.is_privacy_policy {
        classes.push(b"privacy-policy".to_vec());
    }
    if f.is_archive {
        classes.push(b"archive".to_vec());
    }
    if f.is_date {
        classes.push(b"date".to_vec());
    }
    if f.is_search {
        classes.push(b"search".to_vec());
        classes.push(if main.posts.is_empty() {
            b"search-no-results".to_vec()
        } else {
            b"search-results".to_vec()
        });
    }
    if f.is_paged {
        classes.push(b"paged".to_vec());
    }
    if f.is_attachment {
        return unsupported("attachment body classes");
    }
    if f.is_404 {
        classes.push(b"error404".to_vec());
    }
    if f.is_singular {
        let Some(QueriedObject::Post(post)) = queried else {
            return unsupported("singular body classes without a post");
        };
        let id = post_id(post);
        let post_type = content::field(post, "post_type");
        classes.push(b"wp-singular".to_vec());
        let template = wprs_query::cache::get_meta_single(
            ctx,
            wprs_query::cache::MetaGroup::Post,
            id,
            b"_wp_page_template",
        )?
        .unwrap_or_default();
        // is_page_template(): get_page_template_slug() is non-empty.
        if !template.is_empty() && template != b"default" {
            require_unhooked(ctx, "sanitize_html_class")?;
            classes.push([post_type.as_slice(), b"-template"].concat());
            for part in template.split(|c| *c == b'/') {
                // basename( $part, '.php' ).
                let base = part
                    .strip_suffix(b".php")
                    .filter(|b| !b.is_empty())
                    .unwrap_or(part);
                let base: Vec<u8> = base
                    .iter()
                    .map(|c| if matches!(c, b'.' | b'/') { b'-' } else { *c })
                    .collect();
                classes.push(
                    [
                        post_type.as_slice(),
                        b"-template-",
                        &sanitize_html_class_plain(&base),
                    ]
                    .concat(),
                );
            }
            let whole: Vec<u8> = template
                .iter()
                .map(|c| if *c == b'.' { b'-' } else { *c })
                .collect();
            classes.push(
                [
                    post_type.as_slice(),
                    b"-template-",
                    &sanitize_html_class_plain(&whole),
                ]
                .concat(),
            );
        } else {
            classes.push([post_type.as_slice(), b"-template-default"].concat());
        }
        if f.is_single {
            classes.push(b"single".to_vec());
            classes.push([b"single-".as_slice(), &sanitize_class(&post_type)].concat());
            classes.push(format!("postid-{id}").into_bytes());
            if post_type == b"post" {
                // get_post_format(): the first cached post_format term.
                let format: Vec<Vec<u8>> =
                    wprs_feeds::terms::get_the_terms(ctx, id, "post_format")?
                        .iter()
                        .map(|row| content::field(row, "slug"))
                        .collect();
                match format.first() {
                    Some(slug) => {
                        let slug = content::replace(slug, b"post-format-", b"");
                        classes
                            .push([b"single-format-".as_slice(), &sanitize_class(&slug)].concat());
                    }
                    None => classes.push(b"single-format-standard".to_vec()),
                }
            }
        }
        if f.is_page {
            classes.push(b"page".to_vec());
            classes.push(format!("page-id-{id}").into_bytes());
            let p = ctx.table_prefix();
            let children = ctx.query_column(&format!("SELECT ID FROM {p}posts WHERE post_parent = {id} AND post_type = 'page' AND post_status = 'publish' LIMIT 1"))?;
            if !children.is_empty() {
                classes.push(b"page-parent".to_vec());
            }
            let parent = Value::String(content::field(post, "post_parent")).to_int();
            if parent != 0 {
                classes.push(b"page-child".to_vec());
                classes.push(format!("parent-pageid-{parent}").into_bytes());
            }
        }
    } else if f.is_archive {
        if f.is_post_type_archive {
            return unsupported("post type archive body classes");
        } else if f.is_author {
            classes.push(b"author".to_vec());
            if let Some(QueriedObject::User(id)) = queried
                && let Some(nicename) = user_nicename(ctx, *id)?
            {
                let class = sanitize_class(&nicename);
                let class = if class.is_empty() {
                    id.to_string().into_bytes()
                } else {
                    class
                };
                classes.push([b"author-".as_slice(), &class].concat());
                classes.push(format!("author-{id}").into_bytes());
            }
        } else if f.is_category || f.is_tag {
            let prefix: &[u8] = if f.is_category { b"category" } else { b"tag" };
            classes.push(prefix.to_vec());
            if let Some(QueriedObject::Term(term)) = queried {
                let id = term_field(term, "term_id");
                let mut class = sanitize_class(&term_field(term, "slug"));
                if class.is_empty() {
                    class = id.clone();
                }
                if Value::String(class.clone()).numeric_value().is_some()
                    || class.iter().all(|c| *c == b'-')
                {
                    class = id.clone();
                }
                classes.push([prefix, b"-", &class].concat());
                classes.push([prefix, b"-", &id].concat());
            }
        } else if f.is_tax
            && let Some(QueriedObject::Term(term)) = queried
        {
            {
                let id = term_field(term, "term_id");
                let mut class = sanitize_class(&term_field(term, "slug"));
                if class.is_empty() {
                    class = id.clone();
                }
                if Value::String(class.clone()).numeric_value().is_some()
                    || class.iter().all(|c| *c == b'-')
                {
                    class = id.clone();
                }
                classes.push(
                    [
                        b"tax-".as_slice(),
                        &sanitize_class(&term_field(term, "taxonomy")),
                    ]
                    .concat(),
                );
                classes.push([b"term-".as_slice(), &class].concat());
                classes.push([b"term-".as_slice(), &id].concat());
            }
        }
    }
    if wprs_query::QueryContext::current_user_id(ctx) != 0 {
        classes.push(b"logged-in".to_vec());
        if ctx.theme_state().admin_bar {
            classes.push(b"admin-bar".to_vec());
            classes.push(b"no-customize-support".to_vec());
        }
    }
    if classic.is_some() {
        use crate::classic::supports::current_theme_supports;
        if current_theme_supports(ctx, "custom-background", &[])?
            && crate::classic::mods::has_custom_background(ctx)?
        {
            classes.push(b"custom-background".to_vec());
        }
        if crate::classic::mods::has_custom_logo(ctx)? {
            classes.push(b"wp-custom-logo".to_vec());
        }
        if current_theme_supports(ctx, "responsive-embeds", &[])? {
            classes.push(b"wp-embed-responsive".to_vec());
        }
    } else {
        if crate::classic::mods::has_custom_logo(ctx)? {
            classes.push(b"wp-custom-logo".to_vec());
        }
        classes.push(b"wp-embed-responsive".to_vec());
    }
    let mut page = paged(main, "page");
    if page < 2 {
        page = paged(main, "paged");
    }
    if page > 1 && !f.is_404 {
        classes.push(format!("paged-{page}").into_bytes());
        let kind = if f.is_single {
            Some("single")
        } else if f.is_page {
            Some("page")
        } else if f.is_category {
            Some("category")
        } else if f.is_tag {
            Some("tag")
        } else if f.is_date {
            Some("date")
        } else if f.is_author {
            Some("author")
        } else if f.is_search {
            Some("search")
        } else {
            None
        };
        if let Some(kind) = kind {
            classes.push(format!("{kind}-paged-{page}").into_bytes());
        }
    }
    let template = option(ctx, "template")?;
    classes.push([b"wp-theme-".as_slice(), &sanitize_class(&template)].concat());
    if let Some((stylesheet, template)) = classic
        && stylesheet != template
    {
        classes.push(
            [
                b"wp-child-theme-".as_slice(),
                &sanitize_class(stylesheet.as_bytes()),
            ]
            .concat(),
        );
    }
    let mut escaped = Vec::new();
    for class in classes {
        escaped.push(esc_attr(ctx, &class)?);
    }
    let mut list = wprs_php::PhpArray::new();
    for (i, class) in escaped.into_iter().enumerate() {
        list.insert(Key::Int(i as i64), Value::String(class));
    }
    let filtered = apply_filters(
        ctx,
        "body_class",
        Value::Array(list),
        &[Value::Array(wprs_php::PhpArray::new())],
    );
    crate::classic::take_hook_error(ctx)?;
    let Value::Array(filtered) = filtered else {
        return unsupported("non-array body_class filter results");
    };
    escaped = Vec::new();
    for (_, class) in filtered.iter() {
        match class {
            Value::String(s) => escaped.push(s.clone()),
            _ => return unsupported("non-string body classes"),
        }
    }
    let mut unique: Vec<Vec<u8>> = Vec::new();
    for class in escaped {
        if !unique.contains(&class) {
            unique.push(class);
        }
    }
    Ok(unique)
}

/// rest_get_queried_resource_route.
fn resource_route(main: &WpQuery, queried: &Option<QueriedObject>) -> Result<String, ThemeError> {
    let f = main.flags;
    Ok(if f.is_singular {
        match queried {
            Some(QueriedObject::Post(post)) => match content::field(post, "post_type").as_slice() {
                b"post" => format!("/wp/v2/posts/{}", post_id(post)),
                b"page" => format!("/wp/v2/pages/{}", post_id(post)),
                _ => return unsupported("REST routes for other post types"),
            },
            _ => String::new(),
        }
    } else if f.is_category || f.is_tag || f.is_tax {
        match queried {
            Some(QueriedObject::Term(term)) => match term_field(term, "taxonomy").as_slice() {
                b"category" => format!(
                    "/wp/v2/categories/{}",
                    String::from_utf8_lossy(&term_field(term, "term_id"))
                ),
                b"post_tag" => format!(
                    "/wp/v2/tags/{}",
                    String::from_utf8_lossy(&term_field(term, "term_id"))
                ),
                // rest_get_route_for_term: post_format is not shown in REST.
                b"post_format" => String::new(),
                _ => return unsupported("REST routes for other taxonomies"),
            },
            _ => String::new(),
        }
    } else if f.is_author {
        let id = match queried {
            Some(QueriedObject::User(id)) => *id,
            _ => paged(main, "author"),
        };
        format!("/wp/v2/users/{id}")
    } else {
        String::new()
    })
}

/// template-canvas.php for the resolved block template.
pub fn render<C: ThemeContext>(ctx: &mut C, main: &WpQuery) -> Result<Vec<u8>, ThemeError> {
    for hook in [
        "wp_body_open",
        "wp_print_styles",
        "wp_print_footer_scripts",
        "styles_inline_size_limit",
        "wp_img_tag_add_auto_sizes",
        "should_load_separate_core_block_assets",
        "should_load_block_assets_on_demand",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let template_html = crate::canvas::template_html(ctx, main)?;
    let (queried, _) = get_queried_object(ctx, main)?;
    let site = site_url(ctx, "")?;
    let resolved = crate::global_styles::merged_resolved(ctx)?;

    // Styles enqueued while rendering the template.
    let mut styles = Styles::default();
    let theme = crate::bundled::active(ctx)?;
    let rtl = wprs_feeds::i18n::is_rtl(ctx)?;
    for handle in ctx.render_state().enqueued_styles.clone() {
        if handle == "wp-mediaelement" {
            // wp_audio_shortcode() / wp_video_shortcode().
            for (handle, path, ver, deps) in [
                (
                    "mediaelement",
                    "mediaelementplayer-legacy.min.css",
                    "4.2.17",
                    vec![],
                ),
                (
                    "wp-mediaelement",
                    "wp-mediaelement.min.css",
                    "7.2",
                    vec!["mediaelement".to_string()],
                ),
            ] {
                styles.register(Style {
                    handle: handle.into(),
                    src: Some(
                        [
                            site.as_slice(),
                            b"/wp-includes/js/mediaelement/",
                            path.as_bytes(),
                        ]
                        .concat(),
                    ),
                    file: None,
                    ver: ver.into(),
                    deps,
                    after: Vec::new(),
                    inlined_src: None,
                    media: None,
                });
            }
            styles.enqueue(&handle);
            continue;
        }
        let Some(mut style) = crate::styles::block_style_for(&handle, &site, rtl) else {
            return unsupported(&format!("style handle {handle}"));
        };
        // enqueue_block_styles_assets: register_block_style() inline CSS is
        // added to the block's own style handle.
        for (block, css) in theme.block_styles {
            if handle.strip_prefix("wp-block-") == block.strip_prefix("core/") {
                style.after.push((*css).into());
            }
        }
        styles.register(style);
        styles.enqueue(&handle);
        // wp_enqueue_block_style(): the render_block_{$block} filter
        // enqueues the theme stylesheet after the block's own handle.
        for (block, sheet) in theme.block_stylesheets {
            // Only a rendered block runs the callback; other code (the comment
            // form, password forms) may enqueue the block's handle alone.
            let rendered = ctx
                .render_state()
                .rendered_blocks
                .iter()
                .any(|name| name == block);
            if rendered && handle.strip_prefix("wp-block-") == block.strip_prefix("core/") {
                let theme_uri = crate::patterns::template_directory_uri(ctx)?;
                styles.register(Style {
                    handle: sheet.handle.into(),
                    src: Some(format!("{theme_uri}/{}", sheet.path).into_bytes()),
                    file: Some(sheet.css),
                    ver: sheet.ver.into(),
                    deps: Vec::new(),
                    after: Vec::new(),
                    inlined_src: None,
                    media: None,
                });
                styles.enqueue(sheet.handle);
            }
        }
    }
    let block_handles: Vec<String> = styles.queue.clone();

    let mut head = Vec::new();
    if ctx.theme_state().admin_bar {
        for (handle, deps) in [
            ("dashicons", Vec::new()),
            ("admin-bar", vec!["dashicons".into()]),
        ] {
            let mut after = Vec::new();
            if handle == "admin-bar" {
                after.push("\n\t\t@media screen { html { margin-top: 32px !important; } }\n\t\t@media screen and ( max-width: 782px ) { html { margin-top: 46px !important; } }\n\t".into());
                after.push("@media print { #wpadminbar { display:none; } }".into());
            }
            styles.register(Style {
                handle: handle.into(),
                src: Some(
                    [
                        site.as_slice(),
                        format!("/wp-includes/css/{handle}.min.css").as_bytes(),
                    ]
                    .concat(),
                ),
                file: None,
                ver: "7.2".into(),
                deps,
                after,
                inlined_src: None,
                media: None,
            });
        }
        styles.queue.insert(0, "admin-bar".into());
    }
    // wp_head priority 0: viewport meta and the auto-sizes fix.
    head.extend(b"<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" />\n");
    let mut auto_sizes = Styles::inline_only("wp-img-auto-sizes-contain");
    auto_sizes.after.push(
        "img:is([sizes=auto i],[sizes^=\"auto,\" i]){contain-intrinsic-size:3000px 1500px}".into(),
    );
    styles.register(auto_sizes);
    styles.queue.insert(0, "wp-img-auto-sizes-contain".into());
    // Priority 1: title, wp_enqueue_scripts, robots, wp_maybe_inline_styles.
    // wp_robots, then _block_template_render_title_tag (added after it).
    head.extend(robots(ctx, main)?);
    // wp_post_preview_js (priority 1, registered after wp_robots).
    if main.flags.is_preview
        && let Some(post) = ctx.feed_state().post.clone()
    {
        head.extend(post_preview_js_tag(ctx, &post)?);
    }
    let title = document_title(ctx, main, &queried)?;
    head.extend([b"<title>".as_slice(), &title, b"</title>\n"].concat());
    // wp_enqueue_scripts.
    let variations = ctx.theme_state().variation_styles.clone();
    if !variations.is_empty() {
        let mut style = Styles::inline_only("block-style-variation-styles");
        style.deps = vec!["wp-block-library".into(), "global-styles".into()];
        style.after = variations;
        styles.register(style);
        styles.enqueue("block-style-variation-styles");
    }
    // wp_enqueue_block_custom_css (priority 1, after the variation styles).
    let custom_css = crate::custom_css::styles(ctx);
    if !custom_css.is_empty() {
        let mut style = Styles::inline_only(crate::custom_css::HANDLE);
        style.deps = vec!["wp-block-library".into(), "global-styles".into()];
        style.after = custom_css;
        styles.register(style);
        styles.enqueue(crate::custom_css::HANDLE);
    }
    let mut emoji = Styles::inline_only("wp-emoji-styles");
    emoji.after.push("\n\timg.wp-smiley, img.emoji {\n\t\tdisplay: inline !important;\n\t\tborder: none !important;\n\t\tbox-shadow: none !important;\n\t\theight: 1em !important;\n\t\twidth: 1em !important;\n\t\tmargin: 0 0.07em !important;\n\t\tvertical-align: -0.1em !important;\n\t\tbackground: none !important;\n\t\tpadding: 0 !important;\n\t}".into());
    styles.register(emoji);
    styles.enqueue("wp-emoji-styles");
    styles.register(Style {
        handle: "wp-block-library".into(),
        src: Some(b"/wp-includes/css/dist/block-library/common.min.css".to_vec()),
        file: Some(crate::assets::BLOCK_LIBRARY_COMMON),
        ver: "7.1.4".into(),
        deps: Vec::new(),
        after: Vec::new(),
        inlined_src: None,
        media: None,
    });
    styles.enqueue("wp-block-library");
    // wp_enqueue_global_styles and wp_add_global_styles_for_blocks.
    require_unhooked(ctx, "wp_get_custom_css")?;
    styles_for_blocks_cache(ctx, &resolved)?;
    let mut global = Styles::inline_only("global-styles");
    let base = resolved.global_base()?;
    if !base.is_empty() {
        global.after.push(base.to_owned());
    }
    for entry in resolved.block_node_styles()? {
        if let Some(handle) = &entry.core_handle
            && !block_handles.contains(handle)
        {
            continue;
        }
        if !entry.css.is_empty() {
            global.after.push(entry.css.clone());
        }
    }
    if !global.after.is_empty() {
        // WP_Duotone::output_global_styles (priority 11) adds the used
        // presets to the registered handle.
        if let Some(css) = crate::duotone::used_presets_css(ctx) {
            global.after.push(css);
        }
        styles.register(global);
        styles.enqueue("global-styles");
    }
    // WP_Duotone::output_block_styles (priority 9), then
    // wp_enqueue_stored_styles.
    crate::duotone::output_block_styles(ctx)?;
    let supports = ctx.theme_state().layout_styles.css();
    if !supports.is_empty() {
        let mut style = Styles::inline_only("core-block-supports");
        style.after.push(supports);
        styles.register(style);
        styles.enqueue("core-block-supports");
    }
    // wp_enqueue_block_template_skip_link.
    styles.register(Style {
        handle: "wp-block-template-skip-link".into(),
        src: Some(b"/wp-includes/css/wp-block-template-skip-link.min.css".to_vec()),
        file: Some(crate::assets::SKIP_LINK),
        ver: "7.1.4".into(),
        deps: Vec::new(),
        after: Vec::new(),
        inlined_src: None,
        media: None,
    });
    styles.enqueue("wp-block-template-skip-link");
    // The theme's own stylesheet (twentytwentyfive_enqueue_styles).
    if let Some(style) = &theme.style {
        let theme_uri = crate::patterns::template_directory_uri(ctx)?;
        styles.register(Style {
            handle: style.handle.into(),
            src: Some(format!("{theme_uri}/{}", style.path).into_bytes()),
            file: Some(style.css),
            ver: style.ver.into(),
            deps: Vec::new(),
            after: Vec::new(),
            inlined_src: None,
            media: None,
        });
        styles.enqueue(style.handle);
    }
    styles.maybe_inline(40000);
    // Priority 2-3: feed links.
    head.extend(feeds(ctx, main, &queried)?);
    // Priority 4: oEmbed discovery for singular posts.
    head.extend(oembed_discovery_links(ctx, main, &queried)?);
    // Priority 8: wp_print_styles.
    let queue = styles.queue.clone();
    head.extend(print_styles(ctx, &mut styles, &queue)?);
    head.extend(crate::customize_preview::preview_style_tag(ctx)?);
    // Priority 9: wp_print_head_scripts.
    head.extend(crate::comments::head_scripts(ctx)?);
    // Priority 10.
    head.extend(rest_output_link(ctx, main, &queried)?);
    head.extend(rsd_link(ctx)?);
    head.extend(generator(ctx)?);
    head.extend(canonical_and_shortlink(ctx, main, &queried)?);
    if crate::customize_preview::is_active(ctx) {
        head.extend(crate::customize_preview::loading_style());
        head.extend(crate::customize_preview::remove_frameless_script(ctx));
    }
    let (module_head, module_foot) = modules(ctx)?;
    head.extend(module_head);
    // wp_enqueue_block_support_styles closures, added while blocks rendered.
    head.extend(crate::block_settings::printed(ctx));
    // Priority 50: fonts.
    head.extend(font_faces_cached(ctx, &resolved)?);
    // Priority 99: wp_site_icon.
    head.extend(site_icon_tags(ctx)?);
    // Priority 101: wp_custom_css_cb.
    head.extend(crate::customize_preview::custom_css_tag(ctx)?);

    // wp_footer: late styles and footer scripts.
    let mut foot = Vec::new();
    let late: Vec<String> = styles
        .queue
        .iter()
        .filter(|h| !styles.done.contains(h))
        .cloned()
        .collect();
    if !late.is_empty() {
        return unsupported("styles enqueued after wp_head");
    }
    // wp_footer priority 0: wp_underscore_playlist_templates (added by
    // wp_playlist_scripts while the content rendered).
    if crate::playlist_shortcode::templates_loaded(ctx) {
        foot.extend(crate::playlist_shortcode::TEMPLATES.as_bytes());
    }
    // wp_footer priority 10, registered before the script-module hooks.
    foot.extend(speculation_rules(ctx)?);
    foot.extend(crate::duotone::output_footer_assets(ctx)?);
    foot.extend(module_foot);
    foot.extend(crate::admin_bar::scripts(ctx)?);
    foot.extend(crate::comments::footer_scripts(ctx)?);
    foot.extend(crate::customize_preview::preview_footer_scripts(ctx)?);
    foot.extend(emoji_detection_script(ctx)?);
    foot.extend(crate::customize_preview::preview_settings_script(ctx)?);

    let toolbar = crate::admin_bar::render(ctx, main)?;
    let charset = option(ctx, "blog_charset")?;
    require_unhooked(ctx, "language_attributes")?;
    let lang_attrs = wprs_feeds::i18n::language_attributes(ctx, "html")?;
    let body_class = body_class(ctx, main, &queried)?;
    let charset = esc_attr(ctx, &charset)?;
    Ok([
        b"<!DOCTYPE html>\n<html ".as_slice(),
        &lang_attrs,
        b">\n<head>\n\t<meta charset=\"",
        &charset,
        b"\" />\n\t",
        &head,
        b"</head>\n\n<body class=\"",
        &body_class,
        b"\">\n\n",
        &toolbar,
        &template_html,
        b"\n",
        &foot,
        b"</body>\n</html>\n",
    ]
    .concat())
}

/// Render the active bundled block theme's header and footer template parts
/// together with all CSS (`<style>` / `<link>` tags + `@font-face` rules)
/// needed to display them with full WordPress block-theme fidelity.
///
/// Returns `Ok(Some((head_styles_html, header_html, footer_html)))` when a
/// bundled block theme is active, or `Ok(None)` otherwise.
pub fn render_header_footer_with_styles<C: ThemeContext>(
    ctx: &mut C,
) -> Result<Option<(String, String, String)>, ThemeError> {
    let (_, bundled) = crate::bundled::current(ctx)?;
    let Some(theme) = bundled else {
        return Ok(None);
    };
    let header_src = br#"<!-- wp:template-part {"slug":"header","tagName":"header"} /-->"#;
    let footer_src = br#"<!-- wp:template-part {"slug":"footer","tagName":"footer"} /-->"#;
    let header = wprs_blocks::render::do_blocks(ctx, header_src)
        .ok()
        .map(|(b, _)| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let footer = wprs_blocks::render::do_blocks(ctx, footer_src)
        .ok()
        .map(|(b, _)| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    if header.trim().is_empty() && footer.trim().is_empty() {
        return Ok(None);
    }

    let site = site_url(ctx, "")?;
    let resolved = crate::global_styles::merged_resolved(ctx)?;
    let rtl = wprs_feeds::i18n::is_rtl(ctx)?;
    let mut styles = Styles::default();
    let mut cached_theme_uri: Option<String> = None;

    for handle in ctx.render_state().enqueued_styles.clone() {
        let Some(mut style) = crate::styles::block_style_for(&handle, &site, rtl) else {
            continue;
        };
        for (block, css) in theme.block_styles {
            if handle.strip_prefix("wp-block-") == block.strip_prefix("core/") {
                style.after.push((*css).into());
            }
        }
        styles.register(style);
        styles.enqueue(&handle);
        for (block, sheet) in theme.block_stylesheets {
            let rendered = ctx
                .render_state()
                .rendered_blocks
                .iter()
                .any(|name| name == block);
            if rendered && handle.strip_prefix("wp-block-") == block.strip_prefix("core/") {
                let theme_uri = match &cached_theme_uri {
                    Some(uri) => uri.as_str(),
                    None => {
                        let uri = crate::patterns::template_directory_uri(ctx)?;
                        cached_theme_uri.insert(uri).as_str()
                    }
                };
                styles.register(Style {
                    handle: sheet.handle.into(),
                    src: Some(format!("{theme_uri}/{}", sheet.path).into_bytes()),
                    file: Some(sheet.css),
                    ver: sheet.ver.into(),
                    deps: Vec::new(),
                    after: Vec::new(),
                    inlined_src: None,
                    media: None,
                });
                styles.enqueue(sheet.handle);
            }
        }
    }
    let block_handles: Vec<String> = styles.queue.clone();

    let variations = ctx.theme_state().variation_styles.clone();
    if !variations.is_empty() {
        let mut style = Styles::inline_only("block-style-variation-styles");
        style.deps = vec!["wp-block-library".into(), "global-styles".into()];
        style.after = variations;
        styles.register(style);
        styles.enqueue("block-style-variation-styles");
    }
    let custom_css = crate::custom_css::styles(ctx);
    if !custom_css.is_empty() {
        let mut style = Styles::inline_only(crate::custom_css::HANDLE);
        style.deps = vec!["wp-block-library".into(), "global-styles".into()];
        style.after = custom_css;
        styles.register(style);
        styles.enqueue(crate::custom_css::HANDLE);
    }
    styles.register(Style {
        handle: "wp-block-library".into(),
        src: Some(b"/wp-includes/css/dist/block-library/common.min.css".to_vec()),
        file: Some(crate::assets::BLOCK_LIBRARY_COMMON),
        ver: "7.1.4".into(),
        deps: Vec::new(),
        after: Vec::new(),
        inlined_src: None,
        media: None,
    });
    styles.enqueue("wp-block-library");

    styles_for_blocks_cache(ctx, &resolved)?;
    let mut global = Styles::inline_only("global-styles");
    let base = resolved.global_base()?;
    if !base.is_empty() {
        global.after.push(base.to_owned());
    }
    for entry in resolved.block_node_styles()? {
        if let Some(handle) = &entry.core_handle
            && !block_handles.contains(handle)
        {
            continue;
        }
        if !entry.css.is_empty() {
            global.after.push(entry.css.clone());
        }
    }
    if !global.after.is_empty() {
        styles.register(global);
        styles.enqueue("global-styles");
    }
    let supports = ctx.theme_state().layout_styles.css();
    if !supports.is_empty() {
        let mut style = Styles::inline_only("core-block-supports");
        style.after.push(supports);
        styles.register(style);
        styles.enqueue("core-block-supports");
    }
    if let Some(style) = &theme.style {
        let theme_uri = match &cached_theme_uri {
            Some(uri) => uri.as_str(),
            None => {
                let uri = crate::patterns::template_directory_uri(ctx)?;
                cached_theme_uri.insert(uri).as_str()
            }
        };
        styles.register(Style {
            handle: style.handle.into(),
            src: Some(format!("{theme_uri}/{}", style.path).into_bytes()),
            file: Some(style.css),
            ver: style.ver.into(),
            deps: Vec::new(),
            after: Vec::new(),
            inlined_src: None,
            media: None,
        });
        styles.enqueue(style.handle);
    }
    styles.maybe_inline(40000);

    let mut head = Vec::new();
    let queue = styles.queue.clone();
    head.extend(print_styles(ctx, &mut styles, &queue)?);
    head.extend(crate::block_settings::printed(ctx));
    head.extend(font_faces_cached(ctx, &resolved)?);
    Ok(Some((
        String::from_utf8_lossy(&head).into_owned(),
        header,
        footer,
    )))
}

/// `get_oembed_endpoint_url( $permalink = '', $format = 'json' )`.
pub fn get_oembed_endpoint_url<C: ThemeContext>(
    ctx: &mut C,
    permalink: &[u8],
    format: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let mut url = rest_url(ctx, "/oembed/1.0/embed")?;
    if !permalink.is_empty() {
        let encoded = wprs_formatting::query_arg::urlencode(permalink);
        let mut args = vec![(b"url".to_vec(), Value::String(encoded))];
        if format != b"json" {
            args.push((b"format".to_vec(), Value::String(format.to_vec())));
        }
        url = wprs_formatting::query_arg::add_query_arg(ctx, &args, &url)
            .map_err(|e| ThemeError::Unsupported(e.0.into()))?;
    }
    Ok(wprs_hooks::apply_filters(
        ctx,
        "oembed_endpoint_url",
        Value::String(url),
        &[
            Value::String(permalink.to_vec()),
            Value::String(format.to_vec()),
        ],
    )
    .to_string_bytes())
}

/// `wp_oembed_add_discovery_links()` with explicit singular/post inputs.
pub fn wp_oembed_add_discovery_links<C: ThemeContext>(
    ctx: &mut C,
    is_singular: bool,
    post: Option<&wprs_query::Row>,
) -> Result<Vec<u8>, ThemeError> {
    let mut output = Vec::new();
    if is_singular && let Some(post) = post {
        require_unhooked(ctx, "is_post_embeddable")?;
        let post_type = content::field(post, "post_type");
        if matches!(post_type.as_slice(), b"post" | b"page" | b"attachment") {
            let permalink = content::get_permalink(ctx, post)?;
            for (title, kind, format) in [
                (
                    "oEmbed (JSON)",
                    "application/json+oembed",
                    b"json".as_slice(),
                ),
                ("oEmbed (XML)", "text/xml+oembed", b"xml".as_slice()),
            ] {
                let url = get_oembed_endpoint_url(ctx, &permalink, format)?;
                let href = esc_url(ctx, &url)?;
                output.extend(
                    [
                        format!(
                            "<link rel=\"alternate\" title=\"{title}\" type=\"{kind}\" href=\""
                        )
                        .as_bytes(),
                        &href,
                        b"\" />\n",
                    ]
                    .concat(),
                );
            }
        }
    }
    Ok(
        wprs_hooks::apply_filters(ctx, "oembed_discovery_links", Value::String(output), &[])
            .to_string_bytes(),
    )
}

/// wp_oembed_add_discovery_links().
pub(crate) fn oembed_discovery_links<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    queried: &Option<QueriedObject>,
) -> Result<Vec<u8>, ThemeError> {
    let post = match queried {
        Some(QueriedObject::Post(p)) => Some(p),
        _ => None,
    };
    wp_oembed_add_discovery_links(ctx, main.flags.is_singular, post)
}

/// rest_output_link_wp_head().
pub(crate) fn rest_output_link<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    queried: &Option<QueriedObject>,
) -> Result<Vec<u8>, ThemeError> {
    let mut head = Vec::new();
    let api = rest_url(ctx, "/")?;
    let api = esc_url(ctx, &api)?;
    head.extend(
        [
            b"<link rel=\"https://api.w.org/\" href=\"".as_slice(),
            &api,
            b"\" />",
        ]
        .concat(),
    );
    require_unhooked(ctx, "rest_queried_resource_route")?;
    let route = resource_route(main, queried)?;
    if !route.is_empty() {
        let href = rest_url(ctx, &route)?;
        let href = esc_url(ctx, &href)?;
        head.extend(
            [
                b"<link rel=\"alternate\" title=\"JSON\" type=\"application/json\" href=\""
                    .as_slice(),
                &href,
                b"\" />",
            ]
            .concat(),
        );
    }
    Ok(head)
}

/// rsd_link().
pub(crate) fn rsd_link<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let mut head = Vec::new();
    let rsd = site_url(ctx, "xmlrpc.php?rsd")?;
    let rsd = esc_url(ctx, &rsd)?;
    head.extend(
        [
            b"<link rel=\"EditURI\" type=\"application/rsd+xml\" title=\"RSD\" href=\"".as_slice(),
            &rsd,
            b"\" />\n",
        ]
        .concat(),
    );
    Ok(head)
}

/// wp_generator().
pub(crate) fn generator<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let mut head = Vec::new();
    require_unhooked(ctx, "get_the_generator_xhtml")?;
    head.extend(b"<meta name=\"generator\" content=\"WPRS 1.0.0\" />\n");
    Ok(head)
}

/// rel_canonical() and wp_shortlink_wp_head().
pub(crate) fn canonical_and_shortlink<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    queried: &Option<QueriedObject>,
) -> Result<Vec<u8>, ThemeError> {
    let mut head = Vec::new();
    if main.flags.is_singular
        && let Some(QueriedObject::Post(post)) = queried
    {
        // rel_canonical: wp_get_canonical_url( get_queried_object_id() ).
        if content::field(post, "post_status") == b"publish" {
            let mut canonical = content::get_permalink(ctx, post)?;
            // The canonical is for the current page: add its pagination.
            let page = paged(main, "page");
            if page >= 2 {
                if option(ctx, "permalink_structure")?.is_empty() {
                    canonical = wprs_formatting::query_arg::add_query_arg(
                        ctx,
                        &[(b"page".to_vec(), Value::Int(page))],
                        &canonical,
                    )
                    .map_err(|e| ThemeError::Unsupported(e.0.into()))?;
                } else {
                    let tail = wprs_feeds::permalinks::user_trailingslashit(
                        ctx,
                        page.to_string().into_bytes(),
                        "single_paged",
                    )?;
                    canonical = wprs_feeds::permalinks::trailingslashit(canonical);
                    canonical.extend(tail);
                }
            }
            // Comment pages link to get_comments_pagenum_link.
            let cpage = main
                .vars
                .get(&Key::from_bytes(b"cpage".to_vec()))
                .cloned()
                .unwrap_or(Value::Int(0));
            if cpage.to_bool() {
                canonical =
                    crate::comments::comments_pagenum_link_for(ctx, post, cpage.to_int(), 0)?;
            }
            let filtered = apply_filters(
                ctx,
                "get_canonical_url",
                Value::String(canonical),
                &[content::post_value(post)],
            );
            if !matches!(filtered, Value::Bool(false) | Value::Null) {
                let canonical = filtered.to_string_bytes();
                if !canonical.is_empty() && canonical != b"0" {
                    let canonical = esc_url(ctx, &canonical)?;
                    head.extend(
                        [
                            b"<link rel=\"canonical\" href=\"".as_slice(),
                            &canonical,
                            b"\" />\n",
                        ]
                        .concat(),
                    );
                }
            }
        }
        let shortlink = shortlink(ctx, post)?;
        if !shortlink.is_empty() && shortlink != b"0" {
            let shortlink = esc_url(ctx, &shortlink)?;
            head.extend(
                [
                    b"<link rel='shortlink' href='".as_slice(),
                    &shortlink,
                    b"' />\n",
                ]
                .concat(),
            );
        }
    }
    Ok(head)
}

/// rest_output_link_header and wp_shortlink_header.
pub fn link_headers<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
) -> Result<Vec<(String, String)>, ThemeError> {
    let (queried, _) = get_queried_object(ctx, main)?;
    let mut headers = Vec::new();
    let api = rest_url(ctx, "/")?;
    let api = wprs_formatting::query_arg::replace_all(&api, b"&#038;", b"&");
    headers.push((
        "Link".to_string(),
        format!(
            "<{}>; rel=\"https://api.w.org/\"",
            String::from_utf8_lossy(&api)
        ),
    ));
    let route = resource_route(main, &queried)?;
    if !route.is_empty() {
        let href = rest_url(ctx, &route)?;
        headers.push((
            "Link".to_string(),
            format!(
                "<{}>; rel=\"alternate\"; title=\"JSON\"; type=\"application/json\"",
                String::from_utf8_lossy(&href)
            ),
        ));
    }
    if main.flags.is_singular
        && let Some(QueriedObject::Post(post)) = &queried
    {
        let shortlink = shortlink(ctx, post)?;
        if !shortlink.is_empty() && shortlink != b"0" {
            headers.push((
                "Link".to_string(),
                format!("<{}>; rel=shortlink", String::from_utf8_lossy(&shortlink)),
            ));
        }
    }
    Ok(headers)
}

/// URL path of an option URL with a trailing slash, as
/// WP_URL_Pattern_Prefixer::get_default_contexts() derives each context.
fn context_path(url: &[u8]) -> Result<Vec<u8>, ThemeError> {
    let rest = url
        .strip_prefix(b"http://")
        .or_else(|| url.strip_prefix(b"https://"))
        .ok_or_else(|| ThemeError::Unsupported("non-HTTP URL pattern context".into()))?;
    let mut path = match rest.iter().position(|b| *b == b'/') {
        Some(i) => rest[i..].to_vec(),
        None => Vec::new(),
    };
    if path.iter().any(|b| b"?#".contains(b)) {
        return unsupported("URL pattern contexts with queries or fragments");
    }
    while path.ends_with(b"/") {
        path.pop();
    }
    path.push(b'/');
    // escape_pattern_string, and the brace grouping for ':' contexts.
    if path.iter().any(|b| b"+*?:{}()\\".contains(b)) {
        return unsupported("URL pattern contexts needing escapes");
    }
    Ok(path)
}

/// WP_URL_Pattern_Prefixer::prefix_path_pattern.
fn prefix_path_pattern(context: &[u8], pattern: &[u8]) -> Vec<u8> {
    let pattern = pattern.strip_prefix(context).unwrap_or(pattern);
    let mut start = 0;
    while pattern.get(start) == Some(&b'/') {
        start += 1;
    }
    [context, &pattern[start..]].concat()
}

/// A JSON string with JSON_HEX_TAG | JSON_UNESCAPED_SLASHES.
pub(crate) fn json_string(value: &[u8]) -> Result<String, ThemeError> {
    let text = std::str::from_utf8(value)
        .map_err(|_| ThemeError::Unsupported("non-UTF-8 speculation rule".into()))?;
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '<' => out.push_str("\\u003C"),
            '>' => out.push_str("\\u003E"),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            _ => return unsupported("speculation rules with non-ASCII or control characters"),
        }
    }
    out.push('"');
    Ok(out)
}

/// wp_print_speculation_rules with the default configuration.
pub(crate) fn speculation_rules<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    // wp_get_speculation_rules_configuration: logged-out pretty permalinks only.
    let permalinks = option(ctx, "permalink_structure")?;
    for hook in [
        "wp_speculation_rules_configuration",
        "wp_speculation_rules_href_exclude_paths",
        "wp_load_speculation_rules",
        "home_url",
        "site_url",
        "content_url",
        "plugins_url",
        "upload_dir",
        "stylesheet_directory_uri",
        "template_directory_uri",
        "wp_inline_script_attributes",
    ] {
        require_unhooked(ctx, hook)?;
    }
    if ctx.current_user_id() != 0 || permalinks.is_empty() {
        return Ok(Vec::new());
    }
    for name in ["upload_path", "upload_url_path"] {
        if !option(ctx, name)?.is_empty() {
            return unsupported("custom upload paths in speculation rules");
        }
    }
    let home = context_path(&option(ctx, "home")?)?;
    let site_url = option(ctx, "siteurl")?;
    let site = context_path(&site_url)?;
    let content = [site.as_slice(), b"wp-content/"].concat();
    let uploads = [content.as_slice(), b"uploads/"].concat();
    let plugins = [content.as_slice(), b"plugins/"].concat();
    let template = [
        content.as_slice(),
        b"themes/",
        &option(ctx, "stylesheet")?,
        b"/",
    ]
    .concat();
    let stylesheet = [
        content.as_slice(),
        b"themes/",
        &option(ctx, "template")?,
        b"/",
    ]
    .concat();
    let mut excludes: Vec<Vec<u8>> = Vec::new();
    for (context, pattern) in [
        (&site, b"/wp-*.php".as_slice()),
        (&site, b"/wp-admin/*"),
        (&uploads, b"/*"),
        (&content, b"/*"),
        (&plugins, b"/*"),
        (&template, b"/*"),
        (&stylesheet, b"/*"),
        (&home, b"/*\\?(.+)"),
    ] {
        let path = prefix_path_pattern(context, pattern);
        // array_unique keeps the first occurrence.
        if !excludes.contains(&path) {
            excludes.push(path);
        }
    }
    let excludes = excludes
        .iter()
        .map(|path| json_string(path))
        .collect::<Result<Vec<_>, _>>()?
        .join(",");
    let json = format!(
        "{{\"prefetch\":[{{\"source\":\"document\",\"where\":{{\"and\":[{{\"href_matches\":{}}},{{\"not\":{{\"href_matches\":[{excludes}]}}}},{{\"not\":{{\"selector_matches\":{}}}}},{{\"not\":{{\"selector_matches\":{}}}}}]}},\"eagerness\":\"conservative\"}}]}}",
        json_string(&prefix_path_pattern(&home, b"/*"))?,
        json_string(b"a[rel~=\"nofollow\"]")?,
        json_string(b".no-prefetch, .no-prefetch a")?,
    );
    Ok(format!("<script type=\"speculationrules\">\n{json}\n</script>\n").into_bytes())
}

/// The transient cache of wp_add_global_styles_for_blocks: reset when the
/// merged data's hash changed, filled with the block nodes' CSS, and saved
/// when either happened (wp_is_development_mode( 'theme' ) is false).
pub(crate) fn styles_for_blocks_cache<C: ThemeContext>(
    ctx: &mut C,
    resolved: &crate::theme_json::ResolvedData,
) -> Result<(), ThemeError> {
    let (hash, entries) = match resolved.block_style_cache()? {
        crate::theme_json::BlockStyleCache::Ready { hash, entries } => {
            (hash.as_str(), entries.as_slice())
        }
        crate::theme_json::BlockStyleCache::NonCanonicalHash => {
            return unsupported("global styles cache hashes of non-canonical numbers");
        }
        crate::theme_json::BlockStyleCache::NonCanonicalKey => {
            return unsupported("global styles cache keys of non-canonical numbers");
        }
    };
    let can_fast_verify = !ctx.option_flags().installing
        && !ctx
            .hooks()
            .observes_filter("pre_transient_wp_styles_for_blocks")
        && !ctx
            .hooks()
            .observes_filter("transient_wp_styles_for_blocks")
        && !ctx.hooks().observes_filter("pre_option")
        && !ctx
            .hooks()
            .observes_filter("pre_option__transient_wp_styles_for_blocks")
        && !ctx
            .hooks()
            .observes_filter("option__transient_wp_styles_for_blocks");
    let multisite = ctx.option_flags().multisite;
    if can_fast_verify {
        if ctx.styles_for_blocks_verified(hash) {
            return Ok(());
        }
        if !multisite
            && ctx
                .cache()
                .get_options_derived_ref::<String>("wp_styles_for_blocks_verified")
                .is_some_and(|verified| verified.as_str() == hash)
        {
            return Ok(());
        }
    }
    let cached = wprs_options::transients::get(ctx, "wp_styles_for_blocks")?;
    if let Value::Array(cached_arr) = &cached
        && matches!(cached_arr.get_bytes(b"hash"), Some(Value::String(h)) if h == hash.as_bytes())
    {
        match cached_arr.get_bytes(b"blocks") {
            Some(Value::Array(blocks)) => {
                if entries.iter().all(|(node_key, _)| {
                    blocks
                        .get_bytes(node_key.as_bytes())
                        .is_some_and(|v| !matches!(v, Value::Null))
                }) {
                    if can_fast_verify {
                        ctx.mark_styles_for_blocks_verified(hash);
                        if !multisite && ctx.cache().shared_active() {
                            ctx.cache().set_options_derived(
                                "wp_styles_for_blocks_verified",
                                std::sync::Arc::new(hash.to_owned()),
                            );
                        }
                    }
                    return Ok(());
                }
            }
            Some(_) => return unsupported("a non-array wp_styles_for_blocks blocks entry"),
            None => {}
        }
    }
    let key = |name: &str| Key::from_bytes(name.as_bytes().to_vec());
    let mut update = false;
    let mut cached = match cached {
        Value::Array(cached) if matches!(cached.get_bytes(b"hash"), Some(Value::String(h)) if h == hash.as_bytes()) => {
            cached
        }
        _ => {
            let mut fresh = PhpArray::new();
            fresh.insert(key("hash"), Value::String(hash.as_bytes().to_vec()));
            fresh.insert(key("blocks"), Value::Array(PhpArray::new()));
            update = true;
            fresh
        }
    };
    let mut blocks = match cached.get_bytes(b"blocks") {
        Some(Value::Array(blocks)) => blocks.clone(),
        Some(_) => return unsupported("a non-array wp_styles_for_blocks blocks entry"),
        None => PhpArray::new(),
    };
    for (node_key, css) in entries {
        // isset( $cached['blocks'][ $key ] ).
        if blocks
            .get_bytes(node_key.as_bytes())
            .is_some_and(|v| !matches!(v, Value::Null))
        {
            continue;
        }
        blocks.insert(key(node_key), Value::String(css.as_bytes().to_vec()));
        update = true;
    }
    if update {
        cached.insert(key("blocks"), Value::Array(blocks));
        wprs_options::transients::set(
            ctx,
            "wp_styles_for_blocks",
            Value::Array(cached),
            &Value::Int(0),
        )?;
    }
    Ok(())
}

/// get_site_icon_url( $size ) for the current site.
pub fn site_icon_url<C: ThemeContext>(ctx: &mut C, size: i64) -> Result<Vec<u8>, ThemeError> {
    site_icon_url_with(ctx, size, b"", 0)
}

/// get_site_icon_url( $size, $url, $blog_id ) for the current site.
pub fn site_icon_url_with<C: ThemeContext>(
    ctx: &mut C,
    size: i64,
    fallback_url: &[u8],
    blog_id: i64,
) -> Result<Vec<u8>, ThemeError> {
    let mut url = fallback_url.to_vec();
    let id = wprs_options::get(ctx, "site_icon", None)?.to_int();
    if id != 0 {
        let attachment_url = if size >= 512 {
            crate::attachment::wp_get_attachment_image_src(ctx, id, b"full")?
                .map(|(u, ..)| u)
                .unwrap_or_default()
        } else {
            crate::attachment::image_url_for_box(ctx, id, size, size)?.unwrap_or_default()
        };
        if !attachment_url.is_empty() {
            url = ctx.site_icon_attachment_url(attachment_url)?;
        }
    }
    let filtered = apply_filters(
        ctx,
        "get_site_icon_url",
        Value::String(url),
        &[Value::Int(size), Value::Int(blog_id)],
    );
    Ok(filtered.to_string_bytes())
}

/// wp_site_icon(): the icon link and meta tags.
pub fn site_icon_tags<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let preview = crate::customize_preview::is_active(ctx);
    site_icon_tags_with_preview(ctx, preview)
}

/// Site icon tags for a page or the Customizer controls.
pub fn site_icon_tags_with_preview<C: ThemeContext>(
    ctx: &mut C,
    preview: bool,
) -> Result<Vec<u8>, ThemeError> {
    // has_site_icon(): (bool) get_site_icon_url( 512 ).
    if site_icon_url(ctx, 512)?.is_empty() && !preview {
        return Ok(Vec::new());
    }
    let mut meta_tags = PhpArray::new();
    for (size, template) in [
        (32, "<link rel=\"icon\" href=\"{}\" sizes=\"32x32\" />"),
        (192, "<link rel=\"icon\" href=\"{}\" sizes=\"192x192\" />"),
        (180, "<link rel=\"apple-touch-icon\" href=\"{}\" />"),
        (
            270,
            "<meta name=\"msapplication-TileImage\" content=\"{}\" />",
        ),
    ] {
        let mut url = site_icon_url(ctx, size)?;
        if size == 32 && preview && url.is_empty() {
            url = b"/favicon.ico".to_vec();
        }
        if url.is_empty() {
            continue;
        }
        let url = String::from_utf8_lossy(&esc_url(ctx, &url)?).into_owned();
        let idx = meta_tags.iter().count() as i64;
        meta_tags.insert(
            Key::Int(idx),
            Value::String(template.replace("{}", &url).into_bytes()),
        );
    }
    let filtered = apply_filters(ctx, "site_icon_meta_tags", Value::Array(meta_tags), &[]);
    let Value::Array(tags) = filtered else {
        return unsupported("non-array site_icon_meta_tags result");
    };
    let mut out = Vec::new();
    for (_, tag) in tags.iter() {
        if !tag.to_bool() {
            continue;
        }
        out.extend_from_slice(&tag.to_string_bytes());
        out.push(b'\n');
    }
    Ok(out)
}

/// wp-includes/js/wp-embed-template.min.js and wp-embed.min.js, and
/// css/wp-embed-template.min.css (the pinned copies).
const EMBED_TEMPLATE_JS: &str =
    include_str!("../../../assets/wp-includes/js/wp-embed-template.min.js");
const EMBED_JS: &str = include_str!("../../../assets/wp-includes/js/wp-embed.min.js");
const EMBED_TEMPLATE_CSS: &str =
    include_str!("../../../assets/wp-includes/css/wp-embed-template.min.css");

/// wp-includes/theme-compat/embed.php for one post or page:
/// get_embed_template() finds no embed template in the bundled block
/// themes, so header-embed, embed-content and footer-embed run with the
/// default embed_head, embed_content_meta and embed_footer callbacks.
pub fn render_embed<C: ThemeContext>(ctx: &mut C, main: &WpQuery) -> Result<Vec<u8>, ThemeError> {
    for hook in [
        "embed_head",
        "embed_footer",
        "embed_content",
        "embed_content_meta",
        "enqueue_embed_scripts",
        "embed_thumbnail_id",
        "the_excerpt_embed",
        "excerpt_more",
        "embed_site_title_html",
        "post_embed_url",
        "embed_html",
        "embed_template",
        "embed_template_hierarchy",
        "the_permalink",
        "get_comments_link",
        "language_attributes",
        "wp_print_styles",
        "wp_print_footer_scripts",
        "print_footer_scripts",
        "wp_head",
        "wp_footer",
    ] {
        require_unhooked(ctx, hook)?;
    }
    if !(main.flags.is_singular && main.post_count == 1) {
        return unsupported("the embed 404 template");
    }
    let Some(post) = main.posts.first().cloned() else {
        return unsupported("the embed 404 template");
    };
    let post_type = content::field(&post, "post_type");
    if !matches!(post_type.as_slice(), b"post" | b"page") {
        return unsupported("embeds of other post types");
    }
    if !content::field(&post, "post_password").is_empty() {
        return unsupported("embeds of protected posts");
    }
    let id = post_id(&post);
    if wprs_query::cache::get_meta_single(
        ctx,
        wprs_query::cache::MetaGroup::Post,
        id,
        b"_thumbnail_id",
    )?
    .is_some()
    {
        return unsupported("embeds with a featured image");
    }
    let (queried, _) = get_queried_object(ctx, main)?;
    let site = site_url(ctx, "")?;

    // header-embed.php.
    let title = document_title(ctx, main, &queried)?;
    let mut head = Vec::new();
    // embed_head 10: wp_robots, rel_canonical.
    head.extend(robots(ctx, main)?);
    if content::field(&post, "post_status") == b"publish" {
        let cpage = main
            .vars
            .get(&Key::from_bytes(b"cpage".to_vec()))
            .is_some_and(|v| v.to_bool());
        if paged(main, "page") >= 2 || cpage {
            return unsupported("embeds of paged posts");
        }
        let canonical = content::get_permalink(ctx, &post)?;
        let canonical = esc_url(ctx, &canonical)?;
        head.extend(
            [
                b"<link rel=\"canonical\" href=\"".as_slice(),
                &canonical,
                b"\" />\n",
            ]
            .concat(),
        );
    }
    // embed_head 20: wp_print_styles (wp_enqueue_emoji_styles from
    // enqueue_embed_scripts, then wp_enqueue_embed_styles at 9).
    let mut styles = Styles::default();
    let mut emoji = Styles::inline_only("wp-emoji-styles");
    emoji.after.push("\n\timg.wp-smiley, img.emoji {\n\t\tdisplay: inline !important;\n\t\tborder: none !important;\n\t\tbox-shadow: none !important;\n\t\theight: 1em !important;\n\t\twidth: 1em !important;\n\t\tmargin: 0 0.07em !important;\n\t\tvertical-align: -0.1em !important;\n\t\tbackground: none !important;\n\t\tpadding: 0 !important;\n\t}".into());
    styles.register(emoji);
    styles.enqueue("wp-emoji-styles");
    let mut template_css = Styles::inline_only("wp-embed-template");
    template_css.after.push(EMBED_TEMPLATE_CSS.into());
    styles.register(template_css);
    styles.enqueue("wp-embed-template");
    let queue = styles.queue.clone();
    head.extend(print_styles(ctx, &mut styles, &queue)?);

    // embed-content.php.
    let body_class = body_class(ctx, main, &queried)?;
    let post_class = crate::query_loop::get_post_class(ctx, &post, main, Some(b"wp-embed"))?;
    let permalink = content::get_permalink(ctx, &post)?;
    let link = esc_url(ctx, &permalink)?;
    let post_title = content::get_the_title(ctx, &post)?;
    // the_excerpt_embed(): get_the_excerpt() with wp_embed_excerpt_more,
    // then wptexturize, convert_chars, wpautop, shortcode_unautop
    // (wp_embed_excerpt_attachment only acts on attachment pages).
    let more = [
        b" &hellip; <a href=\"".as_slice(),
        &link,
        b"\" class=\"wp-embed-more\" target=\"_top\">Continue reading <span class=\"screen-reader-text\">",
        &post_title,
        b"</span></a>",
    ]
    .concat();
    ctx.hooks().add(
        "excerpt_more",
        "wp_embed_excerpt_more",
        20,
        wprs_hooks::Callback {
            accepted_args: 1,
            function: std::sync::Arc::new(move |_: &mut C, _: &[Value]| {
                Value::String(more.clone())
            }),
        },
    );
    let excerpt = content::get_the_excerpt(ctx, &post);
    ctx.hooks()
        .remove("excerpt_more", "wp_embed_excerpt_more", 20);
    let excerpt = excerpt?;
    let pcre = |e: wprs_php::pcre::PcreError| ThemeError::Unsupported(e.to_string());
    let excerpt = wprs_formatting::texturize::wptexturize(ctx, &excerpt).map_err(pcre)?;
    let excerpt = wprs_formatting::chars::convert_chars(&excerpt).map_err(pcre)?;
    let excerpt = wprs_formatting::autop::wpautop(&excerpt, true).map_err(pcre)?;
    let excerpt = wprs_formatting::autop::shortcode_unautop(ctx, &excerpt).map_err(pcre)?;
    // the_embed_site_title().
    let fallback = [
        site.as_slice(),
        b"/wp-includes/images/w-logo-gray-white-bg.svg",
    ]
    .concat();
    let icon = site_icon_url(ctx, 32)?;
    let icon_2x = site_icon_url(ctx, 64)?;
    let (icon, icon_2x) = if icon.is_empty() {
        (
            fallback.clone(),
            if icon_2x.is_empty() {
                fallback
            } else {
                icon_2x
            },
        )
    } else {
        (
            icon,
            if icon_2x.is_empty() {
                fallback
            } else {
                icon_2x
            },
        )
    };
    let srcset = if icon != icon_2x {
        let url = esc_url(ctx, &icon_2x)?;
        [b" srcset=\"".as_slice(), &url, b" 2x\""].concat()
    } else {
        Vec::new()
    };
    let home_url = home(ctx, "")?;
    let home_link = esc_url(ctx, &home_url)?;
    let blogname = option(ctx, "blogname")?;
    let blogname = crate::comments::esc_html(ctx, &blogname)?;
    let icon_src = esc_url(ctx, &icon)?;
    let site_title = [
        b"<div class=\"wp-embed-site-title\"><a href=\"".as_slice(),
        &home_link,
        b"\" target=\"_top\"><img src=\"",
        &icon_src,
        b"\"",
        &srcset,
        b" width=\"32\" height=\"32\" alt=\"\" class=\"wp-embed-site-icon\" /><span>",
        &blogname,
        b"</span></a></div>",
    ]
    .concat();
    // embed_content_meta: print_embed_comments_button, print_embed_sharing_button.
    let number = crate::comments::get_comments_number(ctx, Some(&post))?;
    let open = crate::comments::comments_open(ctx, Some(&post))?;
    let mut meta = Vec::new();
    if number.to_bool() || open {
        let mut comments_link = permalink.clone();
        comments_link.extend(if number.to_bool() {
            b"#comments".as_slice()
        } else {
            b"#respond"
        });
        let comments_link = esc_url(ctx, &comments_link)?;
        let count = number.to_int();
        let label = if count == 1 { "Comment" } else { "Comments" };
        meta.extend(
            [
                b"\t<div class=\"wp-embed-comments\">\n\t\t<a href=\"".as_slice(),
                &comments_link,
                format!(
                    "\" target=\"_top\">\n\t\t\t<span class=\"dashicons dashicons-admin-comments\"></span>\n\t\t\t{} <span class=\"screen-reader-text\">{label}</span>\t\t</a>\n\t</div>\n\t",
                    crate::comments::number_format_i18n(count)
                )
                .as_bytes(),
            ]
            .concat(),
        );
    }
    meta.extend(b"\t<div class=\"wp-embed-share\">\n\t\t<button type=\"button\" class=\"wp-embed-share-dialog-open\" aria-label=\"Open sharing dialog\">\n\t\t\t<span class=\"dashicons dashicons-share\"></span>\n\t\t</button>\n\t</div>\n\t");

    // embed_footer: print_embed_sharing_dialog, print_embed_scripts, then
    // wp_print_footer_scripts (late styles and the emoji detection script).
    let suffix = format!("{id}-{}", random_u32());
    let embed_html = post_embed_html(ctx, &permalink, &post_title, 600, 400)?;
    let embed_html = String::from_utf8_lossy(&embed_html)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;");
    let dialog = format!(
        "\t<div class=\"wp-embed-share-dialog hidden\" role=\"dialog\" aria-label=\"Sharing options\">\n\t\t<div class=\"wp-embed-share-dialog-content\">\n\t\t\t<div class=\"wp-embed-share-dialog-text\">\n\t\t\t\t<ul class=\"wp-embed-share-tabs\" role=\"tablist\">\n\t\t\t\t\t<li class=\"wp-embed-share-tab-button wp-embed-share-tab-button-wordpress\" role=\"presentation\">\n\t\t\t\t\t\t<button type=\"button\" role=\"tab\" aria-controls=\"wp-embed-share-tab-wordpress-{suffix}\" aria-selected=\"true\" tabindex=\"0\">WPRS Embed</button>\n\t\t\t\t\t</li>\n\t\t\t\t\t<li class=\"wp-embed-share-tab-button wp-embed-share-tab-button-html\" role=\"presentation\">\n\t\t\t\t\t\t<button type=\"button\" role=\"tab\" aria-controls=\"wp-embed-share-tab-html-{suffix}\" aria-selected=\"false\" tabindex=\"-1\">HTML Embed</button>\n\t\t\t\t\t</li>\n\t\t\t\t</ul>\n\t\t\t\t<div id=\"wp-embed-share-tab-wordpress-{suffix}\" class=\"wp-embed-share-tab\" role=\"tabpanel\" aria-hidden=\"false\">\n\t\t\t\t\t<input type=\"text\" value=\"{link}\" class=\"wp-embed-share-input\" aria-label=\"URL\" aria-describedby=\"wp-embed-share-description-wordpress-{suffix}\" tabindex=\"0\" readonly/>\n\n\t\t\t\t\t<p class=\"wp-embed-share-description\" id=\"wp-embed-share-description-wordpress-{suffix}\">\n\t\t\t\t\t\tCopy and paste this URL into your WPRS site to embed\t\t\t\t\t</p>\n\t\t\t\t</div>\n\t\t\t\t<div id=\"wp-embed-share-tab-html-{suffix}\" class=\"wp-embed-share-tab\" role=\"tabpanel\" aria-hidden=\"true\">\n\t\t\t\t\t<textarea class=\"wp-embed-share-input\" aria-label=\"HTML\" aria-describedby=\"wp-embed-share-description-html-{suffix}\" tabindex=\"0\" readonly>{embed_html}</textarea>\n\n\t\t\t\t\t<p class=\"wp-embed-share-description\" id=\"wp-embed-share-description-html-{suffix}\">\n\t\t\t\t\t\tCopy and paste this code into your site to embed\t\t\t\t\t</p>\n\t\t\t\t</div>\n\t\t\t</div>\n\n\t\t\t<button type=\"button\" class=\"wp-embed-share-dialog-close\" aria-label=\"Close sharing dialog\">\n\t\t\t\t<span class=\"dashicons dashicons-no\"></span>\n\t\t\t</button>\n\t\t</div>\n\t</div>\n\t",
        link = String::from_utf8_lossy(&link),
    );
    let template_js = format!(
        "{}\n//# sourceURL={}/wp-includes/js/wp-embed-template.min.js",
        EMBED_TEMPLATE_JS.trim(),
        String::from_utf8_lossy(&site)
    );
    let embed_scripts = wprs_scripts::wp_get_inline_script_tag(ctx, &template_js, Vec::new())
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?;
    // Late styles: block styles the excerpt's rendering enqueued.
    let rtl = wprs_feeds::i18n::is_rtl(ctx)?;
    let mut late = Vec::new();
    for handle in ctx.render_state().enqueued_styles.clone() {
        let Some(style) = crate::styles::block_style_for(&handle, &site, rtl) else {
            return unsupported(&format!("late style handle {handle} in embeds"));
        };
        late.extend(crate::styles::style_tag(ctx, &style)?);
    }
    let emoji_script = emoji_detection_script(ctx)?;

    let lang_attrs = wprs_feeds::i18n::language_attributes(ctx, "html")?;
    Ok([
        b"<!DOCTYPE html>\n<html ".as_slice(),
        &lang_attrs,
        b" class=\"no-js\">\n<head>\n\t<title>",
        &title,
        b"</title>\n\t<meta http-equiv=\"X-UA-Compatible\" content=\"IE=edge\">\n\t",
        &head,
        b"</head>\n<body class=\"",
        &body_class,
        b"\">\n\t<div class=\"",
        &post_class,
        b"\">\n\t\t\n\t\t<p class=\"wp-embed-heading\">\n\t\t\t<a href=\"",
        &link,
        b"\" target=\"_top\">\n\t\t\t\t",
        &post_title,
        b"\t\t\t</a>\n\t\t</p>\n\n\t\t\n\t\t<div class=\"wp-embed-excerpt\">",
        &excerpt,
        b"</div>\n\n\t\t\n\t\t<div class=\"wp-embed-footer\">\n\t\t\t",
        &site_title,
        b"\n\t\t\t<div class=\"wp-embed-meta\">\n\t\t\t\t",
        &meta,
        b"\t\t\t</div>\n\t\t</div>\n\t</div>\n",
        dialog.as_bytes(),
        &embed_scripts,
        &late,
        &emoji_script,
        b"</body>\n</html>\n",
    ]
    .concat())
}

/// `wp-embed-template.min.css` contents for `wp_enqueue_embed_styles()`.
pub fn embed_template_css() -> &'static str {
    EMBED_TEMPLATE_CSS
}

/// `print_embed_scripts()`: returns the inline script tag for `wp-embed-template.min.js`.
pub fn print_embed_scripts<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let site = site_url(ctx, "")?;
    let template_js = format!(
        "{}\n//# sourceURL={}/wp-includes/js/wp-embed-template.min.js",
        EMBED_TEMPLATE_JS.trim(),
        String::from_utf8_lossy(&site)
    );
    wprs_scripts::wp_get_inline_script_tag(ctx, &template_js, Vec::new())
        .map_err(|e| ThemeError::Unsupported(e.to_string()))
}

/// `get_post_embed_url( $post )`.
pub fn get_post_embed_url<C: ThemeContext>(
    ctx: &mut C,
    post: &wprs_query::Row,
) -> Result<Vec<u8>, ThemeError> {
    let permalink = content::get_permalink(ctx, post)?;
    let structure = option(ctx, "permalink_structure")?;
    let mut embed_url = if structure.is_empty() {
        wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"embed".to_vec(), Value::String(b"true".to_vec()))],
            &permalink,
        )
        .map_err(|e| ThemeError::Unsupported(e.0.into()))?
    } else {
        let mut base = permalink.clone();
        while base.ends_with(b"/") {
            base.pop();
        }
        base.push(b'/');
        base.extend_from_slice(b"embed");
        if structure.ends_with(b"/") {
            base.push(b'/');
        }
        // Check path conflict: whether a public post/page exists with post_name = 'embed' at that path.
        let home = option(ctx, "home")?;
        let home_str = String::from_utf8_lossy(&home);
        let rel = String::from_utf8_lossy(&base)
            .replacen(home_str.as_ref(), "", 1)
            .trim_matches('/')
            .to_string();
        let conflict = if !rel.is_empty() {
            let parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
            if let Some(&leaf) = parts.last() {
                let prefix = ctx.table_prefix();
                let esc_leaf =
                    String::from_utf8_lossy(&wprs_db::esc_sql(leaf.as_bytes())).into_owned();
                let rows = ctx.query_rows(&format!(
                    "SELECT ID, post_name, post_parent FROM {prefix}posts WHERE post_name = '{esc_leaf}' AND post_type IN ('post','page','attachment')"
                ))?;
                // Simple match: if leaf is 'embed' and parent chain matches `parts[..len-1]`.
                let mut found = false;
                for row in &rows {
                    let mut parent = Value::String(content::field(row, "post_parent")).to_int();
                    let mut matched = true;
                    for &seg in parts[..parts.len() - 1].iter().rev() {
                        if parent == 0 {
                            matched = false;
                            break;
                        }
                        let prows = ctx.query_rows(&format!(
                            "SELECT post_name, post_parent FROM {prefix}posts WHERE ID = {parent} LIMIT 1"
                        ))?;
                        let Some(prow) = prows.first() else {
                            matched = false;
                            break;
                        };
                        if content::field(prow, "post_name") != seg.as_bytes() {
                            matched = false;
                            break;
                        }
                        parent = Value::String(content::field(prow, "post_parent")).to_int();
                    }
                    if matched && parent == 0 {
                        found = true;
                        break;
                    }
                }
                found
            } else {
                false
            }
        } else {
            false
        };
        if conflict {
            wprs_formatting::query_arg::add_query_arg(
                ctx,
                &[(b"embed".to_vec(), Value::String(b"true".to_vec()))],
                &permalink,
            )
            .map_err(|e| ThemeError::Unsupported(e.0.into()))?
        } else {
            base
        }
    };
    embed_url = wprs_hooks::apply_filters(
        ctx,
        "post_embed_url",
        Value::String(embed_url),
        &[Value::Null],
    )
    .to_string_bytes();
    let sanitized = wprs_formatting::url::sanitize_url(ctx, Value::String(embed_url), Value::Null)
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?;
    Ok(sanitized.to_string_bytes())
}

/// get_post_embed_html( $width, $height, $post ) for the oEmbed endpoint.
pub fn post_embed_html_for<C: ThemeContext>(
    ctx: &mut C,
    post: &wprs_query::Row,
    width: i64,
    height: i64,
) -> Result<Vec<u8>, ThemeError> {
    let permalink = content::get_permalink(ctx, post)?;
    let title = content::get_the_title(ctx, post)?;
    let embed_url = get_post_embed_url(ctx, post)?;
    post_embed_html_with_url(ctx, &permalink, &embed_url, &title, width, height)
}

/// get_post_embed_html( $width, $height, $post ) with plain permalinks.
fn post_embed_html<C: ThemeContext>(
    ctx: &mut C,
    permalink: &[u8],
    title: &[u8],
    width: i64,
    height: i64,
) -> Result<Vec<u8>, ThemeError> {
    if !option(ctx, "permalink_structure")?.is_empty() {
        return unsupported("embed URLs with pretty permalinks");
    }
    // get_post_embed_url(): add_query_arg( embed=true ) and sanitize_url().
    let embed_url = wprs_formatting::query_arg::add_query_arg(
        ctx,
        &[(b"embed".to_vec(), Value::String(b"true".to_vec()))],
        permalink,
    )
    .map_err(|e| ThemeError::Unsupported(e.0.into()))?;
    let embed_url = wprs_hooks::apply_filters(
        ctx,
        "post_embed_url",
        Value::String(embed_url),
        &[Value::Null],
    )
    .to_string_bytes();
    let embed_url = wprs_formatting::url::sanitize_url(ctx, Value::String(embed_url), Value::Null)
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?
        .to_string_bytes();
    post_embed_html_with_url(ctx, permalink, &embed_url, title, width, height)
}

fn post_embed_html_with_url<C: ThemeContext>(
    ctx: &mut C,
    permalink: &[u8],
    embed_url: &[u8],
    title: &[u8],
    width: i64,
    height: i64,
) -> Result<Vec<u8>, ThemeError> {
    let secret = random_password(10);
    let src = [embed_url, b"#?secret=", secret.as_bytes()].concat();
    let blogname = option(ctx, "blogname")?;
    let iframe_title = [b"&#8220;".as_slice(), title, b"&#8221; &#8212; ", &blogname].concat();
    let href = esc_url(ctx, permalink)?;
    let iframe_src = esc_url(ctx, &src)?;
    let iframe_attr = esc_attr(ctx, &iframe_title)?;
    let mut out = [
        b"<blockquote class=\"wp-embedded-content\" data-secret=\"".as_slice(),
        secret.as_bytes(),
        b"\"><a href=\"",
        &href,
        b"\">",
        title,
        b"</a></blockquote><iframe sandbox=\"allow-scripts\" security=\"restricted\" src=\"",
        &iframe_src,
        format!("\" width=\"{}\" height=\"{}\" title=\"", width.abs(), height.abs()).as_bytes(),
        &iframe_attr,
        b"\" data-secret=\"",
        secret.as_bytes(),
        b"\" frameborder=\"0\" marginwidth=\"0\" marginheight=\"0\" scrolling=\"no\" class=\"wp-embedded-content\"></iframe>",
    ]
    .concat();
    let site = site_url(ctx, "")?;
    let js = format!(
        "{}\n//# sourceURL={}/wp-includes/js/wp-embed.min.js",
        EMBED_JS.trim(),
        String::from_utf8_lossy(&site)
    );
    out.extend(
        wprs_scripts::wp_get_inline_script_tag(ctx, &js, Vec::new())
            .map_err(|e| ThemeError::Unsupported(e.to_string()))?,
    );
    Ok(wprs_hooks::apply_filters(
        ctx,
        "embed_html",
        Value::String(out),
        &[Value::Null, Value::Int(width), Value::Int(height)],
    )
    .to_string_bytes())
}

/// wp_rand(): a per-request random number (masked in parity runs).
fn random_u32() -> u32 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    nanos ^ std::process::id().rotate_left(16)
}

/// wp_generate_password( $length, false ): letters and digits.
fn random_password(length: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut seed = u64::from(random_u32()) | 1;
    (0..length)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            CHARS[(seed % CHARS.len() as u64) as usize] as char
        })
        .collect()
}

/// The legacy widget preview page of WP_REST_Widget_Types_Controller::render()
/// (render_legacy_widget_preview_iframe): wp_head() and wp_footer() of a REST
/// request, where no template is loaded and wp_should_load_block_assets_on_demand()
/// is false, so wp_enqueue_registered_block_scripts_and_styles() queues every
/// registered block's style handles. `content` is the already rendered
/// core/legacy-widget block.
pub fn rest_legacy_widget_preview<C: ThemeContext>(
    ctx: &mut C,
    content: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    for hook in [
        "wp_head",
        "wp_footer",
        "wp_body_open",
        "wp_enqueue_scripts",
        "wp_print_styles",
        "wp_print_footer_scripts",
        "styles_inline_size_limit",
        "wp_img_tag_add_auto_sizes",
        "should_load_separate_core_block_assets",
        "should_load_block_assets_on_demand",
        "language_attributes",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let main = WpQuery::default();
    let (queried, _) = get_queried_object(ctx, &main)?;
    let site = site_url(ctx, "")?;
    let resolved = crate::global_styles::merged_resolved(ctx)?;
    let theme = crate::bundled::active(ctx)?;

    let mut styles = Styles::default();
    // wp_head priority 1: wp_enqueue_scripts. Registered by the default
    // filters: the auto-sizes fix first, then the emoji styles.
    let mut auto_sizes = Styles::inline_only("wp-img-auto-sizes-contain");
    auto_sizes.after.push(
        "img:is([sizes=auto i],[sizes^=\"auto,\" i]){contain-intrinsic-size:3000px 1500px}".into(),
    );
    styles.register(auto_sizes);
    styles.enqueue("wp-img-auto-sizes-contain");
    let mut emoji = Styles::inline_only("wp-emoji-styles");
    emoji.after.push("\n\timg.wp-smiley, img.emoji {\n\t\tdisplay: inline !important;\n\t\tborder: none !important;\n\t\tbox-shadow: none !important;\n\t\theight: 1em !important;\n\t\twidth: 1em !important;\n\t\tmargin: 0 0.07em !important;\n\t\tvertical-align: -0.1em !important;\n\t\tbackground: none !important;\n\t\tpadding: 0 !important;\n\t}".into());
    styles.register(emoji);
    styles.enqueue("wp-emoji-styles");
    // wp_common_block_scripts_and_styles(): wp-block-library, with the
    // theme's register_block_style() inline CSS.
    let mut library = Style {
        handle: "wp-block-library".into(),
        src: Some(b"/wp-includes/css/dist/block-library/common.min.css".to_vec()),
        file: Some(crate::assets::BLOCK_LIBRARY_COMMON),
        ver: "7.1.4".into(),
        deps: Vec::new(),
        after: Vec::new(),
        inlined_src: None,
        media: None,
    };
    for (_, css) in theme.block_styles {
        library.after.push((*css).into());
    }
    styles.register(library);
    styles.enqueue("wp-block-library");
    // wp_enqueue_registered_block_scripts_and_styles().
    let rtl = wprs_feeds::i18n::is_rtl(ctx)?;
    for block in wprs_blocks::registry::registration_order() {
        for handle in &block.style_handles {
            if let Some(style) = crate::styles::block_style_for(handle, &site, rtl) {
                styles.register(style);
                styles.enqueue(handle);
            }
        }
    }
    // wp_enqueue_global_styles.
    require_unhooked(ctx, "wp_get_custom_css")?;
    styles_for_blocks_cache(ctx, &resolved)?;
    let mut global = Styles::inline_only("global-styles");
    let base = resolved.global_base()?;
    if !base.is_empty() {
        global.after.push(base.to_owned());
    }
    for entry in resolved.block_node_styles()? {
        if !entry.css.is_empty() {
            global.after.push(entry.css.clone());
        }
    }
    if !global.after.is_empty() {
        styles.register(global);
        styles.enqueue("global-styles");
    }
    // The theme's own stylesheet (twentytwentyfive_enqueue_styles).
    if let Some(style) = &theme.style {
        let theme_uri = crate::patterns::template_directory_uri(ctx)?;
        styles.register(Style {
            handle: style.handle.into(),
            src: Some(format!("{theme_uri}/{}", style.path).into_bytes()),
            file: Some(style.css),
            ver: style.ver.into(),
            deps: Vec::new(),
            after: Vec::new(),
            inlined_src: None,
            media: None,
        });
        styles.enqueue(style.handle);
    }
    styles.maybe_inline(40000);

    let mut head = Vec::new();
    head.extend(robots(ctx, &main)?);
    head.extend(feeds(ctx, &main, &queried)?);
    let queue = styles.queue.clone();
    head.extend(print_styles(ctx, &mut styles, &queue)?);
    head.extend(crate::comments::head_scripts(ctx)?);
    head.extend(rest_output_link(ctx, &main, &queried)?);
    head.extend(rsd_link(ctx)?);
    head.extend(generator(ctx)?);
    head.extend(canonical_and_shortlink(ctx, &main, &queried)?);
    let (module_head, module_foot) = modules(ctx)?;
    head.extend(module_head);
    head.extend(font_faces_cached(ctx, &resolved)?);
    head.extend(site_icon_tags(ctx)?);
    head.extend(crate::customize_preview::custom_css_tag(ctx)?);

    let mut foot = Vec::new();
    if styles.queue.iter().any(|h| !styles.done.contains(h)) {
        return unsupported("styles enqueued after wp_head");
    }
    foot.extend(speculation_rules(ctx)?);
    foot.extend(crate::duotone::output_footer_assets(ctx)?);
    foot.extend(module_foot);
    foot.extend(crate::comments::footer_scripts(ctx)?);
    foot.extend(emoji_detection_script(ctx)?);

    let charset = option(ctx, "blog_charset")?;
    let charset = esc_attr(ctx, &charset)?;
    let lang_attrs = wprs_feeds::i18n::language_attributes(ctx, "html")?;
    let body_class = body_class(ctx, &main, &queried)?;
    Ok([
        b"\t\t<!doctype html>\n\t\t<html ".as_slice(),
        &lang_attrs,
        b">\n\t\t<head>\n\t\t\t<meta charset=\"",
        &charset,
        b"\" />\n\t\t\t<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" />\n\t\t\t<link rel=\"profile\" href=\"https://gmpg.org/xfn/11\" />\n\t\t\t",
        &head,
        b"\t\t\t<style>\n\t\t\t\t/* Reset theme styles */\n\t\t\t\thtml, body, #page, #content {\n\t\t\t\t\tpadding: 0 !important;\n\t\t\t\t\tmargin: 0 !important;\n\t\t\t\t}\n\t\t\t</style>\n\t\t</head>\n\t\t<body class=\"",
        &body_class,
        b"\">\n\t\t<div id=\"page\" class=\"site\">\n\t\t\t<div id=\"content\" class=\"site-content\">\n\t\t\t\t",
        content,
        b"\t\t\t</div><!-- #content -->\n\t\t</div><!-- #page -->\n\t\t",
        &foot,
        b"\t\t</body>\n\t\t</html>\n\t\t",
    ]
    .concat())
}
