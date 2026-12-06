//! blocks/query.php, post-template.php, query-no-results.php and the
//! query-pagination blocks, for the main query and for custom (non-inherited)
//! queries built by blocks.php::build_query_vars_from_query_block.
use crate::blocks::{attribute, wrap, wrapper};
use crate::{ThemeContext, ThemeError};
use wprs_blocks::Block;
use wprs_feeds::content;
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{Row, wp_query::post_id};

fn unsupported<T>(part: &str) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

/// `$block->context[$name]`.
fn context<C: ThemeContext>(ctx: &mut C, name: &str) -> Option<Value> {
    ctx.render_state().context.get(&key(name)).cloned()
}

/// `$block->context['query']['inherit']` as PHP truthiness.
fn inherits<C: ThemeContext>(ctx: &mut C) -> bool {
    match context(ctx, "query") {
        Some(Value::Array(query)) => query.get(&key("inherit")).is_some_and(Value::to_bool),
        _ => false,
    }
}

#[allow(dead_code)]
fn require_unhooked<C: ThemeContext>(ctx: &mut C, hook: &str) -> Result<(), ThemeError> {
    if ctx.hooks().has(hook, None, None).to_bool() {
        return unsupported(&format!("{hook} callbacks"));
    }
    Ok(())
}

fn main_query<C: ThemeContext>(ctx: &mut C) -> Result<wprs_query::wp_query::WpQuery, ThemeError> {
    // REST requests end in parse_request, before WP::query_posts, so the
    // global $wp_query stays the fresh WP_Query from wp-settings.php.
    match ctx.theme_state().main.clone() {
        Some(main) => Ok(main),
        None => Ok(wprs_query::wp_query::WpQuery::default()),
    }
}

/// `$_GET[$name]`, parsed from the request's query string.
fn get_param<C: ThemeContext>(ctx: &mut C, name: &[u8]) -> Result<Option<Value>, ThemeError> {
    let uri = ctx.request_uri();
    let query = match uri.iter().position(|c| *c == b'?') {
        Some(at) => &uri[at + 1..],
        None => return Ok(None),
    };
    let query = match query.iter().position(|c| *c == b'#') {
        Some(at) => &query[..at],
        None => query,
    };
    let Some(parsed) = wprs_php::functions::parse_str(query) else {
        return unsupported("bracketed query-string keys");
    };
    Ok(parsed.get(&Key::from_bytes(name.to_vec())).cloned())
}

/// The `$page_key` and `$page` every query block derives from its context.
fn query_page<C: ThemeContext>(ctx: &mut C) -> Result<(Vec<u8>, i64), ThemeError> {
    let page_key = match context(ctx, "queryId") {
        Some(Value::Null) | None => b"query-page".to_vec(),
        Some(Value::Array(_) | Value::Object { .. }) => {
            return unsupported("non-scalar queryId context");
        }
        Some(id) => [b"query-".as_slice(), &strval(&id), b"-page"].concat(),
    };
    let page = match get_param(ctx, &page_key)? {
        Some(v) if v.to_bool() => v.to_int(),
        _ => 1,
    };
    Ok((page_key, page))
}

fn int_list(value: &Value, what: &str) -> Result<Vec<i64>, ThemeError> {
    match value {
        Value::Array(list) => Ok(list.iter().map(|(_, v)| v.to_int()).collect()),
        _ => unsupported(&format!("non-array {what}")),
    }
}

/// blocks.php::build_query_vars_from_query_block.
fn build_query_vars<C: ThemeContext>(ctx: &mut C, page: i64) -> Result<PhpArray, ThemeError> {
    let mut query = PhpArray::new();
    query.insert(key("post_type"), Value::String(b"post".to_vec()));
    query.insert(key("order"), Value::String(b"DESC".to_vec()));
    query.insert(key("orderby"), Value::String(b"date".to_vec()));
    let mut not_in: Vec<i64> = Vec::new();
    let mut post_in: Option<Vec<i64>> = None;
    if let Some(context_query) = context(ctx, "query").filter(|v| !matches!(v, Value::Null)) {
        let Value::Array(q) = context_query else {
            return unsupported("non-array query context");
        };
        let field = |name: &str| q.get(&key(name)).filter(|v| !matches!(v, Value::Null));
        if let Some(post_type) = field("postType").filter(|v| v.to_bool()) {
            let viewable = match post_type {
                Value::String(name) => wprs_model::registry::post_type(name)
                    .is_some_and(wprs_model::registry::is_post_type_viewable),
                _ => false,
            };
            if viewable {
                query.insert(key("post_type"), post_type.clone());
            }
        }
        if let Some(sticky) = field("sticky").filter(|v| v.to_bool()) {
            let sticky_posts = wprs_options::get(ctx, "sticky_posts", None)?;
            match sticky {
                Value::String(mode) if mode == b"only" => {
                    let ids = if sticky_posts.to_bool() {
                        int_list(&sticky_posts, "sticky_posts option")?
                    } else {
                        vec![0]
                    };
                    post_in = Some(ids);
                    query.insert(key("ignore_sticky_posts"), Value::Int(1));
                }
                Value::String(mode) if mode == b"exclude" => {
                    not_in.extend(int_list(&sticky_posts, "sticky_posts option")?);
                }
                Value::String(mode) if mode == b"ignore" => {
                    query.insert(key("ignore_sticky_posts"), Value::Int(1));
                }
                _ => {}
            }
        }
        if let Some(exclude) = field("exclude").filter(|v| v.to_bool()) {
            not_in.extend(
                int_list(exclude, "exclude query")?
                    .into_iter()
                    .filter(|id| *id != 0),
            );
        }
        if field("excludeCurrent").is_some_and(Value::to_bool) {
            let current = ctx.feed_state().post.as_ref().map_or(0, post_id);
            if current != 0 {
                not_in.push(current);
            }
        }
        if let Some(per_page) = field("perPage").filter(|v| v.numeric_value().is_some()) {
            let per_page = per_page.to_int().abs();
            let offset = field("offset")
                .filter(|v| v.numeric_value().is_some())
                .map_or(0, |v| v.to_int().abs());
            query.insert(key("offset"), Value::Int(per_page * (page - 1) + offset));
            query.insert(key("posts_per_page"), Value::Int(per_page));
        }
        for name in ["categoryIds", "tagIds", "taxQuery", "format"] {
            if field(name).is_some_and(Value::to_bool) {
                return unsupported(&format!("query loop {name} filters"));
            }
        }
        if let Some(order) = field("order") {
            let upper = match order {
                Value::String(s) => s.to_ascii_uppercase(),
                Value::Array(_) | Value::Object { .. } => {
                    return unsupported("non-scalar query order");
                }
                other => strval(other),
            };
            if upper == b"ASC" || upper == b"DESC" {
                query.insert(key("order"), Value::String(upper));
            }
        }
        if let Some(orderby) = field("orderBy") {
            query.insert(key("orderby"), orderby.clone());
        }
        if let Some(author) = field("author") {
            match author {
                Value::Array(_) => {
                    let ids: Vec<Value> = int_list(author, "author")?
                        .into_iter()
                        .filter(|id| *id != 0)
                        .map(Value::Int)
                        .collect();
                    query.insert(key("author__in"), Value::Array(list(ids)));
                }
                Value::String(s) => {
                    let ids: Vec<Value> = s
                        .split(|c| *c == b',')
                        .map(|part| Value::String(part.to_vec()).to_int())
                        .filter(|id| *id != 0)
                        .map(Value::Int)
                        .collect();
                    query.insert(key("author__in"), Value::Array(list(ids)));
                }
                Value::Int(id) if *id > 0 => {
                    query.insert(key("author"), Value::Int(*id));
                }
                _ => {}
            }
        }
        if let Some(search) = field("search").filter(|v| v.to_bool()) {
            query.insert(key("s"), search.clone());
        }
        if field("parents").is_some_and(Value::to_bool) {
            let hierarchical = match query.get(&key("post_type")) {
                Some(Value::String(name)) => {
                    wprs_model::registry::post_type(name).is_some_and(|t| t.hierarchical)
                }
                _ => false,
            };
            if hierarchical {
                return unsupported("query loop parents filters");
            }
        }
    }
    if let Some(ids) = post_in {
        query.insert(
            key("post__in"),
            Value::Array(list(ids.into_iter().map(Value::Int).collect())),
        );
    }
    let not_in = list(not_in.into_iter().map(Value::Int).collect());
    // Keep the source's key order: post__not_in and tax_query follow orderby.
    let mut ordered = PhpArray::new();
    for (k, v) in query.iter() {
        ordered.insert(k.clone(), v.clone());
        if *k == key("orderby") {
            ordered.insert(key("post__not_in"), Value::Array(not_in.clone()));
            ordered.insert(key("tax_query"), Value::Array(PhpArray::new()));
        }
    }
    let filtered = apply_filters(
        ctx,
        "query_loop_block_query_vars",
        Value::Array(ordered.clone()),
        &[Value::Null, Value::Int(page)],
    );
    match filtered {
        Value::Array(a) => Ok(a),
        _ => Ok(ordered),
    }
}

/// Public entry point for `blocks.php::build_query_vars_from_query_block( $block, $page )`.
pub fn build_query_vars_from_query_block<C: ThemeContext>(
    ctx: &mut C,
    page: i64,
) -> Result<PhpArray, ThemeError> {
    build_query_vars(ctx, page)
}

/// `new WP_Query( build_query_vars_from_query_block( $block, $page ) )`.
fn custom_query<C: ThemeContext>(
    ctx: &mut C,
    page: i64,
) -> Result<wprs_query::wp_query::WpQuery, ThemeError> {
    let vars = build_query_vars(ctx, page)?;
    let mut query = wprs_query::wp_query::WpQuery::default();
    query.query(ctx, vars)?;
    // update_post_caches() for the block query's posts.
    wprs_feeds::terms::prime_post_terms(ctx, &query.posts)?;
    Ok(query)
}

/// render_block_core_query.
pub fn query<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    inner: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let interactive = matches!(
        attribute(block, &["enhancedPagination"]),
        Some(Value::Bool(true))
    ) && attribute(block, &["queryId"])
        .is_some_and(|v| !matches!(v, Value::Null));
    if interactive {
        return unsupported("enhanced query pagination");
    }
    // A non-interactive query drops wp-block-query from the block type's
    // style handles unless the style is already enqueued.
    let handle = "wp-block-query".to_string();
    let state = ctx.render_state();
    if !state.enqueued_styles.contains(&handle)
        && !state
            .removed_styles
            .iter()
            .any(|(n, h)| *n == "core/query" && *h == handle)
    {
        state.removed_styles.push(("core/query", handle));
    }
    Ok(inner.to_vec())
}

fn list(values: Vec<Value>) -> PhpArray {
    let mut out = PhpArray::new();
    for (i, v) in values.into_iter().enumerate() {
        out.insert(Key::Int(i as i64), v);
    }
    out
}

/// PHP string conversion for the scalar attribute values used here.
fn strval(value: &Value) -> Vec<u8> {
    match value {
        Value::String(s) => s.clone(),
        Value::Int(i) => i.to_string().into_bytes(),
        Value::Bool(true) => b"1".to_vec(),
        Value::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => {
            (*f as i64).to_string().into_bytes()
        }
        _ => Vec::new(),
    }
}

fn has_link_color(block: &Block) -> bool {
    attribute(block, &["style", "elements", "link", "color", "text"]).is_some()
}

/// get_the_terms rows (name ASC) for a post and taxonomy.
fn terms<C: ThemeContext>(ctx: &mut C, id: i64, taxonomy: &str) -> Result<Vec<Row>, ThemeError> {
    Ok(wprs_feeds::terms::get_the_terms(ctx, id, taxonomy)?)
}

fn field(row: &Row, name: &str) -> Vec<u8> {
    content::field(row, name)
}

/// formatting.php::sanitize_html_class.
pub(crate) fn sanitize_html_class<C: ThemeContext>(
    ctx: &mut C,
    class: &[u8],
    fallback: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let stripped = wprs_php::pcre::preg_replace(b"|%[a-fA-F0-9][a-fA-F0-9]|", b"", class, None)
        .map_err(|e| ThemeError::Unsupported(format!("{e:?}")))?
        .0;
    let sanitized: Vec<u8> = stripped
        .into_iter()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        .collect();
    if sanitized.is_empty() && !fallback.is_empty() && fallback != b"0" {
        return sanitize_html_class(ctx, fallback, b"");
    }
    match apply_filters(
        ctx,
        "sanitize_html_class",
        Value::String(sanitized),
        &[
            Value::String(class.to_vec()),
            Value::String(fallback.to_vec()),
        ],
    ) {
        Value::String(s) => Ok(s),
        _ => unsupported("non-string sanitize_html_class result"),
    }
}

/// post-template.php::get_post_class('wp-block-post', $post) on the front end.
fn post_class<C: ThemeContext>(
    ctx: &mut C,
    post: &Row,
    main: &wprs_query::wp_query::WpQuery,
) -> Result<Vec<u8>, ThemeError> {
    get_post_class(ctx, post, main, Some(b"wp-block-post"))
}

/// post-template.php::get_post_class( $css_class, $post ) on the front end,
/// joined and escaped as post_class() prints it.
pub(crate) fn get_post_class<C: ThemeContext>(
    ctx: &mut C,
    post: &Row,
    main: &wprs_query::wp_query::WpQuery,
    css_class: Option<&[u8]>,
) -> Result<Vec<u8>, ThemeError> {
    let id = post_id(post);
    let post_type = field(post, "post_type");
    if !matches!(post_type.as_slice(), b"post" | b"page") {
        return unsupported("post classes for other post types");
    }
    let mut classes: Vec<Vec<u8>> = css_class.map(<[u8]>::to_vec).into_iter().collect();
    classes.extend([
        format!("post-{id}").into_bytes(),
        post_type.clone(),
        [b"type-".as_slice(), &post_type].concat(),
        [b"status-".as_slice(), &field(post, "post_status")].concat(),
    ]);
    let formats = if post_type == b"post" {
        terms(ctx, id, "post_format")?
    } else {
        Vec::new()
    };
    if post_type == b"post" {
        match formats.first().map(|t| field(t, "slug")) {
            Some(slug) => {
                let format = content::replace(&slug, b"post-format-", b"");
                let class = sanitize_html_class(ctx, &format, b"")?;
                classes.push([b"format-".as_slice(), &class].concat());
            }
            None => classes.push(b"format-standard".to_vec()),
        }
    }
    let password_required = content::post_password_required(ctx, post);
    if password_required {
        classes.push(b"post-password-required".to_vec());
    } else if !field(post, "post_password").is_empty() {
        classes.push(b"post-password-protected".to_vec());
    }
    let thumbnail = wprs_query::cache::get_meta_single(
        ctx,
        wprs_query::cache::MetaGroup::Post,
        id,
        b"_thumbnail_id",
    )?
    .map_or(0, |v| Value::String(v).to_int());
    let thumbnail = apply_filters(
        ctx,
        "post_thumbnail_id",
        Value::Int(thumbnail),
        &[content::post_value(post)],
    )
    .to_int();
    // current_theme_supports('post-thumbnails'): block themes add it in
    // _add_default_theme_supports(); post and page are never attachments.
    let supports_thumbnails = if crate::classic::loaded(ctx).is_some() {
        crate::classic::supports::current_theme_supports(ctx, "post-thumbnails", &[])?
    } else {
        require_unhooked(ctx, "current_theme_supports-post-thumbnails")?;
        true
    };
    let has_thumbnail = apply_filters(
        ctx,
        "has_post_thumbnail",
        Value::Bool(thumbnail != 0),
        &[Value::Int(id), Value::Int(thumbnail)],
    )
    .to_bool();
    if supports_thumbnails && has_thumbnail && !password_required {
        classes.push(b"has-post-thumbnail".to_vec());
    }
    let sticky = match wprs_options::get(ctx, "sticky_posts", None)? {
        Value::Array(ids) => ids.iter().any(|(_, v)| v.to_int() == id),
        _ => false,
    };
    let sticky = apply_filters(ctx, "is_sticky", Value::Bool(sticky), &[Value::Int(id)]).to_bool();
    if sticky && main.flags.is_home && !main.flags.is_paged {
        classes.push(b"sticky".to_vec());
    }
    classes.push(b"hentry".to_vec());
    // get_taxonomies( array( 'public' => true ) ), then post_class_taxonomies.
    let mut public = PhpArray::new();
    for name in ["category", "post_tag", "post_format"] {
        public.insert(
            Key::String(name.as_bytes().to_vec()),
            Value::String(name.as_bytes().to_vec()),
        );
    }
    let extra = Value::Array(list(
        css_class
            .map(|c| Value::String(c.to_vec()))
            .into_iter()
            .collect(),
    ));
    let current = Value::Array(list(classes.iter().cloned().map(Value::String).collect()));
    let filtered = apply_filters(
        ctx,
        "post_class_taxonomies",
        Value::Array(public),
        &[Value::Int(id), current, extra],
    );
    let mut taxonomies: Vec<&str> = Vec::new();
    let names: Vec<Value> = match filtered {
        Value::Array(names) => names.iter().map(|(_, v)| v.clone()).collect(),
        Value::Null => Vec::new(),
        other => vec![other],
    };
    for name in names {
        let Value::String(name) = name else {
            return unsupported("non-string post_class_taxonomies entries");
        };
        // is_object_in_taxonomy( $post->post_type, $taxonomy ) over the
        // core registrations; other names would need the taxonomy registry.
        match name.as_slice() {
            b"category" => taxonomies.push("category"),
            b"post_tag" => taxonomies.push("post_tag"),
            b"post_format" => taxonomies.push("post_format"),
            b"nav_menu"
            | b"link_category"
            | b"wp_theme"
            | b"wp_template_part_area"
            | b"wp_pattern_category" => {}
            _ => return unsupported("post_class_taxonomies with a custom taxonomy"),
        }
    }
    if post_type != b"post" {
        taxonomies.clear();
    }
    for taxonomy in &taxonomies {
        let rows = if *taxonomy == "post_format" {
            formats.clone()
        } else {
            terms(ctx, id, taxonomy)?
        };
        for row in rows {
            let slug = field(&row, "slug");
            if slug.is_empty() || slug == b"0" {
                continue;
            }
            let term_id = field(&row, "term_id");
            let mut term_class = sanitize_html_class(ctx, &slug, &term_id)?;
            if Value::String(term_class.clone()).numeric_value().is_some()
                || term_class.iter().all(|c| *c == b'-')
            {
                term_class = term_id.clone();
            }
            if *taxonomy == "post_tag" {
                classes.push([b"tag-".as_slice(), &term_class].concat());
            } else {
                let class = [taxonomy.as_bytes(), b"-", &term_class].concat();
                let fallback = [taxonomy.as_bytes(), b"-", &term_id].concat();
                classes.push(sanitize_html_class(ctx, &class, &fallback)?);
            }
        }
    }
    let mut escaped = Vec::new();
    for class in classes {
        escaped.push(Value::String(content::esc_attr(ctx, &class)?));
    }
    let css_class = Value::Array(list(
        css_class
            .map(|c| Value::String(c.to_vec()))
            .into_iter()
            .collect(),
    ));
    let filtered = apply_filters(
        ctx,
        "post_class",
        Value::Array(list(escaped)),
        &[css_class, Value::Int(id)],
    );
    let Value::Array(filtered) = filtered else {
        return unsupported("non-array post_class filter result");
    };
    let mut seen: Vec<Vec<u8>> = Vec::new();
    for (_, value) in filtered.iter() {
        let Value::String(s) = value else {
            return unsupported("non-string post classes");
        };
        if !seen.contains(s) {
            seen.push(s.clone());
        }
    }
    Ok(content::esc_attr(ctx, &seen.join(&b' '))?)
}

/// render_block_core_post_template.
pub fn post_template<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    if context(ctx, "enhancedPagination").is_some_and(|v| v.to_bool()) {
        return unsupported("post-template with enhanced pagination");
    }
    let (_, page) = query_page(ctx)?;
    let main = main_query(ctx)?;
    let custom = if inherits(ctx) {
        None
    } else {
        Some(custom_query(ctx, page)?)
    };
    let query = custom.as_ref().unwrap_or(&main);
    if query.posts.is_empty() {
        return Ok(Vec::new());
    }
    for hook in ["loop_start", "the_post", "loop_end"] {
        require_unhooked(ctx, hook)?;
    }
    let mut classnames = Vec::<u8>::new();
    if let (Some(Value::Array(layout)), Some(_)) =
        (context(ctx, "displayLayout"), context(ctx, "query"))
        && let Some(Value::String(t)) = layout.get(&key("type"))
        && t == b"flex"
    {
        let columns = layout.get(&key("columns")).map(strval).unwrap_or_default();
        classnames.extend(b"is-flex-container columns-");
        classnames.extend(columns);
    }
    if has_link_color(block) {
        classnames.extend(b" has-link-color");
    }
    let grid =
        matches!(attribute(block, &["layout", "type"]), Some(Value::String(t)) if t == b"grid");
    let columns = attribute(block, &["layout", "columnCount"])
        .filter(|v| v.to_bool())
        .cloned();
    if grid && let Some(columns) = &columns {
        let title = [b"columns-".as_slice(), &strval(columns)].concat();
        let class =
            wprs_formatting::slug::sanitize_title::<C, std::convert::Infallible>(ctx, &title, b"")
                .map_err(|e| ThemeError::Unsupported(format!("{e:?}")))?;
        classnames.push(b' ');
        classnames.extend(class);
        if attribute(block, &["layout", "minimumColumnWidth"]).is_some_and(Value::to_bool) {
            classnames.extend(b" has-native-responsive-grid");
        }
    }
    let trimmed = String::from_utf8_lossy(&classnames)
        .trim()
        .as_bytes()
        .to_vec();
    let attributes = wrapper(ctx, block, &trimmed)?;
    let saved_post = ctx.feed_state().post.clone();
    let saved_context = std::mem::take(&mut ctx.render_state().context);
    // the_post() on the main query enters its loop; a loop that was already
    // running iterates a clone and leaves the flag set.
    let saved_in_loop = ctx.feed_state().media.in_the_loop;
    let result = (|| -> Result<Vec<u8>, ThemeError> {
        let mut out = Vec::new();
        for post in &query.posts {
            if custom.is_none() {
                ctx.feed_state().media.in_the_loop = true;
            }
            ctx.feed_state().post = Some(post.clone());
            content::setup_postdata(ctx, query, post);
            let mut instance = block.clone();
            instance.name = Some(b"core/null".to_vec());
            let html = wprs_blocks::render::render(ctx, &instance)
                .map_err(|e| ThemeError::Unsupported(e.to_string()))?;
            let classes = post_class(ctx, post, &main)?;
            out.extend(b"<li class=\"");
            out.extend(classes);
            out.extend(b"\">");
            out.extend(html);
            out.extend(b"</li>");
        }
        Ok(out)
    })();
    ctx.render_state().context = saved_context;
    ctx.feed_state().media.in_the_loop = saved_in_loop;
    // wp_reset_postdata restores the main query's current post; without one,
    // the loop's last post stays global.
    ctx.feed_state().post = if main.posts.is_empty() {
        query.posts.last().cloned()
    } else {
        saved_post.or_else(|| main.posts.first().cloned())
    };
    if !main.posts.is_empty()
        && let Some(post) = ctx.feed_state().post.clone()
    {
        content::setup_postdata(ctx, &main, &post);
    }
    let content = result?;
    Ok([b"<ul ".as_slice(), &attributes, b">", &content, b"</ul>"].concat())
}

/// render_block_core_query_no_results.
pub fn no_results<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    inner: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    if String::from_utf8_lossy(inner).trim().is_empty() {
        return Ok(Vec::new());
    }
    let (_, page) = query_page(ctx)?;
    let post_count = if inherits(ctx) {
        main_query(ctx)?.post_count
    } else {
        custom_query(ctx, page)?.post_count
    };
    if post_count > 0 {
        return Ok(Vec::new());
    }
    let class: &[u8] = if has_link_color(block) {
        b"has-link-color"
    } else {
        b""
    };
    Ok(wrap("div", &wrapper(ctx, block, class)?, inner))
}

/// render_block_core_query_pagination.
pub fn pagination<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    inner: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    if String::from_utf8_lossy(inner).trim().is_empty() {
        return Ok(Vec::new());
    }
    let class: &[u8] = if has_link_color(block) {
        b"has-link-color"
    } else {
        b""
    };
    let aria_label = wprs_feeds::i18n::translate(ctx, "Pagination")?;
    let attributes =
        crate::blocks::wrapper_with_aria(ctx, block, class, Some(aria_label.as_bytes()))?;
    Ok(wrap("nav", &attributes, inner))
}

fn query_arg_error(e: wprs_formatting::query_arg::QueryArgError) -> ThemeError {
    ThemeError::Unsupported(e.0.into())
}

fn add_query_arg<C: ThemeContext>(
    ctx: &mut C,
    args: &[(Vec<u8>, Value)],
    uri: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    wprs_formatting::query_arg::add_query_arg(ctx, args, uri).map_err(query_arg_error)
}

fn trailingslashit(url: &[u8]) -> Vec<u8> {
    let mut url = url.to_vec();
    while matches!(url.last(), Some(b'/' | b'\\')) {
        url.pop();
    }
    url.push(b'/');
    url
}

/// get_pagenum_link($pagenum, false) on plain permalinks, before escaping.
pub(crate) fn pagenum_url<C: ThemeContext>(
    ctx: &mut C,
    pagenum: i64,
) -> Result<Vec<u8>, ThemeError> {
    let pretty = !matches!(wprs_options::get(ctx, "permalink_structure", None)?, Value::String(s) if s.is_empty());
    let uri = ctx.request_uri();
    // remove_query_arg('paged') on REQUEST_URI.
    let request = add_query_arg(ctx, &[(b"paged".to_vec(), Value::Bool(false))], &uri)?;
    let home = content::home_url(ctx, b"")?;
    let without_scheme = home
        .strip_prefix(b"https://")
        .or_else(|| home.strip_prefix(b"http://"))
        .unwrap_or(&home);
    let home_root = without_scheme
        .iter()
        .position(|c| *c == b'/')
        .map_or(Vec::new(), |at| without_scheme[at..].to_vec());
    let request = if !home_root.is_empty()
        && request.len() >= home_root.len()
        && request[..home_root.len()].eq_ignore_ascii_case(&home_root)
    {
        request[home_root.len()..].to_vec()
    } else {
        request
    };
    let start = request
        .iter()
        .position(|c| *c != b'/')
        .unwrap_or(request.len());
    if pretty {
        let rw = wprs_feeds::permalinks::rewrite(ctx)?;
        let request = request[start..].to_vec();
        let (mut request, query_string) = match request.iter().position(|c| *c == b'?') {
            Some(at) => (request[..at].to_vec(), request[at..].to_vec()),
            None => (request, Vec::new()),
        };
        // preg_replace("|page/\d+/?$|", '').
        let mut end = request.len();
        if request.last() == Some(&b'/') {
            end -= 1;
        }
        let digits_start = request[..end]
            .iter()
            .rposition(|c| !c.is_ascii_digit())
            .map_or(0, |i| i + 1);
        let base = rw.pagination_base.as_bytes();
        if digits_start < end
            && digits_start > base.len()
            && &request[digits_start - base.len() - 1..digits_start - 1] == base
            && request[digits_start - 1] == b'/'
        {
            request.truncate(digits_start - 1 - base.len());
        }
        // preg_replace('|^index.php|i', '').
        if request.len() >= 9 && request[..9].eq_ignore_ascii_case(rw.index.as_bytes()) {
            request.drain(..9);
        }
        let skip = request
            .iter()
            .position(|c| *c != b'/')
            .unwrap_or(request.len());
        let request = request[skip..].to_vec();
        let mut parts: Vec<Vec<u8>> = vec![wprs_feeds::permalinks::untrailingslashit(home.clone())];
        if rw.using_index_permalinks() && (pagenum > 1 || !request.is_empty()) {
            parts.push(rw.index.as_bytes().to_vec());
        }
        parts.push(wprs_feeds::permalinks::untrailingslashit(request));
        if pagenum > 1 {
            parts.push(rw.pagination_base.as_bytes().to_vec());
            parts.push(pagenum.to_string().into_bytes());
        }
        let parts: Vec<Vec<u8>> = parts
            .into_iter()
            .filter(|p| !p.is_empty() && p != b"0")
            .collect();
        let mut url =
            wprs_feeds::permalinks::user_trailingslashit(ctx, parts.join(&b'/'), "paged")?;
        url.extend(query_string);
        return match apply_filters(
            ctx,
            "get_pagenum_link",
            Value::String(url),
            &[Value::Int(pagenum)],
        ) {
            Value::String(s) => Ok(s),
            _ => unsupported("non-string get_pagenum_link result"),
        };
    }
    let url = [trailingslashit(&home).as_slice(), &request[start..]].concat();
    let url = if pagenum > 1 {
        add_query_arg(ctx, &[(b"paged".to_vec(), Value::Int(pagenum))], &url)?
    } else {
        url
    };
    match apply_filters(
        ctx,
        "get_pagenum_link",
        Value::String(url),
        &[Value::Int(pagenum)],
    ) {
        Value::String(s) => Ok(s),
        _ => unsupported("non-string get_pagenum_link result"),
    }
}

/// get_pagenum_link($pagenum) (escaped).
pub fn pagenum_link<C: ThemeContext>(ctx: &mut C, pagenum: i64) -> Result<Vec<u8>, ThemeError> {
    let url = pagenum_url(ctx, pagenum)?;
    Ok(content::esc_url(ctx, &url)?)
}

/// html_entity_decode for the entities esc_url produces.
fn decode_esc_url(url: &[u8]) -> Result<Vec<u8>, ThemeError> {
    let decoded = content::replace(
        &content::replace(&content::replace(url, b"&#038;", b"&"), b"&amp;", b"&"),
        b"&#039;",
        b"'",
    );
    if decoded
        .windows(2)
        .any(|w| w[0] == b'&' && (w[1] == b'#' || w[1].is_ascii_alphabetic()))
        && decoded.contains(&b';')
    {
        return unsupported("html_entity_decode of other entities in pagination URLs");
    }
    Ok(decoded)
}

/// get_query_pagination_arrow.
fn arrow<C: ThemeContext>(ctx: &mut C, next: bool) -> Option<Vec<u8>> {
    let kind = match context(ctx, "paginationArrow") {
        Some(Value::String(s)) => s,
        _ => return None,
    };
    let symbol = match (kind.as_slice(), next) {
        (b"arrow", true) => "→",
        (b"arrow", false) => "←",
        (b"chevron", true) => "»",
        (b"chevron", false) => "«",
        _ => return None,
    };
    let direction = if next { "next" } else { "previous" };
    let kind = String::from_utf8_lossy(&kind);
    Some(
        format!("<span class='wp-block-query-pagination-{direction}-arrow is-arrow-{kind}' aria-hidden='true'>{symbol}</span>")
            .into_bytes(),
    )
}

/// The `&` escaping get_{next,previous}_posts_link applies to labels.
fn escape_label(label: &[u8]) -> Result<Vec<u8>, ThemeError> {
    Ok(
        wprs_php::pcre::preg_replace(b"/&([^#])(?![a-z]{1,8};)/i", b"&#038;$1", label, None)
            .map_err(|e| ThemeError::Unsupported(format!("{e:?}")))?
            .0,
    )
}

/// general-template.php::paginate_links with `prev_next` false, the default
/// `end_size` and `type`, on plain permalinks. Returns None for fewer than
/// two pages.
/// paginate_links() arguments beyond the block defaults.
#[derive(Default)]
pub struct Paginate<'a> {
    /// `prev_next` with its `prev_text` and `next_text`.
    pub prev_next: Option<(&'a [u8], &'a [u8])>,
    pub before_page_number: &'a [u8],
    pub after_page_number: &'a [u8],
    pub add_fragment: &'a [u8],
}

#[allow(clippy::too_many_arguments)]
pub fn paginate_links<C: ThemeContext>(
    ctx: &mut C,
    base: &[u8],
    format: &[u8],
    total: i64,
    current: i64,
    mid_size: Option<i64>,
    mut add_args: Vec<(Vec<u8>, Value)>,
    extra: &Paginate,
) -> Result<Option<Vec<u8>>, ThemeError> {
    let pagenum_link = decode_esc_url(&pagenum_link(ctx, 1)?)?;
    let mut url_parts = pagenum_link.split(|c| *c == b'?');
    url_parts.next();
    if let Some(query) = url_parts.next() {
        if ctx.hooks().has("wp_parse_str", None, None).to_bool() {
            return unsupported("wp_parse_str filter callbacks");
        }
        let format_url = content::replace(base, b"%_%", format);
        let format_query = format_url
            .split(|c| *c == b'?')
            .nth(1)
            .unwrap_or_default()
            .to_vec();
        let (Some(format_args), Some(mut url_args)) = (
            wprs_php::functions::parse_str(&format_query),
            wprs_php::functions::parse_str(query),
        ) else {
            return unsupported("unparseable pagination query string");
        };
        for (name, _) in format_args.iter() {
            url_args.remove(name);
        }
        let encoded =
            wprs_formatting::query_arg::urlencode_flat(&url_args).map_err(query_arg_error)?;
        // array_merge: string keys overwrite in place, new keys append.
        for (k, v) in encoded.iter() {
            let Key::String(k) = k else {
                return unsupported("numeric pagination query arguments");
            };
            match add_args.iter_mut().find(|(name, _)| name == k) {
                Some(slot) => slot.1 = v.clone(),
                None => add_args.push((k.clone(), v.clone())),
            }
        }
    }
    if total < 2 {
        return Ok(None);
    }
    let end = 1;
    let mid = match mid_size {
        Some(mid) if mid >= 0 => mid,
        _ => 2,
    };
    let mut links: Vec<Vec<u8>> = Vec::new();
    let mut dots = false;
    let page_link = |ctx: &mut C, page: i64, first: bool| -> Result<Vec<u8>, ThemeError> {
        let link = content::replace(base, b"%_%", if first { b"" } else { format });
        let link = content::replace(&link, b"%#%", page.to_string().as_bytes());
        let mut link = if add_args.is_empty() {
            link
        } else {
            add_query_arg(ctx, &add_args, &link)?
        };
        link.extend_from_slice(extra.add_fragment);
        let link = apply_filters(ctx, "paginate_links", Value::String(link), &[]).to_string_bytes();
        Ok(content::esc_url(ctx, &link)?)
    };
    // $args['before_page_number'] . number_format_i18n( $n ) . $args['after_page_number']
    let number = |ctx: &mut C, n: i64| -> Vec<u8> {
        let display =
            wprs_formatting::numbers::number_format_i18n(ctx, &Value::Int(n), &Value::Int(0))
                .to_string_bytes();
        [
            extra.before_page_number,
            display.as_slice(),
            extra.after_page_number,
        ]
        .concat()
    };
    if let Some((prev_text, _)) = extra.prev_next
        && current != 0
        && 1 < current
    {
        let href = page_link(ctx, current - 1, current == 2)?;
        links.push(
            [
                b"<a class=\"prev page-numbers\" href=\"".as_slice(),
                &href,
                b"\">",
                prev_text,
                b"</a>",
            ]
            .concat(),
        );
    }
    for n in 1..=total {
        if n == current {
            links.push(
                [
                    b"<span aria-current=\"page\" class=\"page-numbers current\">".as_slice(),
                    &number(ctx, n),
                    b"</span>",
                ]
                .concat(),
            );
            dots = true;
        } else if n <= end
            || (current != 0 && n >= current - mid && n <= current + mid)
            || n > total - end
        {
            let href = page_link(ctx, n, n == 1)?;
            let display = number(ctx, n);
            links.push(
                [
                    b"<a class=\"page-numbers\" href=\"".as_slice(),
                    &href,
                    b"\">",
                    &display,
                    b"</a>",
                ]
                .concat(),
            );
            dots = true;
        } else if dots {
            links.push(b"<span class=\"page-numbers dots\">&hellip;</span>".to_vec());
            dots = false;
        }
    }
    if let Some((_, next_text)) = extra.prev_next
        && current != 0
        && current < total
    {
        let href = page_link(ctx, current + 1, false)?;
        links.push(
            [
                b"<a class=\"next page-numbers\" href=\"".as_slice(),
                &href,
                b"\">",
                next_text,
                b"</a>",
            ]
            .concat(),
        );
    }
    let mut args_arr = PhpArray::new();
    args_arr.insert(
        Key::from_bytes(b"base".to_vec()),
        Value::String(base.to_vec()),
    );
    args_arr.insert(
        Key::from_bytes(b"format".to_vec()),
        Value::String(format.to_vec()),
    );
    args_arr.insert(Key::from_bytes(b"total".to_vec()), Value::Int(total));
    args_arr.insert(Key::from_bytes(b"current".to_vec()), Value::Int(current));
    args_arr.insert(
        Key::from_bytes(b"aria_current".to_vec()),
        Value::String(b"page".to_vec()),
    );
    args_arr.insert(Key::from_bytes(b"show_all".to_vec()), Value::Bool(false));
    let (prev_next_flag, prev_text, next_text) = match extra.prev_next {
        Some((p, n)) => (true, p, n),
        None => (
            false,
            b"&laquo; Previous".as_slice(),
            b"Next &raquo;".as_slice(),
        ),
    };
    args_arr.insert(
        Key::from_bytes(b"prev_next".to_vec()),
        Value::Bool(prev_next_flag),
    );
    args_arr.insert(
        Key::from_bytes(b"prev_text".to_vec()),
        Value::String(prev_text.to_vec()),
    );
    args_arr.insert(
        Key::from_bytes(b"next_text".to_vec()),
        Value::String(next_text.to_vec()),
    );
    args_arr.insert(Key::from_bytes(b"end_size".to_vec()), Value::Int(end));
    args_arr.insert(Key::from_bytes(b"mid_size".to_vec()), Value::Int(mid));
    args_arr.insert(
        Key::from_bytes(b"type".to_vec()),
        Value::String(b"plain".to_vec()),
    );
    let mut add_args_arr = PhpArray::new();
    for (k, v) in add_args {
        add_args_arr.insert(Key::String(k), v);
    }
    args_arr.insert(
        Key::from_bytes(b"add_args".to_vec()),
        Value::Array(add_args_arr),
    );
    args_arr.insert(
        Key::from_bytes(b"add_fragment".to_vec()),
        Value::String(extra.add_fragment.to_vec()),
    );
    args_arr.insert(
        Key::from_bytes(b"before_page_number".to_vec()),
        Value::String(extra.before_page_number.to_vec()),
    );
    args_arr.insert(
        Key::from_bytes(b"after_page_number".to_vec()),
        Value::String(extra.after_page_number.to_vec()),
    );
    let r = apply_filters(
        ctx,
        "paginate_links_output",
        Value::String(links.join(&b'\n')),
        &[Value::Array(args_arr)],
    )
    .to_string_bytes();
    Ok(Some(r))
}

/// paginate_links()'s default `base` and `format` for the current request.
pub(crate) fn default_base_format<C: ThemeContext>(
    ctx: &mut C,
) -> Result<(Vec<u8>, Vec<u8>), ThemeError> {
    let first = decode_esc_url(&pagenum_link(ctx, 1)?)?;
    let base_url = first.split(|c| *c == b'?').next().unwrap_or_default();
    let rw = wprs_feeds::permalinks::rewrite(ctx)?;
    // Sites whose permalinks end without a slash link /page/2, not /page/2/.
    let no_slashes = rw.using_permalinks() && !rw.use_trailing_slashes;
    let base = if no_slashes {
        wprs_feeds::permalinks::untrailingslashit(base_url.to_vec())
    } else {
        trailingslashit(base_url)
    };
    let base = [base.as_slice(), b"%_%"].concat();
    let mut format = Vec::new();
    if rw.using_index_permalinks() && !first.windows(9).any(|w| w == b"index.php") {
        format.extend(b"index.php/");
    }
    if rw.using_permalinks() {
        let tail = wprs_feeds::permalinks::user_trailingslashit(
            ctx,
            format!("{}/%#%", rw.pagination_base).into_bytes(),
            "paged",
        )?;
        format.extend(tail);
    } else {
        format.extend(b"?paged=%#%");
    }
    if no_slashes {
        let trimmed = format
            .iter()
            .position(|c| *c != b'/')
            .map_or(Vec::new(), |i| format[i..].to_vec());
        format = [b"/".as_slice(), &trimmed].concat();
    }
    Ok((base, format))
}

/// render_block_core_query_pagination_numbers.
fn pagination_numbers<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let (page_key, page) = query_page(ctx)?;
    let max_page = max_page(ctx);
    let mid_size = attribute(block, &["midSize"]).map(Value::to_int);
    let content = if inherits(ctx) {
        let main = main_query(ctx)?;
        let total = if max_page == 0 || max_page > main.max_num_pages {
            main.max_num_pages
        } else {
            max_page
        };
        let paged = main.vars.get(&key("paged")).map_or(0, Value::to_int);
        let current = if paged != 0 { paged } else { 1 };
        let (base, format) = default_base_format(ctx)?;
        paginate_links(
            ctx,
            &base,
            &format,
            total,
            current,
            mid_size,
            Vec::new(),
            &Paginate::default(),
        )?
    } else {
        let query = custom_query(ctx, page)?;
        let total = if max_page == 0 || max_page > query.max_num_pages {
            query.max_num_pages
        } else {
            max_page
        };
        let format = [b"?".as_slice(), &page_key, b"=%#%"].concat();
        let mut add_args = Vec::new();
        if page != 1 {
            add_args = vec![(b"cst".to_vec(), Value::String(Vec::new()))];
        }
        let paged = get_param(ctx, b"paged")?.filter(Value::to_bool);
        if let Some(paged) = paged {
            add_args = vec![(b"paged".to_vec(), Value::Int(paged.to_int()))];
        }
        paginate_links(
            ctx,
            b"%_%",
            &format,
            total,
            page.max(1),
            mid_size,
            add_args,
            &Paginate::default(),
        )?
    };
    match content {
        Some(content) if !content.is_empty() && content != b"0" => {
            let attributes = wrapper(ctx, block, b"")?;
            Ok(wrap("div", &attributes, &content))
        }
        _ => Ok(Vec::new()),
    }
}

/// `(int) ( $block->context['query']['pages'] ?? 0 )`.
fn max_page<C: ThemeContext>(ctx: &mut C) -> i64 {
    match context(ctx, "query") {
        Some(Value::Array(q)) => q.get(&key("pages")).map_or(0, Value::to_int),
        _ => 0,
    }
}

/// render_block_core_query_pagination_{previous,next,numbers} on plain
/// permalinks.
pub fn pagination_link<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    if context(ctx, "enhancedPagination").is_some_and(|v| v.to_bool()) {
        return unsupported("query pagination with enhanced pagination");
    }
    let name = block.name.as_deref().unwrap_or_default().to_vec();
    if name == b"core/query-pagination-numbers" {
        return pagination_numbers(ctx, block);
    }
    let (page_key, page) = query_page(ctx)?;
    let max_page = max_page(ctx);
    let next = name == b"core/query-pagination-next";
    let mut attributes = wrapper(ctx, block, b"")?;
    let show_label = context(ctx, "showLabel").is_none_or(|v| v.to_bool());
    let label_text = match attribute(block, &["label"]) {
        Some(Value::String(s)) if !s.is_empty() && s != b"0" => crate::blocks::escaped(ctx, s)?,
        _ if next => wprs_feeds::i18n::translate(ctx, "Next Page")?.into_bytes(),
        _ => wprs_feeds::i18n::translate(ctx, "Previous Page")?.into_bytes(),
    };
    let mut label = if show_label {
        label_text.clone()
    } else {
        Vec::new()
    };
    if label.is_empty() {
        attributes.extend([b" aria-label=\"".as_slice(), &label_text, b"\""].concat());
    }
    if let Some(arrow) = arrow(ctx, next) {
        label = if next {
            [label, arrow].concat()
        } else {
            [arrow, label].concat()
        };
    }
    if !inherits(ctx) {
        let target = if next {
            if max_page != 0 && max_page <= page {
                return Ok(Vec::new());
            }
            let pages = custom_query(ctx, page)?.max_num_pages;
            if pages == 0 || pages == page {
                return Ok(Vec::new());
            }
            page + 1
        } else {
            let pages = custom_query(ctx, page)?.max_num_pages;
            let total = if max_page == 0 || max_page > pages {
                pages
            } else {
                max_page
            };
            if !(1 < page && page <= total) {
                return Ok(Vec::new());
            }
            page - 1
        };
        // wp_reset_postdata after the custom query leaves global $post alone
        // unless the main query has a current post; WP_Query never set one.
        let uri = ctx.request_uri();
        let url = add_query_arg(ctx, &[(page_key, Value::Int(target))], &uri)?;
        let href = content::esc_url(ctx, &url)?;
        return Ok([
            b"<a href=\"".as_slice(),
            &href,
            b"\" ",
            &attributes,
            b">",
            &label,
            b"</a>",
        ]
        .concat());
    }
    let main = main_query(ctx)?;
    let paged = main.vars.get(&key("paged")).map_or(0, Value::to_int);
    if main.flags.is_single {
        return Ok(Vec::new());
    }
    let current = paged.max(1);
    let target = if next {
        let max = if max_page > main.max_num_pages {
            main.max_num_pages
        } else {
            max_page
        };
        let max = if max == 0 { main.max_num_pages } else { max };
        if current + 1 > max {
            return Ok(Vec::new());
        }
        current + 1
    } else {
        if paged <= 1 {
            return Ok(Vec::new());
        }
        (paged - 1).max(1)
    };
    let hook = if next {
        "next_posts_link_attributes"
    } else {
        "previous_posts_link_attributes"
    };
    require_unhooked(ctx, hook)?;
    let href = pagenum_link(ctx, target)?;
    let href = content::esc_url(ctx, &href)?;
    Ok([
        b"<a href=\"".as_slice(),
        &href,
        b"\" ",
        &attributes,
        b">",
        &escape_label(&label)?,
        b"</a>",
    ]
    .concat())
}

/// single_term_title('', false) for the queried category or tag.
pub(crate) fn single_term_title<C: ThemeContext>(
    ctx: &mut C,
    main: &wprs_query::wp_query::WpQuery,
) -> Result<Option<Vec<u8>>, ThemeError> {
    let (object, _) = wprs_query::wp_query::get_queried_object(ctx, main)?;
    let Some(wprs_query::wp_query::QueriedObject::Term(term)) = object else {
        return Ok(None);
    };
    let hook = if main.flags.is_category {
        "single_cat_title"
    } else if main.flags.is_tag {
        "single_tag_title"
    } else if main.flags.is_tax {
        "single_term_title"
    } else {
        return Ok(None);
    };
    let name = apply_filters(ctx, hook, Value::String(field(&term, "name")), &[]);
    let name = match name {
        Value::String(s) => s,
        Value::Null | Value::Bool(false) => Vec::new(),
        _ => return unsupported("non-string single term title"),
    };
    Ok((!name.is_empty() && name != b"0").then_some(name))
}

/// general-template.php::get_the_archive_title.
pub(crate) fn archive_title<C: ThemeContext>(
    ctx: &mut C,
    main: &wprs_query::wp_query::WpQuery,
    show_prefix: bool,
) -> Result<Vec<u8>, ThemeError> {
    let f = main.flags;
    let post = ctx.feed_state().post.clone();
    let post_date = |ctx: &mut C, pattern: &str| -> Result<Vec<u8>, ThemeError> {
        let Some(post) = post.clone() else {
            return Ok(Vec::new());
        };
        let date = crate::date::post_datetime(ctx, &field(&post, "post_date"))?;
        let formatted = crate::date::format(ctx, &date, pattern)?;
        match apply_filters(
            ctx,
            "get_the_date",
            Value::String(formatted.into_bytes()),
            &[
                Value::String(pattern.as_bytes().to_vec()),
                content::post_value(&post),
            ],
        ) {
            Value::String(s) => Ok(s),
            _ => unsupported("non-string get_the_date result"),
        }
    };
    let (title, prefix): (Vec<u8>, Vec<u8>) = if f.is_category {
        (
            single_term_title(ctx, main)?.unwrap_or_default(),
            wprs_feeds::i18n::translate_context(ctx, "Category:", "category archive title prefix")?
                .into_bytes(),
        )
    } else if f.is_tag {
        (
            single_term_title(ctx, main)?.unwrap_or_default(),
            wprs_feeds::i18n::translate_context(ctx, "Tag:", "tag archive title prefix")?
                .into_bytes(),
        )
    } else if f.is_author {
        // get_the_author(): WP::register_globals set $authordata to the
        // queried author (get_userdata( get_queried_object_id() )).
        let (queried, _) = wprs_query::wp_query::get_queried_object(ctx, main)?;
        let name = match queried {
            Some(wprs_query::wp_query::QueriedObject::User(author)) => {
                wprs_query::cache::get_user_field(ctx, author, "display_name")?.unwrap_or_default()
            }
            _ => Vec::new(),
        };
        let name = match apply_filters(ctx, "the_author", Value::String(name), &[]) {
            Value::String(s) => s,
            _ => return unsupported("non-string the_author result"),
        };
        (
            name,
            wprs_feeds::i18n::translate_context(ctx, "Author:", "author archive title prefix")?
                .into_bytes(),
        )
    } else if f.is_year {
        let fmt = wprs_feeds::i18n::translate_context(ctx, "Y", "yearly archives date format")?;
        (
            post_date(ctx, &fmt)?,
            wprs_feeds::i18n::translate_context(ctx, "Year:", "date archive title prefix")?
                .into_bytes(),
        )
    } else if f.is_month {
        let fmt = wprs_feeds::i18n::translate_context(ctx, "F Y", "monthly archives date format")?;
        (
            post_date(ctx, &fmt)?,
            wprs_feeds::i18n::translate_context(ctx, "Month:", "date archive title prefix")?
                .into_bytes(),
        )
    } else if f.is_day {
        let fmt = wprs_feeds::i18n::translate_context(ctx, "F j, Y", "daily archives date format")?;
        (
            post_date(ctx, &fmt)?,
            wprs_feeds::i18n::translate_context(ctx, "Day:", "date archive title prefix")?
                .into_bytes(),
        )
    } else if f.is_tax
        && let (Some(wprs_query::wp_query::QueriedObject::Term(term)), _) =
            wprs_query::wp_query::get_queried_object(ctx, main)?
        && field(&term, "taxonomy") == b"post_format"
    {
        // is_tax( 'post_format', 'post-format-*' ) compares the term's slug.
        let (msgid, ctx_str) = match field(&term, "slug").as_slice() {
            b"post-format-aside" => ("Asides", Some("post format archive title")),
            b"post-format-gallery" => ("Galleries", Some("post format archive title")),
            b"post-format-image" => ("Images", Some("post format archive title")),
            b"post-format-video" => ("Videos", Some("post format archive title")),
            b"post-format-quote" => ("Quotes", Some("post format archive title")),
            b"post-format-link" => ("Links", Some("post format archive title")),
            b"post-format-status" => ("Statuses", Some("post format archive title")),
            b"post-format-audio" => ("Audio", Some("post format archive title")),
            b"post-format-chat" => ("Chats", Some("post format archive title")),
            _ => ("Archives", None),
        };
        let translated = match ctx_str {
            Some(c) => wprs_feeds::i18n::translate_context(ctx, msgid, c)?,
            None => wprs_feeds::i18n::translate(ctx, msgid)?,
        };
        (translated.into_bytes(), Vec::new())
    } else if f.is_tax || f.is_post_type_archive {
        return unsupported("archive titles for taxonomies and post type archives");
    } else {
        (
            wprs_feeds::i18n::translate(ctx, "Archives")?.into_bytes(),
            Vec::new(),
        )
    };
    let original = title.clone();
    let prefix = prefix.as_slice();
    let prefix = if show_prefix {
        apply_filters(
            ctx,
            "get_the_archive_title_prefix",
            Value::String(prefix.to_vec()),
            &[],
        )
    } else {
        // __return_empty_string at priority 1 runs before other callbacks.
        apply_filters(
            ctx,
            "get_the_archive_title_prefix",
            Value::String(Vec::new()),
            &[],
        )
    };
    let prefix = match prefix {
        Value::String(s) => s,
        Value::Null | Value::Bool(false) => Vec::new(),
        _ => return unsupported("non-string archive title prefix"),
    };
    let title = if !prefix.is_empty() && prefix != b"0" {
        [prefix.as_slice(), b" <span>", &title, b"</span>"].concat()
    } else {
        title
    };
    match apply_filters(
        ctx,
        "get_the_archive_title",
        Value::String(title),
        &[Value::String(original), Value::String(prefix)],
    ) {
        Value::String(s) => Ok(s),
        _ => unsupported("non-string get_the_archive_title result"),
    }
}

/// render_block_core_query_title.
pub fn query_title<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let kind = match attribute(block, &["type"]) {
        Some(Value::String(s)) if !s.is_empty() && s != b"0" => s.clone(),
        _ => return Ok(Vec::new()),
    };
    let main = main_query(ctx)?;
    let (is_archive, is_search) = (main.flags.is_archive, main.flags.is_search);
    if kind == b"post-type" {
        return unsupported("post-type query titles");
    }
    if (kind == b"archive" && !is_archive) || (kind == b"search" && !is_search) {
        return Ok(Vec::new());
    }
    let mut title = Vec::new();
    if is_archive {
        let show_prefix = attribute(block, &["showPrefix"]).is_none_or(Value::to_bool);
        if !show_prefix
            && ctx
                .hooks()
                .has("get_the_archive_title_prefix", None, None)
                .to_bool()
        {
            return unsupported("get_the_archive_title_prefix callbacks with showPrefix false");
        }
        title = archive_title(ctx, &main, show_prefix)?;
    }
    if is_search {
        title = wprs_feeds::i18n::translate(ctx, "Search results")?.into_bytes();
        if attribute(block, &["showSearchTerm"]).is_none_or(Value::to_bool) {
            // get_search_query(): esc_attr of the filtered `s` query var.
            let search = match main.vars.get(&key("s")) {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => Vec::new(),
                Some(_) => return unsupported("non-string search query var"),
            };
            let search = match apply_filters(ctx, "get_search_query", Value::String(search), &[]) {
                Value::String(s) => s,
                _ => return unsupported("non-string get_search_query result"),
            };
            let search = content::esc_attr(ctx, &search)?;
            let tpl = wprs_feeds::i18n::translate(ctx, "Search results for: &#8220;%s&#8221;")?;
            title = wprs_feeds::i18n::sprintf_str(&tpl, &[&String::from_utf8_lossy(&search)])
                .into_bytes();
        }
    }
    let level = attribute(block, &["level"]).map_or(1, Value::to_int);
    let tag = if level == 0 {
        "p".to_string()
    } else {
        format!("h{level}")
    };
    let align = match attribute(block, &["textAlign"]) {
        Some(Value::String(s)) if !s.is_empty() && s != b"0" => {
            [b"has-text-align-".as_slice(), s].concat()
        }
        _ => Vec::new(),
    };
    let attributes = wrapper(ctx, block, &align)?;
    Ok(wrap(&tag, &attributes, &title))
}

/// render_block_core_term_description for the queried term (term_description()).
pub fn term_description<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
) -> Result<Vec<u8>, ThemeError> {
    if context(ctx, "termId").is_some() && context(ctx, "taxonomy").is_some() {
        return unsupported("term-description with term context");
    }
    let description = queried_term_description(ctx)?;
    // empty( $term_description ).
    if description.is_empty() || description == b"0" {
        return Ok(Vec::new());
    }
    let mut classes: Vec<Vec<u8>> = Vec::new();
    if let Some(align) = attribute(block, &["textAlign"]).filter(|v| !matches!(v, Value::Null)) {
        classes.push([b"has-text-align-".as_slice(), &strval(align)].concat());
    }
    if has_link_color(block) {
        classes.push(b"has-link-color".to_vec());
    }
    let attributes = wrapper(ctx, block, &classes.join(&b' '))?;
    Ok([
        b"<div ".as_slice(),
        &attributes,
        b">",
        &description,
        b"</div>",
    ]
    .concat())
}

/// term_description() for the queried term: empty outside term archives.
pub(crate) fn queried_term_description<C: ThemeContext>(
    ctx: &mut C,
) -> Result<Vec<u8>, ThemeError> {
    let main = main_query(ctx)?;
    if !(main.flags.is_category || main.flags.is_tag || main.flags.is_tax) {
        return Ok(Vec::new());
    }
    let (object, _) = wprs_query::wp_query::get_queried_object(ctx, &main)?;
    let Some(wprs_query::wp_query::QueriedObject::Term(term)) = object else {
        return Ok(Vec::new());
    };
    let taxonomy = String::from_utf8_lossy(&field(&term, "taxonomy")).into_owned();
    // get_term_field( 'description', $term_id ): get_term()'s filters, then
    // sanitize_term_field( 'description', ..., 'display' ).
    for hook in [
        "get_term".to_string(),
        format!("get_{taxonomy}"),
        "term_description".to_string(),
        format!("{taxonomy}_description"),
    ] {
        require_unhooked(ctx, &hook)?;
    }
    let description = field(&term, "description");
    term_description_display(ctx, &description)
}

/// The default-filters.php 'term_description' display callbacks, in
/// registration order: wptexturize, convert_chars, wpautop,
/// shortcode_unautop (the admin-only wp_kses_data does not run here).
fn term_description_display<C: ThemeContext>(
    ctx: &mut C,
    description: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    fn pcre(error: impl std::fmt::Debug) -> ThemeError {
        ThemeError::Unsupported(format!("regular expression failure: {error:?}"))
    }
    let value = wprs_formatting::texturize::wptexturize(ctx, description).map_err(pcre)?;
    let value = wprs_formatting::chars::convert_chars(&value).map_err(pcre)?;
    let value = wprs_formatting::autop::wpautop(&value, true).map_err(pcre)?;
    wprs_formatting::autop::shortcode_unautop(ctx, &value).map_err(pcre)
}

/// render_block_core_query_total.
pub fn query_total<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let attributes = wrapper(ctx, block, b"")?;
    let (query, current_page) = if inherits(ctx) {
        let main = main_query(ctx)?;
        let paged = main.vars.get(&key("paged")).map_or(1, Value::to_int);
        (main, paged.max(1))
    } else {
        let page_key = match context(ctx, "queryId") {
            Some(Value::Null) | None => b"query-page".to_vec(),
            Some(Value::Array(_) | Value::Object { .. }) => {
                return unsupported("non-scalar queryId context");
            }
            Some(id) => [b"query-".as_slice(), &strval(&id), b"-page"].concat(),
        };
        let page = get_param(ctx, &page_key)?.map_or(1, |v| v.to_int());
        (custom_query(ctx, page)?, page)
    };
    let max_rows = query.found_posts;
    let per_page = query
        .vars
        .get(&key("posts_per_page"))
        .map_or(0, Value::to_int);
    let start = if max_rows == 0 {
        0
    } else {
        (current_page - 1) * per_page + 1
    };
    let end = (start + per_page - 1).min(max_rows);
    let display = match crate::blocks::attribute(block, &["displayType"]) {
        Some(Value::String(s)) => s.clone(),
        _ => b"total-results".to_vec(),
    };
    let output = if display == b"range-display" {
        if start == end {
            let tpl = wprs_feeds::i18n::translate(ctx, "Displaying %1$s of %2$s")?;
            wprs_feeds::i18n::sprintf_str(&tpl, &[&start.to_string(), &max_rows.to_string()])
        } else {
            let tpl = wprs_feeds::i18n::translate(ctx, "Displaying %1$s – %2$s of %3$s")?;
            wprs_feeds::i18n::sprintf_str(
                &tpl,
                &[&start.to_string(), &end.to_string(), &max_rows.to_string()],
            )
        }
    } else {
        let tpl = wprs_feeds::i18n::translate_plural(
            ctx,
            "%d result found",
            "%d results found",
            max_rows,
        )?;
        wprs_feeds::i18n::sprintf_str(&tpl, &[&max_rows.to_string()])
    };
    Ok(wrap("div", &attributes, output.as_bytes()))
}

/// The dynamic blocks this module renders (their render_callback).
pub(crate) fn renderers<C: crate::ThemeContext>() -> Vec<crate::blocks::Renderer<C>> {
    use crate::blocks::Renderer;
    vec![
        Renderer::new(b"core/query", query),
        Renderer::new(b"core/query-title", |ctx, block, _| query_title(ctx, block)),
        Renderer::new(b"core/query-total", |ctx, block, _| query_total(ctx, block)),
        Renderer::new(b"core/term-description", |ctx, block, _| {
            term_description(ctx, block)
        }),
        Renderer::new(b"core/post-template", |ctx, block, _| {
            post_template(ctx, block)
        }),
        Renderer::new(b"core/query-no-results", no_results),
        Renderer::new(b"core/query-pagination", pagination),
        Renderer::new(b"core/query-pagination-previous", |ctx, block, _| {
            pagination_link(ctx, block)
        }),
        Renderer::new(b"core/query-pagination-next", |ctx, block, _| {
            pagination_link(ctx, block)
        }),
        Renderer::new(b"core/query-pagination-numbers", |ctx, block, _| {
            pagination_link(ctx, block)
        }),
    ]
}
