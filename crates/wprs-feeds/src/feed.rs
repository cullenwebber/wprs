//! Default callbacks and helpers for the_content, the_content_feed,
//! get_the_excerpt/the_excerpt_rss, the_title/the_title_rss, the_author,
//! bloginfo and document_title, plus get_the_content, get_permalink and
//! post_password_required for anonymous requests.
use crate::{FeedContext, FeedError, unsupported};
use std::sync::Arc;
use wprs_blocks::Block;
use wprs_formatting::{autop, chars, smilies, texturize};
use wprs_hooks::{Callback, Registry, apply_filters};
use wprs_php::pcre;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;
use wprs_query::wp_query::{WpQuery, post_field, post_id};

pub fn field(post: &Row, name: &str) -> Vec<u8> {
    post_field(post, name).unwrap_or_default().to_vec()
}
fn text(v: &[u8]) -> Value {
    Value::String(v.to_vec())
}
fn bytes(v: &Value) -> Vec<u8> {
    match v {
        Value::String(s) => s.clone(),
        Value::Int(n) => n.to_string().into_bytes(),
        _ => Vec::new(),
    }
}
pub fn post_value(post: &Row) -> Value {
    let mut properties = PhpArray::with_capacity(post.len());
    for (name, value) in post {
        properties.insert(
            Key::from_bytes(name.as_bytes().to_vec()),
            value.clone().map_or(Value::Null, Value::String),
        );
    }
    Value::Object {
        class: "WP_Post".into(),
        properties,
    }
}
fn current_post<C: FeedContext>(ctx: &mut C) -> Option<Row> {
    ctx.feed_state().post.clone()
}
fn option_bytes<C: FeedContext>(ctx: &mut C, name: &str) -> Result<Vec<u8>, FeedError> {
    Ok(match wprs_options::get(ctx, name, None)? {
        Value::String(s) => s,
        Value::Int(n) => n.to_string().into_bytes(),
        Value::Bool(true) => b"1".to_vec(),
        _ => Vec::new(),
    })
}

/// Validates an XML namespace prefix per WordPress 7.2 `wp_get_feed_namespaces`:
/// `/^[\p{L}_][\p{L}\p{M}\p{N}._\-\x{B7}]*\z/u` and not reserved `xml`/`xmlns`.
fn is_valid_xml_namespace_prefix(prefix: &str) -> bool {
    let mut chars = prefix.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_alphabetic() || first == '_') {
        return false;
    }
    if !chars.all(|c| {
        c.is_alphabetic()
            || c.is_numeric()
            || matches!(c, '.' | '_' | '-' | '\u{00B7}')
            // Unicode combining marks (`\p{M}`): general non-ASCII non-whitespace marks.
            || (!c.is_ascii() && !c.is_whitespace() && !c.is_control() && !c.is_alphanumeric())
    }) {
        return false;
    }
    !prefix.eq_ignore_ascii_case("xml") && !prefix.eq_ignore_ascii_case("xmlns")
}

/// `feed.php::wp_get_feed_namespaces( string $type )` (WordPress 7.2).
///
/// Returns deduplicated `(prefix, uri)` pairs for the feed root element,
/// filtered through `wp_feed_namespaces` while preserving the feed type's
/// default namespaces.
pub fn wp_get_feed_namespaces<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    feed_type: &str,
) -> Result<Vec<(String, String)>, FeedError> {
    let defaults: &[(&str, &str)] = match feed_type {
        "rss2" => &[
            ("content", "http://purl.org/rss/1.0/modules/content/"),
            ("wfw", "http://wellformedweb.org/CommentAPI/"),
            ("dc", "http://purl.org/dc/elements/1.1/"),
            ("atom", "http://www.w3.org/2005/Atom"),
            ("sy", "http://purl.org/rss/1.0/modules/syndication/"),
            ("slash", "http://purl.org/rss/1.0/modules/slash/"),
        ],
        "rss2-comments" => &[
            ("content", "http://purl.org/rss/1.0/modules/content/"),
            ("dc", "http://purl.org/dc/elements/1.1/"),
            ("atom", "http://www.w3.org/2005/Atom"),
            ("sy", "http://purl.org/rss/1.0/modules/syndication/"),
        ],
        "rdf" => &[
            ("rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#"),
            ("dc", "http://purl.org/dc/elements/1.1/"),
            ("sy", "http://purl.org/rss/1.0/modules/syndication/"),
            ("admin", "http://webns.net/mvcb/"),
            ("content", "http://purl.org/rss/1.0/modules/content/"),
        ],
        "atom" | "atom-comments" => &[("thr", "http://purl.org/syndication/thread/1.0")],
        _ => &[],
    };

    let mut default_arr = PhpArray::new();
    for (prefix, uri) in defaults {
        default_arr.insert(
            Key::from_bytes(prefix.as_bytes().to_vec()),
            text(uri.as_bytes()),
        );
    }

    let filtered = apply_filters(
        ctx,
        "wp_feed_namespaces",
        Value::Array(default_arr.clone()),
        &[text(feed_type.as_bytes())],
    );
    let mut merged = match filtered {
        Value::Array(arr) => arr,
        _ => PhpArray::new(),
    };
    // array_merge( $namespaces, $defaults ): default namespaces cannot be removed.
    for (k, v) in default_arr.iter() {
        merged.insert(k.clone(), v.clone());
    }

    let mut sanitized = Vec::new();
    for (k, v) in merged.iter() {
        let prefix = match k {
            Key::String(b) => match std::str::from_utf8(b) {
                Ok(s) => s.to_owned(),
                Err(_) => continue,
            },
            Key::Int(n) => n.to_string(),
        };
        if !is_valid_xml_namespace_prefix(&prefix) {
            continue;
        }
        let Value::String(uri_bytes) = v else {
            continue;
        };
        if uri_bytes.is_empty() || uri_bytes == b"0" {
            continue;
        }
        let Ok(uri) = std::str::from_utf8(uri_bytes) else {
            continue;
        };
        sanitized.push((prefix, uri.to_owned()));
    }
    Ok(sanitized)
}

/// `feed.php::wp_feed_namespaces( string $type )` (WordPress 7.2).
///
/// Formats `xmlns:{prefix}="{esc_attr(uri)}"\n\t` for every namespace returned
/// by [`wp_get_feed_namespaces`].
pub fn wp_feed_namespaces<C: wprs_formatting::escaping::EscapeContext>(
    ctx: &mut C,
    feed_type: &str,
) -> Result<Vec<u8>, FeedError> {
    let namespaces = wp_get_feed_namespaces(ctx, feed_type)?;
    let mut out = Vec::new();
    for (prefix, uri) in namespaces {
        let escaped = wprs_formatting::escaping::esc_attr(ctx, uri.as_bytes())
            .map_err(|_| FeedError::Unsupported("feed namespace esc_attr".into()))?;
        let escaped_bytes = bytes(&escaped);
        out.extend_from_slice(b"xmlns:");
        out.extend_from_slice(prefix.as_bytes());
        out.extend_from_slice(b"=\"");
        out.extend_from_slice(&escaped_bytes);
        out.extend_from_slice(b"\"\n\t");
    }
    Ok(out)
}

/// link-template.php::home_url($path) with the default scheme.
pub fn home_url<C: FeedContext>(ctx: &mut C, path: &[u8]) -> Result<Vec<u8>, FeedError> {
    let mut url = option_bytes(ctx, "home")?;
    if !path.is_empty() {
        let start = path.iter().position(|c| *c != b'/').unwrap_or(path.len());
        url.push(b'/');
        url.extend_from_slice(&path[start..]);
    }
    if !ctx.hooks().observes_filter("home_url") {
        ctx.hooks().record_unobserved_filter("home_url");
        return Ok(url);
    }
    Ok(bytes(&apply_filters(
        ctx,
        "home_url",
        text(&url),
        &[text(path), Value::Null, Value::Null],
    )))
}

/// link-template.php::get_permalink.
pub fn get_permalink<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    crate::permalinks::get_permalink(ctx, post)
}

/// post-template.php::post_password_required, consulting the request's
/// `wp-postpass_<COOKIEHASH>` cookie when present.
pub fn post_password_required<C: FeedContext>(ctx: &mut C, post: &Row) -> bool {
    let required = match post_field(post, "post_password") {
        Some(pw) if !pw.is_empty() => !ctx.post_password_cookie_matches(pw),
        _ => false,
    };
    if !ctx.hooks().observes_filter("post_password_required") {
        ctx.hooks()
            .record_unobserved_filter("post_password_required");
        return required;
    }
    apply_filters(
        ctx,
        "post_password_required",
        Value::Bool(required),
        &[post_value(post)],
    )
    .to_bool()
}

/// post-template.php::get_the_password_form for an anonymous visitor.
pub fn password_form<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    password_form_with_invalid(ctx, post, false)
}

/// post-template.php::get_the_password_form with optional invalid-password state
/// (when referer matches the post permalink and a wp-postpass cookie is present).
pub fn password_form_with_invalid<C: FeedContext>(
    ctx: &mut C,
    post: &Row,
    invalid: bool,
) -> Result<Vec<u8>, FeedError> {
    let id = post_id(post);
    let field_id = format!("pwbox-{id}");
    let (invalid_password, invalid_password_html, aria, class): (Vec<u8>, Vec<u8>, Vec<u8>, &[u8]) =
        if id != 0 && invalid {
            let invalid_default = crate::i18n::translate(ctx, "Invalid password.")?;
            let msg = bytes(&apply_filters(
                ctx,
                "the_password_form_incorrect_password",
                text(invalid_default.as_bytes()),
                &[post_value(post)],
            ));
            let html = [
                b"<div class=\"post-password-form-invalid-password\" role=\"alert\"><p id=\"error-"
                    .as_slice(),
                field_id.as_bytes(),
                b"\">",
                &msg,
                b"</p></div>",
            ]
            .concat();
            let aria = [
                b" aria-describedby=\"error-".as_slice(),
                field_id.as_bytes(),
                b"\"",
            ]
            .concat();
            (msg, html, aria, b" password-form-error")
        } else {
            (Vec::new(), Vec::new(), Vec::new(), b"")
        };
    let permalink = get_permalink(ctx, post)?;
    let escaped = esc_attr(ctx, &permalink)?;
    let redirect = [
        b"<input type=\"hidden\" name=\"redirect_to\" value=\"".as_slice(),
        &escaped,
        b"\" />",
    ]
    .concat();
    let (button_class, open, close): (&[u8], &[u8], &[u8]) = if ctx.is_block_theme() {
        if !ctx
            .render_state()
            .enqueued_styles
            .iter()
            .any(|h| h == "wp-block-button")
        {
            ctx.render_state()
                .enqueued_styles
                .push("wp-block-button".into());
        }
        (
            b" class=\"wp-block-button__link wp-element-button\"",
            b"<span class=\"wp-block-button\">",
            b"</span>",
        )
    } else {
        (b"", b"", b"")
    };
    let siteurl = option_bytes(ctx, "siteurl")?;
    let action = esc_url(
        ctx,
        &[siteurl.as_slice(), b"/wp-login.php?action=postpass"].concat(),
    )?;
    let intro = crate::i18n::translate(
        ctx,
        "This content is password-protected. To view it, please enter the password below.",
    )?;
    let pass_label = crate::i18n::translate(ctx, "Password:")?;
    let enter_raw = crate::i18n::translate_context(ctx, "Enter", "post password form")?;
    let enter_attr = esc_attr(ctx, enter_raw.as_bytes())?;
    let output = [
        b"<form action=\"".as_slice(),
        &action,
        b"\" class=\"post-password-form",
        class,
        b"\" method=\"post\">",
        &redirect,
        &invalid_password_html,
        b"\n\t<p>",
        intro.as_bytes(),
        b"</p>\n\t<p><label for=\"",
        field_id.as_bytes(),
        b"\">",
        pass_label.as_bytes(),
        b" <input name=\"post_password\" id=\"",
        field_id.as_bytes(),
        b"\" type=\"password\" spellcheck=\"false\" required size=\"20\"",
        &aria,
        b" /></label> ",
        open,
        b"<input type=\"submit\" name=\"Submit\"",
        button_class,
        b" value=\"",
        &enter_attr,
        b"\" />",
        close,
        b"</p></form>\n\t",
    ]
    .concat();
    Ok(bytes(&apply_filters(
        ctx,
        "the_password_form",
        text(&output),
        &[post_value(post), text(&invalid_password)],
    )))
}

pub fn esc_url<C: FeedContext>(ctx: &mut C, url: &[u8]) -> Result<Vec<u8>, FeedError> {
    match wprs_formatting::url::esc_url(ctx, text(url), Value::Null, text(b"display")) {
        Ok(v) => Ok(bytes(&v)),
        Err(e) => unsupported(e.to_string()),
    }
}
pub fn esc_attr<C: FeedContext>(ctx: &mut C, value: &[u8]) -> Result<Vec<u8>, FeedError> {
    match wprs_formatting::escaping::esc_attr(ctx, value) {
        Ok(v) => Ok(bytes(&v)),
        Err(e) => unsupported(e.to_string()),
    }
}

/// The parts of a WP_Query that WP_Query::generate_postdata reads from `$this`.
#[derive(Debug, Clone, Default)]
pub struct PostdataQuery {
    pub is_single: bool,
    pub is_page: bool,
    pub is_feed: bool,
    pub is_preview: bool,
    /// `$this->get('page')` as an integer (get_posts stores absint()).
    pub page: i64,
}
impl PostdataQuery {
    pub fn of(query: &WpQuery) -> Self {
        Self {
            is_single: query.flags.is_single,
            is_page: query.flags.is_page,
            is_feed: query.flags.is_feed,
            is_preview: query.flags.is_preview,
            page: query
                .vars
                .get(&Key::String(b"page".to_vec()))
                .map_or(0, Value::to_int),
        }
    }
}

/// The elements of WP_Query::generate_postdata that post content reads.
/// `$id`, `$authordata`, `$currentday` and `$currentmonth` are not read here.
#[derive(Debug, Clone)]
pub struct Postdata {
    pub page: i64,
    pub pages: Vec<Vec<u8>>,
    pub multipage: bool,
    pub more: bool,
    pub numpages: i64,
}

/// query.php::get_queried_object_id on the global `$wp_query`.
fn queried_object_id<C: FeedContext>(ctx: &mut C) -> Result<i64, FeedError> {
    let Some(main) = ctx.feed_state().wp_query.clone() else {
        return Ok(0);
    };
    Ok(wprs_query::wp_query::get_queried_object(ctx, &main)?.1)
}

/// The global `$wp_query` as generate_postdata's `$this`.
fn main_postdata_query<C: FeedContext>(ctx: &mut C) -> PostdataQuery {
    ctx.feed_state()
        .wp_query
        .as_deref()
        .map(PostdataQuery::of)
        .unwrap_or_default()
}

/// Records setup_postdata($post) on `query`: the_post has fired.
pub fn setup_postdata<C: FeedContext>(ctx: &mut C, query: &WpQuery, post: &Row) {
    ctx.feed_state().postdata = Some((PostdataQuery::of(query), post.clone()));
}

/// class-wp-query.php::WP_Query::generate_postdata, content elements only.
pub fn generate_postdata<C: FeedContext>(
    ctx: &mut C,
    query: &PostdataQuery,
    post: &Row,
) -> Result<Postdata, FeedError> {
    let mut page = query.page;
    if page == 0 {
        page = 1;
    }
    // get_queried_object_id() is evaluated first in PHP; it has no effect on
    // the result unless is_page() || is_single(), so it is read only then.
    let mut more = if (query.is_page || query.is_single) && queried_object_id(ctx)? == post_id(post)
    {
        true
    } else {
        query.is_feed
    };
    let post_content = field(post, "post_content");
    let pages = if post_content.windows(15).any(|w| w == b"<!--nextpage-->") {
        let mut content = replace(&post_content, b"\n<!--nextpage-->\n", b"<!--nextpage-->");
        content = replace(&content, b"\n<!--nextpage-->", b"<!--nextpage-->");
        content = replace(&content, b"<!--nextpage-->\n", b"<!--nextpage-->");
        content = replace(&content, b"<!-- wp:nextpage -->", b"");
        content = replace(&content, b"<!-- /wp:nextpage -->", b"");
        if content.starts_with(b"<!--nextpage-->") {
            content = content[15..].to_vec();
        }
        explode(&content, b"<!--nextpage-->", None)
    } else {
        vec![post_content]
    };
    let mut list = PhpArray::new();
    for (i, part) in pages.into_iter().enumerate() {
        list.insert(Key::Int(i as i64), Value::String(part));
    }
    let filtered = apply_filters(
        ctx,
        "content_pagination",
        Value::Array(list),
        &[post_value(post)],
    );
    take_error(ctx)?;
    let Value::Array(filtered) = filtered else {
        return unsupported("non-array content_pagination filter result");
    };
    let mut pages = Vec::new();
    for (index, (key, value)) in filtered.iter().enumerate() {
        if *key != Key::Int(index as i64) {
            return unsupported("non-list content_pagination filter result");
        }
        match value {
            Value::String(s) => pages.push(s.clone()),
            _ => return unsupported("non-string content_pagination pages"),
        }
    }
    let numpages = pages.len() as i64;
    let multipage = if numpages > 1 {
        if page > 1 {
            more = true;
        }
        true
    } else {
        false
    };
    Ok(Postdata {
        page,
        pages,
        multipage,
        more,
        numpages,
    })
}

/// The `$page`, `$pages`, `$multipage`, `$more` and `$numpages` globals:
/// None until setup_postdata() has run (the globals are then unset).
pub fn postdata_globals<C: FeedContext>(ctx: &mut C) -> Result<Option<Postdata>, FeedError> {
    let Some((query, post)) = ctx.feed_state().postdata.clone() else {
        return Ok(None);
    };
    Ok(Some(generate_postdata(ctx, &query, &post)?))
}

/// explode($separator, $string[, $limit]) for a non-empty separator.
fn explode(text: &[u8], separator: &[u8], limit: Option<usize>) -> Vec<Vec<u8>> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i + separator.len() <= text.len() {
        if limit.is_some_and(|l| parts.len() + 1 >= l) {
            break;
        }
        if &text[i..i + separator.len()] == separator {
            parts.push(text[start..i].to_vec());
            i += separator.len();
            start = i;
        } else {
            i += 1;
        }
    }
    parts.push(text[start..].to_vec());
    parts
}

fn php_trim(s: &[u8]) -> &[u8] {
    let strip = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = s.iter().position(|c| !strip(c)).unwrap_or(s.len());
    let end = s.iter().rposition(|c| !strip(c)).map_or(start, |i| i + 1);
    &s[start..end]
}

/// PHP empty() for a string.
fn empty(s: &[u8]) -> bool {
    s.is_empty() || s == b"0"
}

/// post-template.php::get_the_content() for the global `$post` (`post`),
/// with the default more-link text and `$strip_teaser = false`.
pub fn get_the_content<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    get_the_content_with(ctx, None, false, post, false)
}

/// post-template.php::get_the_content($more_link_text, $strip_teaser, $post).
/// `more_link_text` None is PHP null (the default text); `explicit_post`
/// says whether `$post` was passed rather than taken from the global.
pub fn get_the_content_with<C: FeedContext>(
    ctx: &mut C,
    more_link_text: Option<&[u8]>,
    strip_teaser: bool,
    post: &Row,
    explicit_post: bool,
) -> Result<Vec<u8>, FeedError> {
    let mut strip_teaser = strip_teaser;
    let elements = match ctx.feed_state().postdata.clone() {
        Some((query, setup)) if !explicit_post => generate_postdata(ctx, &query, &setup)?,
        _ => {
            let query = main_postdata_query(ctx);
            generate_postdata(ctx, &query, post)?
        }
    };
    // The default text is built from the_title_attribute() before the
    // password check in PHP; its filters are pure, so it is built only
    // where it is read. `None` here stands for that default.
    let mut more_link_text: Option<Vec<u8>> = more_link_text.map(<[u8]>::to_vec);
    let default_text = more_link_text.is_none();

    if post_password_required(ctx, post) {
        return password_form(ctx, post);
    }

    let mut page = elements.page;
    let count = elements.pages.len() as i64;
    if page > count {
        page = count;
    }
    // An index outside $pages reads as null, which preg_match treats as ''.
    let mut content = usize::try_from(page - 1)
        .ok()
        .and_then(|i| elements.pages.get(i).cloned())
        .unwrap_or_default();
    let mut has_teaser = false;
    let parts = if let Some(groups) = pcre::preg_match(b"/<!--more(.*?)?-->/", &content)? {
        let whole = groups[0]
            .map(|(s, e)| content[s..e].to_vec())
            .unwrap_or_default();
        let inner = groups
            .get(1)
            .copied()
            .flatten()
            .map(|(s, e)| content[s..e].to_vec())
            .unwrap_or_default();
        if has_block(b"more", &content) {
            content = pcre::preg_replace(b"/<!-- \\/?wp:more(.*?) -->/", b"", &content, None)?.0;
        }
        let parts = explode(&content, &whole, Some(2));
        let text_nonempty = default_text || more_link_text.as_deref().is_some_and(|t| !empty(t));
        if !empty(&inner) && text_nonempty {
            let trimmed = php_trim(&inner);
            let no_null = wprs_formatting::protocols::no_null(trimmed, true);
            more_link_text = Some(wprs_php::tags::strip_tags(&no_null));
        }
        has_teaser = true;
        parts
    } else {
        vec![content]
    };

    if field(post, "post_content")
        .windows(15)
        .any(|w| w == b"<!--noteaser-->")
        && (!elements.multipage || page == 1)
    {
        strip_teaser = true;
    }

    let mut output = parts[0].clone();
    if elements.more && strip_teaser && has_teaser {
        output.clear();
    }

    if parts.len() > 1 {
        let id = post_id(post);
        if elements.more {
            output.extend_from_slice(format!("<span id=\"more-{id}\"></span>").as_bytes());
            output.extend_from_slice(&parts[1]);
        } else {
            let link_text = match more_link_text {
                Some(text) => text,
                None => default_more_link_text(ctx, post)?,
            };
            if !empty(&link_text) {
                let permalink = get_permalink(ctx, post)?;
                let link = [
                    b" <a href=\"".as_slice(),
                    &permalink,
                    format!("#more-{id}\" class=\"more-link\">").as_bytes(),
                    &link_text,
                    b"</a>",
                ]
                .concat();
                let filtered = apply_filters(
                    ctx,
                    "the_content_more_link",
                    text(&link),
                    &[text(&link_text)],
                );
                take_error(ctx)?;
                output.extend(bytes(&filtered));
            }
            output = wprs_formatting::balance::force_balance_tags(&output)?;
        }
    }
    Ok(output)
}

/// get_the_content's default `$more_link_text`.
fn default_more_link_text<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let title_attr = the_title_attribute(ctx, post)?;
    let title_str = String::from_utf8_lossy(&title_attr);
    let aria_tpl = crate::i18n::translate(ctx, "Continue reading %s")?;
    let aria = crate::i18n::sprintf_str(&aria_tpl, &[&title_str]);
    let more = crate::i18n::translate(ctx, "(more&hellip;)")?;
    Ok([
        b"<span aria-label=\"".as_slice(),
        aria.as_bytes(),
        b"\">",
        more.as_bytes(),
        b"</span>",
    ]
    .concat())
}

/// post-template.php::the_title_attribute(['echo' => false, 'post' => $post]);
/// an empty title returns null, which sprintf prints as ''.
pub fn the_title_attribute<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let title = get_the_title(ctx, post)?;
    if title.is_empty() {
        return Ok(Vec::new());
    }
    esc_attr(ctx, &wprs_php::tags::strip_tags(&title))
}

/// blocks.php::has_block($block_name, $content) for a content string.
pub fn has_block(block_name: &[u8], content: &[u8]) -> bool {
    if !content.windows(8).any(|w| w == b"<!-- wp:") {
        return false;
    }
    let name = if block_name.contains(&b'/') {
        block_name.to_vec()
    } else {
        [b"core/".as_slice(), block_name].concat()
    };
    let contains = |name: &[u8]| {
        let needle = [b"<!-- wp:".as_slice(), name, b" "].concat();
        content
            .windows(needle.len())
            .any(|w| w == needle.as_slice())
    };
    if contains(&name) {
        return true;
    }
    // strip_core_block_namespace.
    match name.strip_prefix(b"core/") {
        Some(short) => contains(short),
        None => false,
    }
}

fn array_string(args: &PhpArray, name: &str) -> Result<Vec<u8>, FeedError> {
    match args.get(&Key::String(name.as_bytes().to_vec())) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Int(n)) => Ok(n.to_string().into_bytes()),
        Some(_) => unsupported("non-string wp_link_pages arguments"),
    }
}

/// post-template.php::wp_link_pages(array('echo' => 0)) for the global
/// `$post` (`post`).
pub fn wp_link_pages<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    wp_link_pages_with(ctx, post, &[])
}

/// wp_link_pages( $args ) with `echo` off; `overrides` are the caller's
/// arguments, merged over the defaults by wp_parse_args().
pub fn wp_link_pages_with<C: FeedContext>(
    ctx: &mut C,
    post: &Row,
    overrides: &[(&str, Value)],
) -> Result<Vec<u8>, FeedError> {
    let mut args = PhpArray::new();
    args.insert(Key::String(b"echo".to_vec()), Value::Int(0));
    // wp_parse_args($args, $defaults): array_merge keeps the defaults' order.
    let mut parsed = PhpArray::new();
    let pages_label = crate::i18n::translate(ctx, "Pages:")?;
    let next_page = crate::i18n::translate(ctx, "Next page")?;
    let prev_page = crate::i18n::translate(ctx, "Previous page")?;
    let before_default = format!("<p class=\"post-nav-links\">{pages_label}").into_bytes();
    for (name, value) in [
        ("before", text(&before_default)),
        ("after", text(b"</p>")),
        ("link_before", text(b"")),
        ("link_after", text(b"")),
        ("aria_current", text(b"page")),
        ("next_or_number", text(b"number")),
        ("separator", text(b" ")),
        ("nextpagelink", text(next_page.as_bytes())),
        ("previouspagelink", text(prev_page.as_bytes())),
        ("pagelink", text(b"%")),
        ("echo", Value::Int(0)),
    ] {
        parsed.insert(Key::String(name.as_bytes().to_vec()), value);
    }
    for (name, value) in overrides {
        parsed.insert(Key::String(name.as_bytes().to_vec()), value.clone());
    }
    let parsed = apply_filters(ctx, "wp_link_pages_args", Value::Array(parsed), &[]);
    take_error(ctx)?;
    let Value::Array(parsed) = parsed else {
        return unsupported("non-array wp_link_pages_args filter result");
    };
    let mut output = Vec::new();
    if let Some(globals) = postdata_globals(ctx)?
        && globals.multipage
    {
        let page = globals.page;
        let more = globals.more;
        let link_before = array_string(&parsed, "link_before")?;
        let link_after = array_string(&parsed, "link_after")?;
        let separator = array_string(&parsed, "separator")?;
        let next_or_number = parsed.get(&Key::String(b"next_or_number".to_vec()));
        if matches!(next_or_number, Some(Value::String(s)) if s == b"number") {
            output.extend(array_string(&parsed, "before")?);
            let pagelink = array_string(&parsed, "pagelink")?;
            for i in 1..=globals.numpages {
                let mut link = [
                    link_before.as_slice(),
                    &replace(&pagelink, b"%", i.to_string().as_bytes()),
                    &link_after,
                ]
                .concat();
                if i != page || !more && page == 1 {
                    link = [wp_link_page(ctx, post, i)?, link, b"</a>".to_vec()].concat();
                } else if i == page {
                    let aria = esc_attr(ctx, &array_string(&parsed, "aria_current")?)?;
                    link = [
                        b"<span class=\"post-page-numbers current\" aria-current=\"".as_slice(),
                        &aria,
                        b"\">",
                        &link,
                        b"</span>",
                    ]
                    .concat();
                }
                let link = apply_filters(ctx, "wp_link_pages_link", text(&link), &[Value::Int(i)]);
                take_error(ctx)?;
                if i == 1 {
                    output.push(b' ');
                } else {
                    output.extend_from_slice(&separator);
                }
                output.extend(bytes(&link));
            }
            output.extend(array_string(&parsed, "after")?);
        } else if more {
            output.extend(array_string(&parsed, "before")?);
            let prev = page - 1;
            if prev > 0 {
                let link = [
                    wp_link_page(ctx, post, prev)?,
                    link_before.clone(),
                    array_string(&parsed, "previouspagelink")?,
                    link_after.clone(),
                    b"</a>".to_vec(),
                ]
                .concat();
                let link =
                    apply_filters(ctx, "wp_link_pages_link", text(&link), &[Value::Int(prev)]);
                take_error(ctx)?;
                output.extend(bytes(&link));
            }
            let next = page + 1;
            if next <= globals.numpages {
                if prev != 0 {
                    output.extend_from_slice(&separator);
                }
                let link = [
                    wp_link_page(ctx, post, next)?,
                    link_before,
                    array_string(&parsed, "nextpagelink")?,
                    link_after,
                    b"</a>".to_vec(),
                ]
                .concat();
                let link =
                    apply_filters(ctx, "wp_link_pages_link", text(&link), &[Value::Int(next)]);
                take_error(ctx)?;
                output.extend(bytes(&link));
            }
            output.extend(array_string(&parsed, "after")?);
        }
    }
    let html = apply_filters(ctx, "wp_link_pages", text(&output), &[Value::Array(args)]);
    take_error(ctx)?;
    Ok(bytes(&html))
}

/// post-template.php::_wp_link_page for the global `$post` (`post`).
pub fn wp_link_page<C: FeedContext>(ctx: &mut C, post: &Row, i: i64) -> Result<Vec<u8>, FeedError> {
    let url = if i == 1 {
        get_permalink(ctx, post)?
    } else {
        let status = field(post, "post_status");
        let permalink = get_permalink(ctx, post)?;
        if option_bytes(ctx, "permalink_structure")?.is_empty()
            || status == b"draft"
            || status == b"pending"
        {
            match wprs_formatting::query_arg::add_query_arg(
                ctx,
                &[(b"page".to_vec(), Value::Int(i))],
                &permalink,
            ) {
                Ok(url) => url,
                Err(e) => return unsupported(e.to_string()),
            }
        } else {
            let front = option_bytes(ctx, "show_on_front")? == b"page"
                && Value::String(option_bytes(ctx, "page_on_front")?).to_int() == post_id(post);
            let tail = if front {
                let base = crate::permalinks::rewrite(ctx)?.pagination_base;
                format!("{base}/{i}").into_bytes()
            } else {
                i.to_string().into_bytes()
            };
            let tail = crate::permalinks::user_trailingslashit(ctx, tail, "single_paged")?;
            [crate::permalinks::trailingslashit(permalink), tail].concat()
        }
    };
    if main_postdata_query(ctx).is_preview {
        return unsupported("page links on previews");
    }
    let url = esc_url(ctx, &url)?;
    Ok([
        b"<a href=\"".as_slice(),
        &url,
        b"\" class=\"post-page-numbers\">",
    ]
    .concat())
}

fn take_error<C: FeedContext>(ctx: &mut C) -> Result<(), FeedError> {
    if let Some(error) = ctx.feed_state().error.take() {
        return Err(error);
    }
    if let Some(error) = ctx.render_state().error.take() {
        return Err(error.into());
    }
    Ok(())
}

fn hook_matches_exact<C: FeedContext>(ctx: &mut C, hook: &str, expected: &[(&str, i64)]) -> bool {
    let hooks = ctx.hooks();
    if hooks.callback_count(hook) != expected.len() {
        return false;
    }
    expected
        .iter()
        .all(|(id, prio)| hooks.has(hook, Some(id), Some(*prio)) == Value::Bool(true))
}

fn the_content_is_default<C: FeedContext>(ctx: &mut C) -> bool {
    const DEFAULT_THE_CONTENT: &[(&str, i64)] = &[
        ("apply_block_hooks_to_content_from_post_object", 8),
        ("WP_Embed::run_shortcode", 8),
        ("WP_Embed::autoembed", 8),
        ("do_blocks", 9),
        ("wptexturize", 10),
        ("wpautop", 10),
        ("shortcode_unautop", 10),
        ("prepend_attachment", 10),
        ("wp_replace_insecure_home_url", 10),
        ("capital_P_dangit", 11),
        ("do_shortcode", 11),
        ("wp_filter_content_tags", 12),
        ("convert_smilies", 20),
    ];
    !ctx.feed_state()
        .post
        .as_ref()
        .is_some_and(|p| post_field(p, "post_type") == Some(b"attachment"))
        && !ctx.hooks().observes_filter("all")
        && hook_matches_exact(ctx, "the_content", DEFAULT_THE_CONTENT)
}

fn the_excerpt_is_default<C: FeedContext>(ctx: &mut C) -> bool {
    const DEFAULT_THE_EXCERPT: &[(&str, i64)] = &[
        ("wptexturize", 10),
        ("convert_smilies", 10),
        ("convert_chars", 10),
        ("wpautop", 10),
        ("shortcode_unautop", 10),
        ("wp_replace_insecure_home_url", 10),
        ("wp_filter_content_tags", 12),
    ];
    !ctx.hooks().observes_filter("all")
        && hook_matches_exact(ctx, "the_excerpt", DEFAULT_THE_EXCERPT)
}

fn get_the_excerpt_is_default<C: FeedContext>(ctx: &mut C) -> bool {
    const DEFAULT_GET_THE_EXCERPT: &[(&str, i64)] = &[("wp_trim_excerpt", 10)];
    !ctx.hooks().observes_filter("all")
        && hook_matches_exact(ctx, "get_the_excerpt", DEFAULT_GET_THE_EXCERPT)
}

fn the_content_default_fast<C: FeedContext>(
    ctx: &mut C,
    content: Vec<u8>,
    run_blocks_and_tags: bool,
) -> Result<Vec<u8>, FeedError> {
    ctx.feed_state().doing_the_content += 1;
    ctx.hooks().push_current("the_content");
    let result = (|| -> Result<Vec<u8>, FeedError> {
        let Some(post) = current_post(ctx) else {
            return unsupported("block hooks without a post");
        };
        let mut out = apply_block_hooks_from_post(ctx, content, &post)?;
        out = run_shortcode(ctx, out)?;
        out = autoembed(ctx, &out)?;
        let skip_wpautop = if run_blocks_and_tags {
            let (rendered, has_blocks) = wprs_blocks::render::do_blocks(ctx, &out)?;
            out = rendered;
            if has_blocks {
                ctx.feed_state().wpautop_after_unautop = true;
            }
            has_blocks
        } else {
            false
        };
        out = texturize::wptexturize(ctx, &out)?;
        if skip_wpautop {
            out = autop::shortcode_unautop(ctx, &out)?;
        } else if ctx.feed_state().wpautop_after_unautop {
            out = autop::shortcode_unautop(ctx, &out)?;
            out = autop::wpautop(&out, true)?;
        } else {
            out = autop::wpautop(&out, true)?;
            out = autop::shortcode_unautop(ctx, &out)?;
        }
        if ctx
            .feed_state()
            .post
            .as_ref()
            .is_some_and(|p| post_field(p, "post_type") == Some(b"attachment"))
        {
            return unsupported("attachment content");
        }
        out = replace_insecure_home_url(ctx, out)?;
        out = autop::capital_p_dangit_content(&out);
        let mut state = std::mem::take(&mut ctx.feed_state().shortcodes);
        let sc_res = shortcodes::do_shortcode_with_state(ctx, &out, false, &mut state);
        ctx.feed_state().shortcodes = state;
        out = sc_res?;
        if run_blocks_and_tags {
            out = crate::media::wp_filter_content_tags(ctx, &out, Some(b"the_content"))?;
        }
        out = smilies::convert_smilies(ctx, &out)?;
        Ok(out)
    })();
    ctx.hooks().pop_current();
    ctx.feed_state().doing_the_content -= 1;
    result
}

fn trim_excerpt_direct<C: FeedContext>(
    ctx: &mut C,
    raw: &[u8],
    passed: Option<&Row>,
) -> Result<Vec<u8>, FeedError> {
    let out = if raw
        .iter()
        .all(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b))
    {
        let owned;
        let post: &Row = match passed {
            Some(p) => p,
            None => {
                let Some(p) = current_post(ctx) else {
                    return unsupported("excerpts outside the loop");
                };
                owned = p;
                &owned
            }
        };
        let mut content = get_the_content_with(ctx, Some(b""), false, post, true)?;
        content = shortcodes::strip_shortcodes(ctx, &content)?;
        content = excerpt_remove_blocks(ctx, &content)?;
        if wprs_php::contains_bytes(&content, b"data-fn=") {
            content = pcre::preg_replace(
                b"_<sup data-fn=\"[^\"]+\" class=\"[^\"]+\">\\s*<a href=\"[^\"]+\" id=\"[^\"]+\">\\d+</a>\\s*</sup>_",
                b"",
                &content,
                None,
            )?
            .0;
        }
        let filtered = the_content_default_fast(ctx, content, false)?;
        let text_value = replace(&filtered, b"]]>", b"]]&gt;");
        let length = if !ctx.hooks().observes_filter("excerpt_length") {
            ctx.hooks().record_unobserved_filter("excerpt_length");
            55
        } else {
            apply_filters(ctx, "excerpt_length", Value::Int(55), &[]).to_int()
        };
        let more = if !ctx.hooks().observes_filter("excerpt_more") {
            ctx.hooks().record_unobserved_filter("excerpt_more");
            b" [&hellip;]".to_vec()
        } else {
            bytes(&apply_filters(
                ctx,
                "excerpt_more",
                text(b" [&hellip;]"),
                &[],
            ))
        };
        chars::wp_trim_words(ctx, &text_value, length, Some(&more))?
    } else {
        raw.to_vec()
    };
    if !ctx.hooks().observes_filter("wp_trim_excerpt") {
        ctx.hooks().record_unobserved_filter("wp_trim_excerpt");
        return Ok(out);
    }
    Ok(bytes(&apply_filters(
        ctx,
        "wp_trim_excerpt",
        text(&out),
        &[text(raw)],
    )))
}

/// apply_filters('the_content', $content).
pub fn the_content<C: FeedContext>(ctx: &mut C, content: &[u8]) -> Result<Vec<u8>, FeedError> {
    if the_content_is_default(ctx) {
        return the_content_default_fast(ctx, content.to_vec(), true);
    }
    let out = apply_filters(ctx, "the_content", text(content), &[]);
    take_error(ctx)?;
    Ok(bytes(&out))
}

/// blocks.php::_wp_apply_block_content_filters; `context` is passed to
/// wp_filter_content_tags (e.g. `template_part_header`).
pub fn apply_block_content_filters<C: FeedContext>(
    ctx: &mut C,
    content: &[u8],
    context: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let content = autop::shortcode_unautop(ctx, content)?;
    let content = bytes(&do_shortcode_cb(ctx, &[text(&content)])?);
    let (content, _) = wprs_blocks::render::do_blocks(ctx, &content)?;
    let content = texturize::wptexturize(ctx, &content)?;
    let content = smilies::convert_smilies(ctx, &content)?;
    let content = crate::media::wp_filter_content_tags(ctx, &content, Some(context))?;
    Ok(bytes(&autoembed_cb(ctx, &[text(&content)])?))
}

/// feed.php::get_the_content_feed.
pub fn get_the_content_feed<C: FeedContext>(
    ctx: &mut C,
    post: &Row,
    feed_type: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let content = get_the_content(ctx, post)?;
    let content = the_content(ctx, &content)?;
    let content = replace(&content, b"]]>", b"]]&gt;");
    let out = apply_filters(ctx, "the_content_feed", text(&content), &[text(feed_type)]);
    take_error(ctx)?;
    Ok(bytes(&out))
}

/// post-template.php::get_the_excerpt (with the wp_trim_excerpt default).
pub fn get_the_excerpt<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    if post_password_required(ctx, post) {
        return Ok(crate::i18n::translate(
            ctx,
            "There is no excerpt because this is a protected post.",
        )?
        .into_bytes());
    }
    if post_field(post, "post_type") != Some(b"attachment")
        && get_the_excerpt_is_default(ctx)
        && the_content_is_default(ctx)
    {
        let raw = post_field(post, "post_excerpt").unwrap_or_default();
        return trim_excerpt_direct(ctx, raw, Some(post));
    }
    let out = apply_filters(
        ctx,
        "get_the_excerpt",
        text(&field(post, "post_excerpt")),
        &[post_value(post)],
    );
    take_error(ctx)?;
    Ok(bytes(&out))
}

/// feed.php::the_excerpt_rss output.
pub fn the_excerpt_rss<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let excerpt = get_the_excerpt(ctx, post)?;
    let out = apply_filters(ctx, "the_excerpt_rss", text(&excerpt), &[]);
    take_error(ctx)?;
    Ok(bytes(&out))
}

/// post-template.php::get_the_title then feed.php's the_title_rss filter.
pub fn get_the_title_rss<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let title = get_the_title(ctx, post)?;
    let out = apply_filters(ctx, "the_title_rss", text(&title), &[]);
    take_error(ctx)?;
    Ok(bytes(&out))
}

/// apply_filters('comment_text', $text, $comment, array()).
pub fn comment_text<C: FeedContext>(
    ctx: &mut C,
    text_value: &[u8],
    comment: Value,
) -> Result<Vec<u8>, FeedError> {
    let out = apply_filters(
        ctx,
        "comment_text",
        text(text_value),
        &[comment, Value::Array(PhpArray::new())],
    );
    take_error(ctx)?;
    Ok(bytes(&out))
}

/// apply_filters('the_excerpt', $excerpt) with the default-filters.php callbacks.
pub fn the_excerpt<C: FeedContext>(ctx: &mut C, excerpt: &[u8]) -> Result<Vec<u8>, FeedError> {
    if the_excerpt_is_default(ctx) {
        let out = texturize::wptexturize(ctx, excerpt)?;
        let out = smilies::convert_smilies(ctx, &out)?;
        let out = chars::convert_chars(&out)?;
        let out = autop::wpautop(&out, true)?;
        let out = autop::shortcode_unautop(ctx, &out)?;
        let out = replace_insecure_home_url(ctx, out)?;
        return crate::media::wp_filter_content_tags(ctx, &out, Some(b"the_excerpt"));
    }
    let out = apply_filters(ctx, "the_excerpt", text(excerpt), &[]);
    take_error(ctx)?;
    Ok(bytes(&out))
}

/// apply_filters('get_the_excerpt', $post->post_excerpt, $post) without the
/// password check that get_the_excerpt() performs (REST checks separately).
pub fn filter_raw_excerpt<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    if post_field(post, "post_type") != Some(b"attachment")
        && get_the_excerpt_is_default(ctx)
        && the_content_is_default(ctx)
    {
        let raw = post_field(post, "post_excerpt").unwrap_or_default();
        return trim_excerpt_direct(ctx, raw, Some(post));
    }
    let out = apply_filters(
        ctx,
        "get_the_excerpt",
        text(&field(post, "post_excerpt")),
        &[post_value(post)],
    );
    take_error(ctx)?;
    Ok(bytes(&out))
}

/// post-template.php::get_the_title for a post row.
pub fn get_the_title<C: FeedContext>(ctx: &mut C, post: &Row) -> Result<Vec<u8>, FeedError> {
    let mut title = field(post, "post_title");
    // The protected/private prefixes are added outside the admin only.
    if !ctx.is_admin() {
        if !field(post, "post_password").is_empty() {
            let default_fmt = crate::i18n::translate(ctx, "Protected: %s")?;
            let format = bytes(&apply_filters(
                ctx,
                "protected_title_format",
                text(default_fmt.as_bytes()),
                &[post_value(post)],
            ));
            title = sprintf_s(&format, &title)?;
        } else if field(post, "post_status") == b"private" {
            let default_fmt = crate::i18n::translate(ctx, "Private: %s")?;
            let format = bytes(&apply_filters(
                ctx,
                "private_title_format",
                text(default_fmt.as_bytes()),
                &[post_value(post)],
            ));
            title = sprintf_s(&format, &title)?;
        }
    }
    let title = apply_filters(ctx, "the_title", text(&title), &[Value::Int(post_id(post))]);
    take_error(ctx)?;
    Ok(bytes(&title))
}

/// sprintf with a single `%s` (the title formats).
fn sprintf_s(format: &[u8], value: &[u8]) -> Result<Vec<u8>, FeedError> {
    let parts: Vec<&[u8]> = format.split(|c| *c == b'%').collect();
    if format.windows(2).filter(|w| w[0] == b'%').count() != 1
        || !format.windows(2).any(|w| w == b"%s")
    {
        return unsupported("title formats other than a single %s");
    }
    let at = format.windows(2).position(|w| w == b"%s").expect("checked");
    let _ = parts;
    Ok([&format[..at], value, &format[at + 2..]].concat())
}

pub fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return text.to_vec();
    }
    let Some(first) = wprs_php::find_bytes(text, from) else {
        return text.to_vec();
    };
    let mut out = Vec::with_capacity(text.len());
    out.extend_from_slice(&text[..first]);
    out.extend_from_slice(to);
    let mut i = first + from.len();
    while let Some(off) = wprs_php::find_bytes(&text[i..], from) {
        out.extend_from_slice(&text[i..i + off]);
        out.extend_from_slice(to);
        i += off + from.len();
    }
    out.extend_from_slice(&text[i..]);
    out
}

type Filter<C> = fn(&mut C, &[Value]) -> Result<Value, FeedError>;
fn callback<C: FeedContext + 'static>(f: Filter<C>, args: i64) -> Callback<C> {
    Callback {
        accepted_args: args,
        function: Arc::new(move |ctx: &mut C, values| match f(ctx, values) {
            Ok(value) => value,
            Err(error) => {
                ctx.feed_state().error.get_or_insert(error);
                values.first().cloned().unwrap_or(Value::Null)
            }
        }),
    }
}
fn add<C: FeedContext + 'static>(
    registry: &mut Registry<C>,
    hook: &str,
    id: &str,
    priority: i64,
    args: i64,
    f: Filter<C>,
) {
    registry.add(hook, id, priority, callback(f, args));
}
fn arg(a: &[Value]) -> Vec<u8> {
    a.first().map(bytes).unwrap_or_default()
}

fn wptexturize_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&texturize::wptexturize(ctx, &arg(a))?))
}
fn wpautop_cb<C: FeedContext>(_: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&autop::wpautop(&arg(a), true)?))
}
fn convert_chars_cb<C: FeedContext>(_: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&chars::convert_chars(&arg(a))?))
}
fn ent2ncr_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&chars::ent2ncr(ctx, &arg(a))))
}
fn capital_p_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&autop::capital_p_dangit(ctx, &arg(a))))
}
fn esc_html_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    match wprs_formatting::escaping::esc_html(ctx, &arg(a)) {
        Ok(v) => Ok(v),
        Err(e) => unsupported(e.to_string()),
    }
}
fn strip_tags_cb<C: FeedContext>(_: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&wprs_php::tags::strip_tags(&arg(a))))
}
fn trim_cb<C: FeedContext>(_: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    let s = arg(a);
    let strip = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = s.iter().position(|c| !strip(c)).unwrap_or(s.len());
    let end = s.iter().rposition(|c| !strip(c)).map_or(start, |i| i + 1);
    Ok(text(&s[start..end]))
}

/// The registered shortcode names present in `content` (do_shortcode's check).
/// Whether `content` names a registered shortcode (do_shortcode's check).
pub fn has_registered_shortcodes<C: FeedContext>(
    ctx: &mut C,
    content: &[u8],
) -> Result<bool, FeedError> {
    registered_shortcodes_in(ctx, content, None)
}

fn registered_shortcodes_in<C: FeedContext>(
    ctx: &mut C,
    content: &[u8],
    only: Option<&[u8]>,
) -> Result<bool, FeedError> {
    let candidates = shortcodes::scan_shortcode_candidates(content);
    if candidates.is_empty() {
        return Ok(false);
    }
    match only {
        Some(tag) => Ok(candidates.contains(&tag)),
        None => Ok(candidates
            .iter()
            .any(|c| wprs_formatting::texturize::TexturizeContext::has_shortcode_tag(ctx, c))),
    }
}

/// blocks.php::apply_block_hooks_to_content_from_post_object with no hooked
/// blocks: the content is wrapped, re-serialized and unwrapped.
fn block_hooks_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    let content = arg(a);
    let Some(post) = current_post(ctx) else {
        return unsupported("block hooks without a post");
    };
    Ok(text(&apply_block_hooks_from_post(ctx, content, &post)?))
}

const BLOCK_HOOKS_CACHE_SHARDS: usize = 16;
const BLOCK_HOOKS_CACHE_MAX_PER_SHARD: usize = 32;
const BLOCK_HOOKS_CACHE_MAX_BYTES: usize = 256 * 1024;

struct CachedBlockHooks {
    hash: u64,
    wrapper: &'static [u8],
    input: Box<[u8]>,
    output: Box<[u8]>,
}

#[derive(Default)]
struct BlockHooksShard {
    entries: Vec<CachedBlockHooks>,
    next_evict: usize,
}

fn block_hooks_cache() -> &'static [std::sync::RwLock<BlockHooksShard>; BLOCK_HOOKS_CACHE_SHARDS] {
    static CACHE: std::sync::OnceLock<
        [std::sync::RwLock<BlockHooksShard>; BLOCK_HOOKS_CACHE_SHARDS],
    > = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| std::array::from_fn(|_| std::sync::RwLock::new(BlockHooksShard::default())))
}

fn fnv1a_block_hooks(wrapper: &[u8], bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in wrapper {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h ^= 0xff;
    h = h.wrapping_mul(0x100000001b3);
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// apply_block_hooks_to_content_from_post_object( $content, $post ) with no
/// hooked blocks.
pub fn apply_block_hooks_from_post<C: FeedContext>(
    ctx: &mut C,
    content: Vec<u8>,
    post: &Row,
) -> Result<Vec<u8>, FeedError> {
    if ctx.hooks().has("hooked_block_types", None, None).to_bool() {
        return unsupported("hooked block types");
    }
    let id = post_id(post);
    let meta = wprs_query::cache::get_meta_single(
        ctx,
        wprs_query::cache::MetaGroup::Post,
        id,
        b"_wp_ignored_hooked_blocks",
    )?;
    if meta.is_some_and(|m| !m.is_empty()) {
        return unsupported("ignored hooked blocks metadata");
    }
    let wrapper: &'static [u8] = match post_field(post, "post_type").unwrap_or_default() {
        b"wp_navigation" => b"core/navigation",
        b"wp_block" => b"core/block",
        _ => b"core/post-content",
    };
    let can_cache = content.len() <= BLOCK_HOOKS_CACHE_MAX_BYTES
        && !wprs_php::contains_bytes(&content, b"template-part")
        && !ctx.hooks().observes_filter("block_parser_class");
    let cache_hash = if can_cache {
        ctx.hooks().record_unobserved_filter("block_parser_class");
        let h = fnv1a_block_hooks(wrapper, &content);
        let shard = &block_hooks_cache()[(h as usize) & (BLOCK_HOOKS_CACHE_SHARDS - 1)];
        if let Ok(guard) = shard.read()
            && let Some(entry) = guard.entries.iter().find(|e| {
                e.hash == h && e.wrapper == wrapper && e.input.as_ref() == content.as_slice()
            })
        {
            return Ok(entry.output.to_vec());
        }
        Some(h)
    } else {
        None
    };
    let classic = !wprs_blocks::render::has_blocks(&content);
    let wrapped_classic = if classic {
        Some(
            wprs_blocks::serialize::comment_delimited(
                Some(b"core/freeform"),
                &PhpArray::new(),
                &content,
            )
            .map_err(|e| FeedError::Unsupported(e.to_string()))?,
        )
    } else {
        None
    };
    let inner = wrapped_classic.clone().unwrap_or_else(|| content.clone());
    let wrapped =
        wprs_blocks::serialize::comment_delimited(Some(wrapper), &PhpArray::new(), &inner)
            .map_err(|e| FeedError::Unsupported(e.to_string()))?;
    let mut blocks: Vec<Block> = if cache_hash.is_some() {
        wprs_blocks::Parser::new(&wrapped).parse()
    } else {
        wprs_blocks::parse_blocks(ctx, &wrapped).map_err(|e| FeedError::Unsupported(e.into()))?
    };
    if blocks_contain(&blocks, b"core/template-part") {
        // _inject_theme_attribute_in_template_part_block as the
        // traverse_and_serialize_blocks() before-visitor: get_stylesheet().
        let stylesheet = option_bytes(ctx, "stylesheet")?;
        let stylesheet = bytes(&apply_filters(ctx, "stylesheet", text(&stylesheet), &[]));
        take_error(ctx)?;
        inject_template_part_theme(&mut blocks, &stylesheet)?;
    }
    let serialized = wprs_blocks::serialize::blocks(&blocks)
        .map_err(|e| FeedError::Unsupported(e.to_string()))?;
    // remove_serialized_parent_block
    let start = serialized
        .windows(3)
        .position(|w| w == b"-->")
        .map_or(0, |p| p + 3);
    let end = serialized
        .windows(4)
        .rposition(|w| w == b"<!--")
        .unwrap_or(serialized.len());
    let mut out = serialized[start..end.max(start)].to_vec();
    if let Some(classic_wrapped) = wrapped_classic {
        out = replace(&out, &classic_wrapped, &content);
    }
    if let Some(h) = cache_hash {
        let shard = &block_hooks_cache()[(h as usize) & (BLOCK_HOOKS_CACHE_SHARDS - 1)];
        if let Ok(mut guard) = shard.write()
            && !guard.entries.iter().any(|e| {
                e.hash == h && e.wrapper == wrapper && e.input.as_ref() == content.as_slice()
            })
        {
            let item = CachedBlockHooks {
                hash: h,
                wrapper,
                input: content.into_boxed_slice(),
                output: out.clone().into_boxed_slice(),
            };
            if guard.entries.len() < BLOCK_HOOKS_CACHE_MAX_PER_SHARD {
                guard.entries.push(item);
            } else {
                let idx = guard.next_evict % BLOCK_HOOKS_CACHE_MAX_PER_SHARD;
                guard.entries[idx] = item;
                guard.next_evict = guard.next_evict.wrapping_add(1);
            }
        }
    }
    Ok(out)
}
fn blocks_contain(blocks: &[Block], name: &[u8]) -> bool {
    blocks
        .iter()
        .any(|b| b.name.as_deref() == Some(name) || blocks_contain(&b.inner_blocks, name))
}

/// _inject_theme_attribute_in_template_part_block over every block.
fn inject_template_part_theme(blocks: &mut [Block], stylesheet: &[u8]) -> Result<(), FeedError> {
    for block in blocks {
        if block.name.as_deref() == Some(b"core/template-part") {
            match &mut block.attrs {
                Value::Array(attrs) => {
                    let key = wprs_php::Key::from_bytes(b"theme".to_vec());
                    // isset(): a null theme counts as unset.
                    if attrs.get(&key).is_none_or(|v| matches!(v, Value::Null)) {
                        attrs.insert(key, text(stylesheet));
                    }
                }
                _ => return unsupported("template-part blocks without an attrs array"),
            }
        }
        inject_template_part_theme(&mut block.inner_blocks, stylesheet)?;
    }
    Ok(())
}

fn run_shortcode_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&run_shortcode(ctx, arg(a))?))
}
/// WP_Embed::run_shortcode: only [embed] is registered while it runs.
pub fn run_shortcode<C: FeedContext>(ctx: &mut C, content: Vec<u8>) -> Result<Vec<u8>, FeedError> {
    if !registered_shortcodes_in(ctx, &content, Some(b"embed"))? {
        return Ok(content);
    }
    // do_shortcode( $content, true ): shortcodes inside HTML tags stay.
    if pcre::preg_match(b"#<[^>]*\\[embed#i", &content)?.is_some() {
        return unsupported("[embed] inside HTML tags");
    }
    for hook in ["pre_do_shortcode_tag", "do_shortcode_tag"] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return unsupported(format!("{hook} callbacks"));
        }
    }
    let pattern = shortcodes::get_shortcode_regex(&[b"embed".to_vec()]);
    let mut matches: Vec<Vec<Option<Vec<u8>>>> = Vec::new();
    pcre::preg_replace_callback(&pattern, &content, None, |subject, g, _| {
        matches.push(
            (0..7)
                .map(|i| {
                    g.get(i)
                        .copied()
                        .flatten()
                        .map(|(a, b)| subject[a..b].to_vec())
                })
                .collect(),
        );
    })?;
    let mut rendered = Vec::new();
    for m in &matches {
        let part = |i: usize| m[i].clone().unwrap_or_default();
        // An escaped [[embed]] stays, without its outer brackets.
        if part(1) == b"[" && part(6) == b"]" {
            let whole = part(0);
            rendered.push(whole[1..whole.len() - 1].to_vec());
            continue;
        }
        let attr = shortcodes::shortcode_parse_atts(&part(3))?;
        let output = embed_shortcode(ctx, &attr, m[5].as_deref().unwrap_or_default())?;
        rendered.push([part(1), output, part(6)].concat());
    }
    let mut next = rendered.into_iter();
    let (content, _) = pcre::preg_replace_callback(&pattern, &content, None, |_, _, out| {
        out.extend(next.next().unwrap_or_default());
    })?;
    Ok(shortcodes::unescape_invalid_shortcodes(&content))
}

/// WP_Embed::shortcode( $attr, $url ) for [embed] (linkifunknown on).
fn embed_shortcode<C: FeedContext>(
    ctx: &mut C,
    rawattr: &PhpArray,
    url: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let key = |name: &str| Key::from_bytes(name.as_bytes().to_vec());
    ctx.feed_state().embed_last_attr = rawattr.clone();
    let mut url = url.to_vec();
    if url.is_empty()
        && let Some(src) = rawattr.get(&key("src")).filter(|v| v.to_bool())
    {
        url = bytes(src);
    }
    if url.is_empty() {
        return Ok(Vec::new());
    }
    // wp_parse_args( $attr, wp_embed_defaults( $url ) ).
    let (default_width, default_height) = embed_defaults(ctx)?;
    let mut attr = PhpArray::new();
    attr.insert(key("width"), Value::Int(default_width));
    attr.insert(key("height"), Value::Int(default_height));
    for (k, v) in rawattr.iter() {
        attr.insert(k.clone(), v.clone());
    }
    ctx.feed_state().embed_last_attr = attr.clone();
    let dimension = |name: &str| {
        rawattr
            .get(&key(name))
            .filter(|v| v.to_bool())
            .map(Value::to_int)
    };
    let width = dimension("width").unwrap_or(default_width);
    let height = dimension("height").unwrap_or(default_height);
    let video_dimensions = match (dimension("width"), dimension("height")) {
        (Some(w), Some(h)) => format!("width=\"{w}\" height=\"{h}\" "),
        _ => String::new(),
    };
    let serialized = wprs_php::storage::php_serialize(&Value::Array(attr.clone()))
        .map_err(|e| FeedError::Unsupported(e.to_string()))?;
    embed_url_with(
        ctx,
        &url,
        &video_dimensions,
        &serialized,
        &attr,
        width,
        height,
        true,
    )
}
fn autoembed_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&autoembed(ctx, &arg(a))?))
}
/// WP_Embed::autoembed: URLs on their own line or in their own paragraph go
/// through WP_Embed::shortcode() (autoembed_callback, linkifunknown off).
pub fn autoembed<C: FeedContext>(ctx: &mut C, content: &[u8]) -> Result<Vec<u8>, FeedError> {
    let mut content = autop::replace_in_html_tags(content, b"\n", b"<!-- wp-line-break -->")?;
    if pcre::preg_match(b"#(^|\\s|>)https?://#i", &content)?.is_some() {
        for pattern in [
            b"|^(\\s*)(https?://[^\\s<>\"]+)(\\s*)$|im".as_slice(),
            b"|(<p(?: [^>]*)?>\\s*)(https?://[^\\s<>\"]+)(\\s*<\\/p>)|i".as_slice(),
        ] {
            let mut urls = Vec::new();
            pcre::preg_replace_callback(pattern, &content, None, |subject, g, _| {
                let part = |i: usize| {
                    g.get(i)
                        .copied()
                        .flatten()
                        .map_or(&b""[..], |(a, b)| &subject[a..b])
                };
                urls.push(part(2).to_vec());
            })?;
            let mut embedded = Vec::new();
            for url in urls {
                embedded.push(embed_url(ctx, &url)?);
            }
            let mut next = embedded.into_iter();
            content = pcre::preg_replace_callback(pattern, &content, None, |subject, g, out| {
                let part = |i: usize| {
                    g.get(i)
                        .copied()
                        .flatten()
                        .map_or(&b""[..], |(a, b)| &subject[a..b])
                };
                out.extend_from_slice(part(1));
                out.extend(next.next().unwrap_or_default());
                out.extend_from_slice(part(3));
            })?
            .0;
        }
    }
    Ok(replace(&content, b"<!-- wp-line-break -->", b"\n"))
}

/// wp_embed_defaults( $url ): `$content_width` or 500 wide, one and a half
/// times as tall up to 1000.
fn embed_defaults<C: FeedContext>(ctx: &mut C) -> Result<(i64, i64), FeedError> {
    if ctx.hooks().has("embed_defaults", None, None).to_bool() {
        return unsupported("embed_defaults filters");
    }
    let width = match ctx.feed_state().content_width {
        Some(width) if width != 0 => width,
        _ => 500,
    };
    let height = ((width as f64 * 1.5).ceil() as i64).min(1000);
    Ok((width, height))
}

/// WP_Embed::shortcode( array(), $url ) for an auto-embedded URL: the
/// internal handlers (wp_embed_handler_audio/video, which return a shortcode
/// for do_shortcode() to render); YouTube embed URLs and oEmbed providers
/// refuse.
fn embed_url<C: FeedContext>(ctx: &mut C, url: &[u8]) -> Result<Vec<u8>, FeedError> {
    let (width, height) = embed_defaults(ctx)?;
    let key = |name: &str| Key::from_bytes(name.as_bytes().to_vec());
    let mut attr = PhpArray::new();
    attr.insert(key("width"), Value::Int(width));
    attr.insert(key("height"), Value::Int(height));
    let serialized = format!("a:2:{{s:5:\"width\";i:{width};s:6:\"height\";i:{height};}}");
    embed_url_with(
        ctx,
        url,
        "",
        serialized.as_bytes(),
        &attr,
        width,
        height,
        false,
    )
}

/// WP_Embed::shortcode() from the handlers on: `video_dimensions` is the
/// wp_embed_handler_video dimensions, `serialized` the serialized $attr of
/// the cache key, `linkify` $this->linkifunknown.
#[allow(clippy::too_many_arguments)]
fn embed_url_with<C: FeedContext>(
    ctx: &mut C,
    url: &[u8],
    video_dimensions: &str,
    serialized: &[u8],
    attr: &PhpArray,
    width: i64,
    height: i64,
    linkify: bool,
) -> Result<Vec<u8>, FeedError> {
    for hook in [
        "embed_handler_html",
        "wp_embed_handler_audio",
        "wp_embed_handler_video",
        "wp_audio_embed_handler",
        "wp_video_embed_handler",
        "wp_audio_extensions",
        "wp_video_extensions",
        "embed_defaults",
    ] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return unsupported(format!("{hook} callbacks"));
        }
    }
    let url = replace(url, b"&amp;", b"&");
    // Handlers by priority: youtube_embed_url (10), then audio and video
    // (9999).
    if pcre::preg_match(
        b"#https?://(www\\.)?youtube\\.com/(?:v|embed)/([^/]+)#i",
        &url,
    )?
    .is_some()
    {
        return unsupported("YouTube embed URLs");
    }
    if pcre::preg_match(b"#^https?://.+?\\.(mp3|ogg|flac|m4a|wav)$#i", &url)?.is_some() {
        let src = esc_url(ctx, &url)?;
        return Ok([b"[audio src=\"".as_slice(), &src, b"\" /]"].concat());
    }
    if pcre::preg_match(b"#^https?://.+?\\.(mp4|m4v|webm|ogv|flv)$#i", &url)?.is_some() {
        let src = esc_url(ctx, &url)?;
        return Ok([
            b"[video ".as_slice(),
            video_dimensions.as_bytes(),
            b" src=\"",
            &src,
            b"\" /]",
        ]
        .concat());
    }
    oembed_lookup(ctx, &url, serialized, attr, width, height, linkify)
}

fn maybe_make_link<C: FeedContext>(
    ctx: &mut C,
    url: &[u8],
    linkify: bool,
) -> Result<Vec<u8>, FeedError> {
    if ctx.feed_state().embed_return_false_on_fail {
        return Ok(Vec::new());
    }
    let output = if !linkify {
        url.to_vec()
    } else {
        let href = esc_url(ctx, url)?;
        let label = match wprs_formatting::escaping::esc_html(ctx, url) {
            Ok(v) => bytes(&v),
            Err(e) => return unsupported(e.to_string()),
        };
        [b"<a href=\"".as_slice(), &href, b"\">", &label, b"</a>"].concat()
    };
    let filtered = apply_filters(
        ctx,
        "embed_maybe_make_link",
        Value::String(output.clone()),
        &[Value::String(url.to_vec())],
    );
    Ok(match filtered {
        Value::String(s) => s,
        _ => output,
    })
}

fn filter_embed_oembed_html<C: FeedContext>(
    ctx: &mut C,
    html: Vec<u8>,
    url: &[u8],
    attr: &PhpArray,
    post_id: i64,
) -> Result<Vec<u8>, FeedError> {
    let post_id_val = if post_id != 0 {
        Value::Int(post_id)
    } else {
        Value::Null
    };
    let filtered = apply_filters(
        ctx,
        "embed_oembed_html",
        Value::String(html.clone()),
        &[
            Value::String(url.to_vec()),
            Value::Array(attr.clone()),
            post_id_val,
        ],
    );
    let out = match filtered {
        Value::String(s) => s,
        _ => html,
    };
    if pcre::preg_match(b"#<blockquote\\s[^>]*?wp-embedded-content#", &out)
        .ok()
        .flatten()
        .is_some()
    {
        let _ = ctx.enqueue_wp_embed();
    }
    maybe_enqueue_oembed_host_js(ctx, out)
}

fn parse_gmt_timestamp(gmt: &[u8]) -> Option<i64> {
    let s = std::str::from_utf8(gmt).ok()?;
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .ok()
        .map(|dt| dt.and_utc().timestamp())
}

/// The rest of WP_Embed::shortcode() for a URL no internal handler takes:
/// checks postmeta (`post_id != 0`) or `oembed_cache` posts (`post_id == 0`),
/// respects `oembed_ttl` and `embed_bypass_cache` (`usecache`), calls
/// `wp_oembed_get()`, and caches results or `{{unknown}}`.
fn oembed_lookup<C: FeedContext>(
    ctx: &mut C,
    url: &[u8],
    serialized: &[u8],
    attr: &PhpArray,
    width: i64,
    height: i64,
    linkify: bool,
) -> Result<Vec<u8>, FeedError> {
    let post_id = ctx
        .feed_state()
        .post
        .as_ref()
        .map_or(0, |p| Value::String(field(p, "ID")).to_int());
    let suffix = wprs_php::functions::md5_hex(&[url, serialized].concat());
    let cachekey = format!("_oembed_{suffix}");
    let cachekey_time = format!("_oembed_time_{suffix}");

    let ttl_val = apply_filters(
        ctx,
        "oembed_ttl",
        Value::Int(86400),
        &[
            Value::String(url.to_vec()),
            Value::Array(attr.clone()),
            if post_id != 0 {
                Value::Int(post_id)
            } else {
                Value::Null
            },
        ],
    );
    let ttl = ttl_val.to_int();
    let now = ctx.query_time()?;

    let mut cache = Vec::new();
    let mut cache_time = 0_i64;
    let mut cached_post_id = None;

    if post_id != 0 {
        cache = wprs_query::cache::get_meta_single(
            ctx,
            wprs_query::cache::MetaGroup::Post,
            post_id,
            cachekey.as_bytes(),
        )?
        .unwrap_or_default();
        cache_time = wprs_query::cache::get_meta_single(
            ctx,
            wprs_query::cache::MetaGroup::Post,
            post_id,
            cachekey_time.as_bytes(),
        )?
        .map(|b| Value::String(b).to_int())
        .unwrap_or(0);
    } else {
        let posts_table = format!("{}posts", ctx.table_prefix());
        let rows = ctx.query_rows(&format!(
            "SELECT ID, post_content, post_modified_gmt FROM {posts_table} WHERE post_type = 'oembed_cache' AND post_status = 'publish' AND post_name = '{suffix}' LIMIT 1"
        ))?;
        if let Some(row) = rows.first() {
            let cid = Value::String(field(row, "ID")).to_int();
            if cid > 0 {
                cached_post_id = Some(cid);
                cache = field(row, "post_content");
                cache_time = parse_gmt_timestamp(&field(row, "post_modified_gmt")).unwrap_or(0);
            }
        }
    }

    let cached_recently = (now - cache_time) < ttl;
    if !ctx.feed_state().embed_bypass_cache || cached_recently {
        if cache == b"{{unknown}}" {
            return maybe_make_link(ctx, url, linkify);
        }
        if !cache.is_empty() && cache != b"0" {
            return filter_embed_oembed_html(ctx, cache, url, attr, post_id);
        }
    }

    let discover = apply_filters(ctx, "embed_oembed_discover", Value::Bool(true), &[]).to_bool();
    let url_str = String::from_utf8_lossy(url);
    let html = ctx.oembed_get(&url_str, width, height, discover)?;

    if let Some(h) = html {
        if post_id != 0 {
            ctx.update_post_meta(post_id, &cachekey, &h)?;
            ctx.update_post_meta(post_id, &cachekey_time, now.to_string().as_bytes())?;
        } else {
            ctx.upsert_oembed_cache_post(cached_post_id, &suffix, &h)?;
        }
        return filter_embed_oembed_html(ctx, h, url, attr, post_id);
    }

    if cache.is_empty() || cache == b"0" {
        if post_id != 0 {
            ctx.update_post_meta(post_id, &cachekey, b"{{unknown}}")?;
        } else {
            ctx.upsert_oembed_cache_post(None, &suffix, b"{{unknown}}")?;
        }
    }
    maybe_make_link(ctx, url, linkify)
}

/// `WP_Embed::cache_oembed( $post_id )`: warms oEmbed postmeta for a post.
pub fn cache_oembed<C: FeedContext>(ctx: &mut C, post_id: i64) -> Result<(), FeedError> {
    if post_id <= 0 {
        return Ok(());
    }
    let posts_table = format!("{}posts", ctx.table_prefix());
    let rows = ctx.query_rows(&format!(
        "SELECT * FROM {posts_table} WHERE ID = {post_id} LIMIT 1"
    ))?;
    let Some(post) = rows.into_iter().next() else {
        return Ok(());
    };
    let post_type = field(&post, "post_type");
    let mut allowed = PhpArray::new();
    for (idx, pt) in ["post", "page", "attachment"].iter().enumerate() {
        allowed.insert(Key::Int(idx as i64), Value::String(pt.as_bytes().to_vec()));
    }
    let filtered = apply_filters(ctx, "embed_cache_oembed_types", Value::Array(allowed), &[]);
    let is_allowed = match filtered {
        Value::Array(arr) => arr
            .iter()
            .any(|(_, v)| matches!(v, Value::String(s) if s == &post_type)),
        _ => false,
    };
    if !is_allowed {
        return Ok(());
    }
    let post_content = field(&post, "post_content");
    if post_content.is_empty() {
        return Ok(());
    }
    let prev_post = ctx.feed_state().post.take();
    let prev_bypass = ctx.feed_state().embed_bypass_cache;
    ctx.feed_state().post = Some(post);
    ctx.feed_state().embed_bypass_cache = true;
    let res = (|| -> Result<(), FeedError> {
        let after_shortcodes = run_shortcode(ctx, post_content)?;
        let _ = autoembed(ctx, &after_shortcodes)?;
        Ok(())
    })();
    ctx.feed_state().embed_bypass_cache = prev_bypass;
    ctx.feed_state().post = prev_post;
    res
}

/// wp_maybe_enqueue_oembed_host_js( $html ) on embed_oembed_html.
fn maybe_enqueue_oembed_host_js<C: FeedContext>(
    ctx: &mut C,
    html: Vec<u8>,
) -> Result<Vec<u8>, FeedError> {
    // has_action( 'wp_head', 'wp_oembed_add_host_js' ): block themes build
    // the default wp_head without the registry, so an empty one has it.
    let hooked = ctx
        .hooks()
        .has("wp_head", Some("wp_oembed_add_host_js"), None)
        .to_bool()
        || !ctx.hooks().has("wp_head", None, None).to_bool();
    if hooked && pcre::preg_match(b"/<blockquote\\s[^>]*?wp-embedded-content/", &html)?.is_some() {
        ctx.enqueue_script("wp-embed")?;
    }
    Ok(html)
}

fn do_blocks_cb<C: FeedContext + 'static>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    let content = arg(a);
    let (output, has_blocks) = wprs_blocks::render::do_blocks(ctx, &content)?;
    if let Value::Int(priority) = ctx.hooks().has("the_content", Some("wpautop"), None)
        && ctx.hooks().doing(Some("the_content"))
        && has_blocks
    {
        ctx.hooks().remove("the_content", "wpautop", priority);
        ctx.hooks().add(
            "the_content",
            "_restore_wpautop_hook",
            priority + 1,
            callback(restore_wpautop_cb::<C>, 1),
        );
    }
    Ok(text(&output))
}
/// blocks.php::_restore_wpautop_hook.
fn restore_wpautop_cb<C: FeedContext + 'static>(
    ctx: &mut C,
    a: &[Value],
) -> Result<Value, FeedError> {
    if let Value::Int(priority) =
        ctx.hooks()
            .has("the_content", Some("_restore_wpautop_hook"), None)
    {
        ctx.hooks().add(
            "the_content",
            "wpautop",
            priority - 1,
            callback(wpautop_cb::<C>, 1),
        );
        ctx.hooks()
            .remove("the_content", "_restore_wpautop_hook", priority);
        if priority == 11 {
            ctx.feed_state().wpautop_after_unautop = true;
        }
    }
    Ok(a.first().cloned().unwrap_or(Value::Null))
}
fn shortcode_unautop_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&autop::shortcode_unautop(ctx, &arg(a))?))
}
fn prepend_attachment_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    if current_post(ctx).is_some_and(|p| field(&p, "post_type") == b"attachment") {
        return unsupported("attachment content");
    }
    Ok(text(&arg(a)))
}
/// https-migration.php::wp_replace_insecure_home_url.
fn replace_insecure_home_url<C: FeedContext>(
    ctx: &mut C,
    content: Vec<u8>,
) -> Result<Vec<u8>, FeedError> {
    // wp_is_using_https() needs https home and site URLs, and both must be on
    // the same host.
    let home = option_bytes(ctx, "home")?;
    let siteurl = option_bytes(ctx, "siteurl")?;
    let https = home.starts_with(b"https://")
        && siteurl.starts_with(b"https://")
        && url_host(&home) == url_host(&siteurl);
    let default_should = if https {
        wprs_options::get(ctx, "https_migration_required", None)?.to_bool()
    } else {
        false
    };
    let should = if !ctx
        .hooks()
        .observes_filter("wp_should_replace_insecure_home_url")
    {
        ctx.hooks()
            .record_unobserved_filter("wp_should_replace_insecure_home_url");
        default_should
    } else {
        apply_filters(
            ctx,
            "wp_should_replace_insecure_home_url",
            Value::Bool(default_should),
            &[],
        )
        .to_bool()
    };
    if !should {
        return Ok(content);
    }
    Ok(insecure_urls_to_https(&content, &home))
}
/// wp_parse_url( $url, PHP_URL_HOST ) of an absolute home or site URL.
fn url_host(url: &[u8]) -> &[u8] {
    let rest = wprs_php::find_bytes(url, b"://").map_or(url, |at| &url[at + 3..]);
    let end = rest
        .iter()
        .position(|c| matches!(c, b'/' | b'?' | b'#' | b':'))
        .unwrap_or(rest.len());
    &rest[..end]
}
/// The str_replace() of wp_replace_insecure_home_url(): the http version of
/// the home URL becomes https, also where its slashes are escaped.
fn insecure_urls_to_https(content: &[u8], home: &[u8]) -> Vec<u8> {
    // home_url( '', 'https' ).
    let https_url = match home.strip_prefix(b"http://") {
        Some(rest) => [b"https://".as_slice(), rest].concat(),
        None => home.to_vec(),
    };
    let http_url = replace(&https_url, b"https://", b"http://");
    let escape = |url: &[u8]| replace(url, b"/", b"\\/");
    let out = replace(content, &http_url, &https_url);
    replace(&out, &escape(&http_url), &escape(&https_url))
}
fn insecure_home_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&replace_insecure_home_url(ctx, arg(a))?))
}
#[path = "shortcodes.rs"]
pub mod shortcodes;

fn do_shortcode_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    let mut state = std::mem::take(&mut ctx.feed_state().shortcodes);
    let result = shortcodes::do_shortcode_with_state(ctx, &arg(a), false, &mut state);
    ctx.feed_state().shortcodes = state;
    result.map(|output| text(&output))
}
fn content_tags_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&crate::media::wp_filter_content_tags(
        ctx,
        &arg(a),
        None,
    )?))
}
fn clickable_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&crate::clickable::make_clickable(ctx, &arg(a))?))
}
fn balance_cb<C: FeedContext>(_: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&wprs_formatting::balance::force_balance_tags(&arg(
        a,
    ))?))
}
/// balanceTags( $text ): force_balance_tags() only when the use_balanceTags
/// option is 1.
fn balance_tags_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    if wprs_options::get(ctx, "use_balanceTags", None)?.to_int() == 1 {
        return balance_cb(ctx, a);
    }
    Ok(text(&arg(a)))
}
fn smilies_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    Ok(text(&smilies::convert_smilies(ctx, &arg(a))?))
}
fn staticize_emoji_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    use wprs_formatting::emoji::{EmojiError, wp_staticize_emoji};
    match wp_staticize_emoji(ctx, &arg(a)) {
        Ok(out) => Ok(text(&out)),
        Err(EmojiError::Pcre(e)) => Err(e.into()),
        Err(EmojiError::Unsupported(part)) => unsupported(part),
    }
}
fn oembed_feed_cb<C: FeedContext>(_: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    let mut p = wprs_html::tag_processor::TagProcessor::new(arg(a));
    let query = wprs_html::tag_processor::Query {
        tag_name: Some(b"iframe".to_vec()),
        ..Default::default()
    };
    while p.next_tag(Some(&query)) {
        if p.has_class(b"wp-embedded-content") == Some(true) {
            p.remove_attribute(b"style");
        }
    }
    Ok(text(&p.get_updated_html()))
}

/// formatting.php::wp_trim_excerpt for an empty raw excerpt.
fn trim_excerpt_cb<C: FeedContext + 'static>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    let raw = arg(a);
    let mut out = raw.clone();
    if raw
        .iter()
        .all(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b))
    {
        // get_post( $post ): the WP_Post passed to get_the_excerpt, else
        // the global post.
        let passed = match a.get(1) {
            Some(Value::Object { class, properties }) if class == "WP_Post" => {
                let mut row: Row = Vec::new();
                for (k, v) in properties.iter() {
                    let name = match k {
                        Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                        Key::Int(n) => n.to_string(),
                    };
                    let value = match v {
                        Value::Null => None,
                        Value::String(s) => Some(s.clone()),
                        _ => return unsupported("WP_Post objects with non-string fields"),
                    };
                    row.push((name, value));
                }
                Some(row)
            }
            None | Some(Value::Null) => None,
            Some(_) => return unsupported("excerpts of posts passed by ID"),
        };
        let Some(post) = passed.or_else(|| current_post(ctx)) else {
            return unsupported("excerpts outside the loop");
        };
        let mut content = get_the_content_with(ctx, Some(b""), false, &post, true)?;
        content = shortcodes::strip_shortcodes(ctx, &content)?;
        content = excerpt_remove_blocks(ctx, &content)?;
        if wprs_php::contains_bytes(&content, b"data-fn=") {
            content = pcre::preg_replace(b"_<sup data-fn=\"[^\"]+\" class=\"[^\"]+\">\\s*<a href=\"[^\"]+\" id=\"[^\"]+\">\\d+</a>\\s*</sup>_", b"", &content, None)?.0;
        }
        let filtered = if the_content_is_default(ctx) {
            the_content_default_fast(ctx, content, false)?
        } else {
            let image_removed = ctx
                .hooks()
                .remove("the_content", "wp_filter_content_tags", 12);
            let block_removed = ctx.hooks().remove("the_content", "do_blocks", 9);
            let filtered = apply_filters(ctx, "the_content", text(&content), &[]);
            if block_removed {
                ctx.hooks().add(
                    "the_content",
                    "do_blocks",
                    9,
                    callback(do_blocks_cb::<C>, 1),
                );
            }
            if image_removed {
                ctx.hooks().add(
                    "the_content",
                    "wp_filter_content_tags",
                    12,
                    callback(content_tags_cb::<C>, 1),
                );
            }
            take_error(ctx)?;
            bytes(&filtered)
        };
        let text_value = replace(&filtered, b"]]>", b"]]&gt;");
        let length = apply_filters(ctx, "excerpt_length", Value::Int(55), &[]).to_int();
        let more = bytes(&apply_filters(
            ctx,
            "excerpt_more",
            text(b" [&hellip;]"),
            &[],
        ));
        out = chars::wp_trim_words(ctx, &text_value, length, Some(&more))?;
    }
    Ok(apply_filters(
        ctx,
        "wp_trim_excerpt",
        text(&out),
        &[text(&raw)],
    ))
}

/// blocks.php::excerpt_remove_blocks.
pub fn excerpt_remove_blocks<C: FeedContext>(
    ctx: &mut C,
    content: &[u8],
) -> Result<Vec<u8>, FeedError> {
    if !wprs_blocks::render::has_blocks(content) {
        return Ok(content.to_vec());
    }
    const INNER: &[&str] = &[
        "core/freeform",
        "core/heading",
        "core/html",
        "core/list",
        "core/media-text",
        "core/paragraph",
        "core/preformatted",
        "core/pullquote",
        "core/quote",
        "core/table",
        "core/verse",
    ];
    const WRAPPERS: &[&str] = &["core/columns", "core/column", "core/group"];
    let default_lists = !ctx
        .hooks()
        .observes_filter("excerpt_allowed_wrapper_blocks")
        && !ctx.hooks().observes_filter("excerpt_allowed_blocks");
    if default_lists {
        ctx.hooks()
            .record_unobserved_filter("excerpt_allowed_wrapper_blocks");
        ctx.hooks()
            .record_unobserved_filter("excerpt_allowed_blocks");
        let is_wrapper = |n: &[u8]| WRAPPERS.iter().any(|w| w.as_bytes() == n);
        let allowed = |name: &Option<Vec<u8>>| match name {
            None => true,
            Some(n) => {
                INNER.iter().any(|a| a.as_bytes() == n.as_slice()) || is_wrapper(n.as_slice())
            }
        };
        let blocks = wprs_blocks::parse_blocks_cached(ctx, content)
            .map_err(|e| FeedError::Unsupported(e.into()))?;
        let mut output = Vec::new();
        'blocks: for block in blocks.iter() {
            if let Value::Array(attrs) = &block.attrs
                && matches!(
                    wprs_blocks::registry::array_get(attrs, &["metadata", "blockVisibility"]),
                    Some(Value::Bool(false))
                )
            {
                continue;
            }
            if !allowed(&block.name) {
                continue;
            }
            if !block.inner_blocks.is_empty() {
                if block.name.as_deref().is_some_and(is_wrapper) {
                    output.extend(excerpt_render_inner_blocks(ctx, block, &allowed)?);
                    continue;
                }
                for inner in &block.inner_blocks {
                    let inner_ok = match &inner.name {
                        None => true,
                        Some(n) => INNER.iter().any(|a| a.as_bytes() == n.as_slice()),
                    };
                    if !inner_ok || !inner.inner_blocks.is_empty() {
                        continue 'blocks;
                    }
                }
            }
            output.extend(wprs_blocks::render::render_block(ctx, block)?);
        }
        return Ok(output);
    }
    let to_php_list = |items: &[&str]| {
        let mut a = PhpArray::new();
        for (i, s) in items.iter().enumerate() {
            a.insert(Key::Int(i as i64), Value::String(s.as_bytes().to_vec()));
        }
        Value::Array(a)
    };
    let to_vec = |val: Value| -> Vec<Vec<u8>> {
        match val {
            Value::Array(a) => a.iter().map(|(_, v)| v.to_string_bytes()).collect(),
            _ => Vec::new(),
        }
    };
    let wrappers = to_vec(apply_filters(
        ctx,
        "excerpt_allowed_wrapper_blocks",
        to_php_list(WRAPPERS),
        &[],
    ));
    let mut combined_arr = PhpArray::new();
    // Classic blocks have their blockName set to null.
    combined_arr.insert(Key::Int(0), Value::Null);
    let mut idx = 1i64;
    for s in INNER {
        combined_arr.insert(Key::Int(idx), Value::String(s.as_bytes().to_vec()));
        idx += 1;
    }
    for w in &wrappers {
        combined_arr.insert(Key::Int(idx), Value::String(w.clone()));
        idx += 1;
    }
    let allowed_val = apply_filters(
        ctx,
        "excerpt_allowed_blocks",
        Value::Array(combined_arr),
        &[],
    );
    let mut allow_null = false;
    let mut allowed_blocks: Vec<Vec<u8>> = Vec::new();
    if let Value::Array(a) = allowed_val {
        for (_, v) in a.iter() {
            match v {
                Value::Null => allow_null = true,
                other => allowed_blocks.push(other.to_string_bytes()),
            }
        }
    }
    let allowed = |name: &Option<Vec<u8>>| match name {
        None => allow_null,
        Some(n) => allowed_blocks.iter().any(|a| a == n),
    };
    let blocks =
        wprs_blocks::parse_blocks(ctx, content).map_err(|e| FeedError::Unsupported(e.into()))?;
    let mut output = Vec::new();
    'blocks: for block in &blocks {
        if let Value::Array(attrs) = &block.attrs
            && matches!(
                wprs_blocks::registry::array_get(attrs, &["metadata", "blockVisibility"]),
                Some(Value::Bool(false))
            )
        {
            continue;
        }
        if !allowed(&block.name) {
            continue;
        }
        if !block.inner_blocks.is_empty() {
            if block
                .name
                .as_ref()
                .is_some_and(|n| wrappers.iter().any(|w| w == n))
            {
                output.extend(excerpt_render_inner_blocks(ctx, block, &allowed)?);
                continue;
            }
            for inner in &block.inner_blocks {
                let inner_ok = match &inner.name {
                    None => true,
                    Some(n) => INNER.iter().any(|a| a.as_bytes() == n.as_slice()),
                };
                if !inner_ok || !inner.inner_blocks.is_empty() {
                    continue 'blocks;
                }
            }
        }
        output.extend(wprs_blocks::render::render_block(ctx, block)?);
    }
    Ok(output)
}

/// _excerpt_render_inner_blocks( $parsed_block, $allowed_blocks ).
fn excerpt_render_inner_blocks<C: FeedContext>(
    ctx: &mut C,
    parsed: &Block,
    allowed: &dyn Fn(&Option<Vec<u8>>) -> bool,
) -> Result<Vec<u8>, FeedError> {
    let mut output = Vec::new();
    for inner in &parsed.inner_blocks {
        if let Value::Array(attrs) = &inner.attrs
            && matches!(
                wprs_blocks::registry::array_get(attrs, &["metadata", "blockVisibility"]),
                Some(Value::Bool(false))
            )
        {
            continue;
        }
        if !allowed(&inner.name) {
            continue;
        }
        if inner.inner_blocks.is_empty() {
            output.extend(wprs_blocks::render::render_block(ctx, inner)?);
        } else {
            output.extend(excerpt_render_inner_blocks(ctx, inner, allowed)?);
        }
    }
    Ok(output)
}

fn close_comments_cb<C: FeedContext>(ctx: &mut C, a: &[Value]) -> Result<Value, FeedError> {
    let open = a.first().cloned().unwrap_or(Value::Bool(false));
    if !open.to_bool() || !wprs_options::get(ctx, "close_comments_for_old_posts", None)?.to_bool() {
        return Ok(open);
    }
    unsupported("closing comments on old posts")
}

/// default-filters.php registrations used by the feed, in pinned order.
pub fn register_defaults<C: FeedContext + 'static>(registry: &mut Registry<C>) {
    add(
        registry,
        "the_content",
        "apply_block_hooks_to_content_from_post_object",
        8,
        1,
        block_hooks_cb::<C>,
    );
    add(
        registry,
        "the_content",
        "WP_Embed::run_shortcode",
        8,
        1,
        run_shortcode_cb::<C>,
    );
    add(
        registry,
        "the_content",
        "WP_Embed::autoembed",
        8,
        1,
        autoembed_cb::<C>,
    );
    add(
        registry,
        "the_content",
        "do_blocks",
        9,
        1,
        do_blocks_cb::<C>,
    );
    add(
        registry,
        "the_content",
        "wptexturize",
        10,
        1,
        wptexturize_cb::<C>,
    );
    add(registry, "the_content", "wpautop", 10, 1, wpautop_cb::<C>);
    add(
        registry,
        "the_content",
        "shortcode_unautop",
        10,
        1,
        shortcode_unautop_cb::<C>,
    );
    add(
        registry,
        "the_content",
        "prepend_attachment",
        10,
        1,
        prepend_attachment_cb::<C>,
    );
    add(
        registry,
        "the_content",
        "wp_replace_insecure_home_url",
        10,
        1,
        insecure_home_cb::<C>,
    );
    add(
        registry,
        "the_content",
        "capital_P_dangit",
        11,
        1,
        capital_p_cb::<C>,
    );
    add(
        registry,
        "the_content",
        "do_shortcode",
        11,
        1,
        do_shortcode_cb::<C>,
    );
    add(
        registry,
        "the_content",
        "wp_filter_content_tags",
        12,
        1,
        content_tags_cb::<C>,
    );
    add(
        registry,
        "the_content",
        "convert_smilies",
        20,
        1,
        smilies_cb::<C>,
    );
    // default-filters.php: block widget content.
    add(
        registry,
        "widget_block_content",
        "do_blocks",
        9,
        1,
        do_blocks_cb::<C>,
    );
    add(
        registry,
        "widget_block_content",
        "do_shortcode",
        11,
        1,
        do_shortcode_cb::<C>,
    );
    add(
        registry,
        "widget_block_content",
        "wp_filter_content_tags",
        12,
        1,
        content_tags_cb::<C>,
    );
    add(
        registry,
        "the_content_feed",
        "wp_staticize_emoji",
        10,
        1,
        staticize_emoji_cb::<C>,
    );
    add(
        registry,
        "the_content_feed",
        "_oembed_filter_feed_content",
        10,
        1,
        oembed_feed_cb::<C>,
    );
    add(
        registry,
        "the_excerpt_rss",
        "ent2ncr",
        8,
        1,
        ent2ncr_cb::<C>,
    );
    add(
        registry,
        "the_excerpt_rss",
        "convert_chars",
        10,
        1,
        convert_chars_cb::<C>,
    );
    add(
        registry,
        "get_the_excerpt",
        "wp_trim_excerpt",
        10,
        2,
        trim_excerpt_cb::<C>,
    );
    add(
        registry,
        "the_title",
        "wptexturize",
        10,
        1,
        wptexturize_cb::<C>,
    );
    add(
        registry,
        "the_title",
        "convert_chars",
        10,
        1,
        convert_chars_cb::<C>,
    );
    add(registry, "the_title", "trim", 10, 1, trim_cb::<C>);
    // default-filters.php: single titles and menu item attr_title and
    // description are texturized, then tag-stripped.
    for hook in [
        "single_post_title",
        "single_cat_title",
        "single_tag_title",
        "single_month_title",
        "nav_menu_attr_title",
        "nav_menu_description",
    ] {
        add(registry, hook, "wptexturize", 10, 1, wptexturize_cb::<C>);
        add(registry, hook, "strip_tags", 10, 1, strip_tags_cb::<C>);
    }
    add(
        registry,
        "the_title",
        "capital_P_dangit",
        11,
        1,
        capital_p_cb::<C>,
    );
    add(
        registry,
        "comment_text",
        "capital_P_dangit",
        31,
        1,
        capital_p_cb::<C>,
    );
    add(
        registry,
        "comment_text",
        "wptexturize",
        10,
        1,
        wptexturize_cb::<C>,
    );
    add(
        registry,
        "comment_text",
        "convert_chars",
        10,
        1,
        convert_chars_cb::<C>,
    );
    add(
        registry,
        "comment_text",
        "make_clickable",
        9,
        1,
        clickable_cb::<C>,
    );
    add(
        registry,
        "comment_text",
        "force_balance_tags",
        25,
        1,
        balance_cb::<C>,
    );
    add(
        registry,
        "comment_text",
        "convert_smilies",
        20,
        1,
        smilies_cb::<C>,
    );
    add(registry, "comment_text", "wpautop", 30, 1, wpautop_cb::<C>);
    add(
        registry,
        "the_excerpt",
        "wptexturize",
        10,
        1,
        wptexturize_cb::<C>,
    );
    add(
        registry,
        "the_excerpt",
        "convert_smilies",
        10,
        1,
        smilies_cb::<C>,
    );
    add(
        registry,
        "the_excerpt",
        "convert_chars",
        10,
        1,
        convert_chars_cb::<C>,
    );
    add(registry, "the_excerpt", "wpautop", 10, 1, wpautop_cb::<C>);
    add(
        registry,
        "the_excerpt",
        "shortcode_unautop",
        10,
        1,
        shortcode_unautop_cb::<C>,
    );
    add(
        registry,
        "the_excerpt",
        "wp_replace_insecure_home_url",
        10,
        1,
        insecure_home_cb::<C>,
    );
    add(
        registry,
        "the_excerpt",
        "wp_filter_content_tags",
        12,
        1,
        content_tags_cb::<C>,
    );
    add(registry, "the_title_rss", "ent2ncr", 8, 1, ent2ncr_cb::<C>);
    add(
        registry,
        "the_title_rss",
        "strip_tags",
        10,
        1,
        strip_tags_cb::<C>,
    );
    add(
        registry,
        "the_title_rss",
        "esc_html",
        10,
        1,
        esc_html_cb::<C>,
    );
    add(registry, "the_author", "ent2ncr", 8, 1, ent2ncr_cb::<C>);
    add(
        registry,
        "comment_author_rss",
        "ent2ncr",
        8,
        1,
        ent2ncr_cb::<C>,
    );
    add(
        registry,
        "comment_text_rss",
        "ent2ncr",
        8,
        1,
        ent2ncr_cb::<C>,
    );
    add(
        registry,
        "comment_text_rss",
        "esc_html",
        10,
        1,
        esc_html_cb::<C>,
    );
    add(
        registry,
        "comment_text_rss",
        "wp_staticize_emoji",
        10,
        1,
        staticize_emoji_cb::<C>,
    );
    add(
        registry,
        "term_name_rss",
        "convert_chars",
        10,
        1,
        convert_chars_cb::<C>,
    );
    add(
        registry,
        "bloginfo",
        "wptexturize",
        10,
        1,
        wptexturize_cb::<C>,
    );
    add(
        registry,
        "bloginfo",
        "convert_chars",
        10,
        1,
        convert_chars_cb::<C>,
    );
    add(registry, "bloginfo", "esc_html", 10, 1, esc_html_cb::<C>);
    add(
        registry,
        "widget_title",
        "wptexturize",
        10,
        1,
        wptexturize_cb::<C>,
    );
    add(
        registry,
        "widget_title",
        "convert_chars",
        10,
        1,
        convert_chars_cb::<C>,
    );
    add(
        registry,
        "widget_title",
        "esc_html",
        10,
        1,
        esc_html_cb::<C>,
    );
    add(
        registry,
        "list_cats",
        "wptexturize",
        10,
        1,
        wptexturize_cb::<C>,
    );
    add(
        registry,
        "widget_text",
        "balanceTags",
        10,
        1,
        balance_tags_cb::<C>,
    );
    add(
        registry,
        "widget_text_content",
        "capital_P_dangit",
        11,
        1,
        capital_p_cb::<C>,
    );
    add(
        registry,
        "widget_text_content",
        "wptexturize",
        10,
        1,
        wptexturize_cb::<C>,
    );
    add(
        registry,
        "widget_text_content",
        "convert_smilies",
        20,
        1,
        smilies_cb::<C>,
    );
    add(
        registry,
        "widget_text_content",
        "wpautop",
        10,
        1,
        wpautop_cb::<C>,
    );
    add(
        registry,
        "widget_text_content",
        "shortcode_unautop",
        10,
        1,
        shortcode_unautop_cb::<C>,
    );
    add(
        registry,
        "widget_text_content",
        "wp_replace_insecure_home_url",
        10,
        1,
        insecure_home_cb::<C>,
    );
    add(
        registry,
        "widget_text_content",
        "do_shortcode",
        11,
        1,
        do_shortcode_cb::<C>,
    );
    add(
        registry,
        "widget_text_content",
        "wp_filter_content_tags",
        12,
        1,
        content_tags_cb::<C>,
    );
    add(registry, "bloginfo_rss", "ent2ncr", 8, 1, ent2ncr_cb::<C>);
    add(
        registry,
        "document_title",
        "wptexturize",
        10,
        1,
        wptexturize_cb::<C>,
    );
    add(
        registry,
        "document_title",
        "convert_chars",
        10,
        1,
        convert_chars_cb::<C>,
    );
    add(
        registry,
        "document_title",
        "esc_html",
        10,
        1,
        esc_html_cb::<C>,
    );
    add(
        registry,
        "document_title",
        "capital_P_dangit",
        11,
        1,
        capital_p_cb::<C>,
    );
    add(
        registry,
        "comments_open",
        "_close_comments_for_old_post",
        10,
        2,
        close_comments_cb::<C>,
    );
}

#[cfg(test)]
mod insecure_home_url_tests {
    use super::{insecure_urls_to_https, url_host};

    #[test]
    fn replaces_plain_and_escaped_http_home_urls_only() {
        let out = insecure_urls_to_https(
            br#"<a href="http://a.test/x">x</a> {"u":"http:\/\/a.test\/y"} http://b.test/ https://a.test/"#,
            b"https://a.test",
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            r#"<a href="https://a.test/x">x</a> {"u":"https:\/\/a.test\/y"} http://b.test/ https://a.test/"#
        );
    }

    #[test]
    fn hosts_ignore_scheme_port_and_path() {
        assert_eq!(url_host(b"https://a.test:8443/blog"), b"a.test");
        assert_eq!(url_host(b"https://a.test"), b"a.test");
    }
}

#[cfg(test)]
mod wp72_feed_namespace_tests {
    use super::*;
    use wprs_formatting::entities::EntityTables;
    use wprs_formatting::escaping::EscapeContext;
    use wprs_formatting::utf8::Utf8Context;
    use wprs_hooks::{HookContext, Hooks};

    #[derive(Default)]
    struct TestCtx {
        hooks: Hooks<Self>,
        tables: EntityTables,
        utf8_cache: Option<bool>,
    }
    impl HookContext for TestCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }
    impl Utf8Context for TestCtx {
        type Error = std::convert::Infallible;
        fn blog_charset(&mut self) -> Result<Value, Self::Error> {
            Ok(Value::String(b"UTF-8".to_vec()))
        }
        fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
            &mut self.utf8_cache
        }
    }
    impl EscapeContext for TestCtx {
        fn entity_tables(&self) -> &EntityTables {
            &self.tables
        }
    }

    #[test]
    fn returns_default_namespaces_and_filters_invalid_or_reserved() {
        let mut ctx = TestCtx::default();
        let rss2 = wp_get_feed_namespaces(&mut ctx, "rss2").unwrap();
        assert_eq!(rss2.len(), 6);
        assert!(
            rss2.iter()
                .any(|(p, u)| p == "atom" && u == "http://www.w3.org/2005/Atom")
        );
        let atom = wp_get_feed_namespaces(&mut ctx, "atom").unwrap();
        assert_eq!(
            atom,
            vec![(
                "thr".to_string(),
                "http://purl.org/syndication/thread/1.0".to_string()
            )]
        );

        ctx.hooks.add(
            "wp_feed_namespaces",
            "test_namespaces",
            10,
            Callback {
                function: Arc::new(|_ctx, args| {
                    // Attempt to remove default `thr` and add valid + invalid + reserved prefixes.
                    let mut out = PhpArray::new();
                    out.insert(
                        Key::from_bytes(b"media".to_vec()),
                        Value::String(b"http://search.yahoo.com/mrss/".to_vec()),
                    );
                    out.insert(
                        Key::from_bytes(b"xml".to_vec()),
                        Value::String(b"https://example.com/bad".to_vec()),
                    );
                    out.insert(
                        Key::from_bytes(b"xmlns".to_vec()),
                        Value::String(b"https://example.com/bad2".to_vec()),
                    );
                    out.insert(
                        Key::from_bytes(b"1bad".to_vec()),
                        Value::String(b"https://example.com/bad3".to_vec()),
                    );
                    let _ = args;
                    Value::Array(out)
                }),
                accepted_args: 2,
            },
        );
        let formatted = wp_feed_namespaces(&mut ctx, "atom").unwrap();
        let text = String::from_utf8(formatted).unwrap();
        assert!(text.contains("xmlns:media=\"http://search.yahoo.com/mrss/\"\n\t"));
        assert!(text.contains("xmlns:thr=\"http://purl.org/syndication/thread/1.0\"\n\t"));
        assert!(!text.contains("xmlns:xml="));
        assert!(!text.contains("xmlns:xmlns="));
        assert!(!text.contains("xmlns:1bad="));
    }
}
