//! general-template.php and link-template.php tags classic templates call:
//! language_attributes(), bloginfo(), get_search_form(), wp_unique_id(),
//! home_url() and the_privacy_policy_link().
use super::{echo, take_hook_error};
use crate::{ThemeContext, ThemeError, page};
use wprs_hooks::{apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value};

fn unsupported<T>(part: impl Into<String>) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

fn string(value: Value, what: &str) -> Result<Vec<u8>, ThemeError> {
    match value {
        Value::String(s) => Ok(s),
        Value::Null | Value::Bool(false) => Ok(Vec::new()),
        _ => unsupported(format!("non-string {what} results")),
    }
}

/// get_bloginfo( 'language' ) via `wprs-i18n`.
fn language<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    crate::comments::require_unhooked(ctx, &["locale", "pre_determine_locale"])?;
    Ok(wprs_feeds::i18n::bcp47_language(ctx)?.into_bytes())
}

/// get_language_attributes( 'html' ).
pub fn get_language_attributes<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    get_language_attributes_doctype(ctx, "html")
}

/// get_language_attributes( $doctype ).
pub fn get_language_attributes_doctype<C: ThemeContext>(
    ctx: &mut C,
    doctype: &str,
) -> Result<Vec<u8>, ThemeError> {
    let mut attributes: Vec<Vec<u8>> = Vec::new();
    if is_rtl(ctx)? {
        attributes.push(b"dir=\"rtl\"".to_vec());
    }
    let lang = language(ctx)?;
    let html_type = page::option(ctx, "html_type")?;
    if !lang.is_empty() && lang != b"0" {
        let lang = wprs_feeds::content::esc_attr(ctx, &lang)?;
        if html_type == b"text/html" || doctype == "html" {
            attributes.push([b"lang=\"".as_slice(), &lang, b"\""].concat());
        }
        let truthy = !html_type.is_empty() && html_type != b"0";
        if (truthy && html_type != b"text/html") || doctype == "xhtml" {
            attributes.push([b"xml:lang=\"".as_slice(), &lang, b"\""].concat());
        }
    }
    let output = attributes.join(&b' ');
    let filtered = apply_filters(
        ctx,
        "language_attributes",
        Value::String(output),
        &[Value::String(doctype.as_bytes().to_vec())],
    );
    take_hook_error(ctx)?;
    string(filtered, "language_attributes")
}

/// language_attributes( $doctype ).
pub fn language_attributes_doctype<C: ThemeContext>(
    ctx: &mut C,
    doctype: &str,
) -> Result<(), ThemeError> {
    let attributes = get_language_attributes_doctype(ctx, doctype)?;
    echo(ctx, attributes);
    Ok(())
}

/// language_attributes().
pub fn language_attributes<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    language_attributes_doctype(ctx, "html")
}

/// get_bloginfo( $show, 'display' ).
pub fn get_bloginfo<C: ThemeContext>(ctx: &mut C, show: &str) -> Result<Vec<u8>, ThemeError> {
    get_bloginfo_filtered(ctx, show, "display")
}

/// get_bloginfo( $show, $filter ). Stylesheet and template URLs are ported
/// for block themes only (get_stylesheet_uri() of classic themes is not).
pub fn get_bloginfo_filtered<C: ThemeContext>(
    ctx: &mut C,
    show: &str,
    filter: &str,
) -> Result<Vec<u8>, ThemeError> {
    let output = match show {
        "home" | "siteurl" | "url" => {
            if show != "url" {
                crate::comments::require_unhooked(ctx, &["deprecated_argument_run"])?;
            }
            page::home(ctx, "")?
        }
        "wpurl" => page::site_url(ctx, "")?,
        "description" => page::option(ctx, "blogdescription")?,
        "rdf_url" | "rss_url" | "rss2_url" | "atom_url" | "comments_atom_url"
        | "comments_rss2_url" => {
            let feed = show.trim_end_matches("_url");
            wprs_feeds::permalinks::get_feed_link(ctx, feed)?
        }
        "pingback_url" => page::site_url(ctx, "xmlrpc.php")?,
        "stylesheet_url" | "stylesheet_directory" | "template_directory" | "template_url" => {
            return unsupported(format!("get_bloginfo( '{show}' ): theme URIs"));
        }
        "admin_email" => page::option(ctx, "admin_email")?,
        "charset" => {
            let charset = page::option(ctx, "blog_charset")?;
            if charset.is_empty() {
                b"UTF-8".to_vec()
            } else {
                charset
            }
        }
        "html_type" => page::option(ctx, "html_type")?,
        "version" => ctx.version().as_bytes().to_vec(),
        "language" => language(ctx)?,
        "text_direction" => {
            crate::comments::require_unhooked(ctx, &["deprecated_argument_run"])?;
            if is_rtl(ctx)? {
                b"rtl".to_vec()
            } else {
                b"ltr".to_vec()
            }
        }
        _ => page::option(ctx, "blogname")?,
    };
    if filter != "display" {
        return Ok(output);
    }
    let hook = if show.contains("url") || show.contains("directory") || show.contains("home") {
        "bloginfo_url"
    } else {
        "bloginfo"
    };
    string(
        apply_filters(
            ctx,
            hook,
            Value::String(output),
            &[Value::String(show.as_bytes().to_vec())],
        ),
        hook,
    )
}

/// bloginfo( $show ).
pub fn bloginfo<C: ThemeContext>(ctx: &mut C, show: &str) -> Result<(), ThemeError> {
    let info = get_bloginfo(ctx, show)?;
    echo(ctx, info);
    Ok(())
}

/// home_url( $path ).
pub fn home_url<C: ThemeContext>(ctx: &mut C, path: &str) -> Result<Vec<u8>, ThemeError> {
    page::home(ctx, path)
}

/// wp_unique_id( $prefix ): the request-wide counter blocks share.
pub fn wp_unique_id<C: ThemeContext>(ctx: &mut C, prefix: &str) -> String {
    ctx.theme_state().unique_id += 1;
    format!("{prefix}{}", ctx.theme_state().unique_id)
}

/// get_search_query( $escaped ).
pub fn get_search_query<C: ThemeContext>(
    ctx: &mut C,
    escaped: bool,
) -> Result<Vec<u8>, ThemeError> {
    let main = match ctx.theme_state().main.clone() {
        Some(main) => main,
        None => return unsupported("get_search_query() without a main query"),
    };
    page::search_query(ctx, &main, escaped)
}

/// The `login` URL scheme of site_url(): the request scheme unless
/// force_ssl_admin() (not ported, refused when hooked or set).
pub fn require_login_scheme<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    crate::comments::require_unhooked(ctx, &["force_ssl_admin", "set_url_scheme"])?;
    Ok(())
}

/// the_search_query().
pub fn the_search_query<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let query = get_search_query(ctx, false)?;
    let filtered = apply_filters(ctx, "the_search_query", Value::String(query), &[]);
    take_hook_error(ctx)?;
    let filtered = string(filtered, "the_search_query")?;
    let escaped = wprs_feeds::content::esc_attr(ctx, &filtered)?;
    echo(ctx, escaped);
    Ok(())
}

/// get_search_form( $args ) with `echo` true: the theme's searchform.php,
/// which reads `$args`.
pub fn get_search_form<C: ThemeContext + 'static>(
    ctx: &mut C,
    args: PhpArray,
) -> Result<(), ThemeError> {
    let _ = get_search_form_value(ctx, args)?;
    Ok(())
}

/// get_search_form( $args ): the markup when `echo` is false, None after echoing it.
pub fn get_search_form_value<C: ThemeContext + 'static>(
    ctx: &mut C,
    args: PhpArray,
) -> Result<Option<Vec<u8>>, ThemeError> {
    do_action(ctx, "pre_get_search_form", &[Value::Array(args.clone())]);
    take_hook_error(ctx)?;
    let echo_key = Key::from_bytes(b"echo".to_vec());
    let aria_key = Key::from_bytes(b"aria_label".to_vec());
    let mut defaults = PhpArray::new();
    defaults.insert(echo_key.clone(), Value::Bool(true));
    defaults.insert(aria_key.clone(), Value::String(Vec::new()));

    let mut parsed = defaults.clone();
    for (k, v) in args.iter() {
        parsed.insert(k.clone(), v.clone());
    }
    let filtered_args = apply_filters(ctx, "search_form_args", Value::Array(parsed), &[]);
    take_hook_error(ctx)?;
    let mut final_args = defaults;
    if let Value::Array(arr) = filtered_args {
        for (k, v) in arr.iter() {
            final_args.insert(k.clone(), v.clone());
        }
    }

    let html5_support = match super::active(ctx)? {
        None => {
            if ctx.theme_state().dropin_stylesheet.is_none() {
                crate::bundled::active(ctx)?;
            }
            true
        }
        Some(_) => super::supports::current_theme_supports(
            ctx,
            "html5",
            &[Value::String(b"search-form".to_vec())],
        )?,
    };
    let format_default: &[u8] = if html5_support { b"html5" } else { b"xhtml" };
    let filtered_format = apply_filters(
        ctx,
        "search_form_format",
        Value::String(format_default.to_vec()),
        &[Value::Array(final_args.clone())],
    );
    take_hook_error(ctx)?;
    let html5 = matches!(filtered_format, Value::String(f) if f == b"html5");

    let form = if let Some(active) = super::active(ctx)?
        && let Some(located) = super::locate_template(ctx, active, &[b"searchform.php".to_vec()])?
    {
        super::ob_start(ctx);
        let res = super::include(ctx, active, &located, false, &final_args);
        let out = super::ob_get_clean(ctx).unwrap_or_default();
        res?;
        out
    } else {
        builtin_search_form_bytes(ctx, &final_args, html5)?
    };

    let filtered = apply_filters(
        ctx,
        "get_search_form",
        Value::String(form),
        &[Value::Array(final_args.clone())],
    );
    take_hook_error(ctx)?;
    let result = filtered.to_string_bytes();
    if final_args.get(&echo_key).is_none_or(Value::to_bool) {
        echo(ctx, result);
        Ok(None)
    } else {
        Ok(Some(result))
    }
}

/// The markup get_search_form() builds when the theme has no searchform.php.
fn builtin_search_form_bytes<C: ThemeContext + 'static>(
    ctx: &mut C,
    args: &PhpArray,
    html5: bool,
) -> Result<Vec<u8>, ThemeError> {
    crate::widgets::default_locale(ctx)?;
    let label = match args.get(&Key::from_bytes(b"aria_label".to_vec())) {
        Some(value) if value.to_bool() => {
            let text = match value {
                Value::String(text) => text.clone(),
                _ => return unsupported("non-string get_search_form() aria_label"),
            };
            let escaped = esc_attr(ctx, &text)?;
            [b"aria-label=\"".as_slice(), &escaped, b"\" "].concat()
        }
        _ => Vec::new(),
    };
    let home = home_url(ctx, "/")?;
    let action = esc_url(ctx, &home)?;
    let query = get_search_query(ctx, true)?;
    let form = if html5 {
        [
            b"<form role=\"search\" ".as_slice(),
            &label,
            b"method=\"get\" class=\"search-form\" action=\"",
            &action,
            b"\">\n\t\t\t\t<label>\n\t\t\t\t\t<span class=\"screen-reader-text\">Search for:</span>\n\t\t\t\t\t<input type=\"search\" class=\"search-field\" placeholder=\"Search &hellip;\" value=\"",
            &query,
            b"\" name=\"s\" />\n\t\t\t\t</label>\n\t\t\t\t<input type=\"submit\" class=\"search-submit\" value=\"Search\" />\n\t\t\t</form>",
        ]
        .concat()
    } else {
        [
            b"<form role=\"search\" ".as_slice(),
            &label,
            b"method=\"get\" id=\"searchform\" class=\"searchform\" action=\"",
            &action,
            b"\">\n\t\t\t\t<div>\n\t\t\t\t\t<label class=\"screen-reader-text\" for=\"s\">Search for:</label>\n\t\t\t\t\t<input type=\"text\" value=\"",
            &query,
            b"\" name=\"s\" id=\"s\" />\n\t\t\t\t\t<input type=\"submit\" id=\"searchsubmit\" value=\"Search\" />\n\t\t\t\t</div>\n\t\t\t</form>",
        ]
        .concat()
    };
    Ok(form)
}

/// wp_required_field_indicator().
pub fn wp_required_field_indicator<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let indicator = b"<span class=\"required\">*</span>".to_vec();
    let filtered = apply_filters(
        ctx,
        "wp_required_field_indicator",
        Value::String(indicator),
        &[],
    );
    take_hook_error(ctx)?;
    Ok(filtered.to_string_bytes())
}

/// wp_required_field_message().
pub fn wp_required_field_message<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let indicator = wp_required_field_indicator(ctx)?;
    let tpl = wprs_feeds::i18n::translate(ctx, "Required fields are marked %s")?;
    let indicator_str = String::from_utf8_lossy(&indicator);
    let inner = wprs_feeds::i18n::sprintf_str(&tpl, &[&indicator_str]);
    let mut msg = b"<span class=\"required-field-message\">".to_vec();
    msg.extend_from_slice(inner.as_bytes());
    msg.extend_from_slice(b"</span>");
    let filtered = apply_filters(ctx, "wp_required_field_message", Value::String(msg), &[]);
    take_hook_error(ctx)?;
    Ok(filtered.to_string_bytes())
}

/// get_privacy_policy_url(), with the policy page ID.
pub fn privacy_policy_url<C: ThemeContext>(ctx: &mut C) -> Result<(Vec<u8>, i64), ThemeError> {
    let id = Value::String(page::option(ctx, "wp_page_for_privacy_policy")?).to_int();
    let mut url = Vec::new();
    if id != 0
        && let Some(post) = crate::comments::get_post(ctx, id)?
        && wprs_feeds::permalinks::get_post_status(ctx, &post)? == b"publish"
    {
        url = wprs_feeds::content::get_permalink(ctx, &post)?;
    }
    let filtered = apply_filters(
        ctx,
        "privacy_policy_url",
        Value::String(url),
        &[Value::Int(id)],
    );
    take_hook_error(ctx)?;
    Ok((string(filtered, "privacy_policy_url")?, id))
}

/// the_privacy_policy_link( $before, $after ).
pub fn the_privacy_policy_link<C: ThemeContext>(
    ctx: &mut C,
    before: &str,
    after: &str,
) -> Result<(), ThemeError> {
    let link = get_the_privacy_policy_link(ctx, before, after)?;
    echo(ctx, link);
    Ok(())
}

/// get_the_privacy_policy_link( $before, $after ).
pub fn get_the_privacy_policy_link<C: ThemeContext>(
    ctx: &mut C,
    before: &str,
    after: &str,
) -> Result<Vec<u8>, ThemeError> {
    let (url, id) = privacy_policy_url(ctx)?;
    let title = if id != 0 {
        match crate::comments::get_post(ctx, id)? {
            Some(post) => wprs_feeds::content::get_the_title(ctx, &post)?,
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let mut link = Vec::new();
    if !url.is_empty() && !title.is_empty() {
        let href = wprs_feeds::content::esc_url(ctx, &url)?;
        let text = crate::comments::esc_html(ctx, &title)?;
        link = [
            b"<a class=\"privacy-policy-link\" href=\"".as_slice(),
            &href,
            b"\" rel=\"privacy-policy\">",
            &text,
            b"</a>",
        ]
        .concat();
    }
    let filtered = apply_filters(
        ctx,
        "the_privacy_policy_link",
        Value::String(link),
        &[Value::String(url)],
    );
    take_hook_error(ctx)?;
    let link = string(filtered, "the_privacy_policy_link")?;
    Ok(if link.is_empty() {
        Vec::new()
    } else {
        [before.as_bytes(), &link, after.as_bytes()].concat()
    })
}

/// body_class( $css_class ) with no extra classes.
pub fn body_class<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let main = super::conditional::main_query(ctx)?;
    let (queried, _) = wprs_query::wp_query::get_queried_object(ctx, &main)?;
    let classes = page::body_classes(ctx, &main, &queried)?.join(&b' ');
    let classes = wprs_feeds::content::esc_attr(ctx, &classes)?;
    echo(ctx, [b"class=\"".as_slice(), &classes, b"\""].concat());
    Ok(())
}

/// get_bloginfo( $show ) in the raw context (no `bloginfo` filter).
pub fn get_bloginfo_raw<C: ThemeContext>(ctx: &mut C, show: &str) -> Result<Vec<u8>, ThemeError> {
    get_bloginfo_filtered(ctx, show, "raw")
}

/// esc_url( $url ).
pub fn esc_url<C: ThemeContext>(ctx: &mut C, url: &[u8]) -> Result<Vec<u8>, ThemeError> {
    Ok(wprs_feeds::content::esc_url(ctx, url)?)
}

/// esc_attr( $text ).
pub fn esc_attr<C: ThemeContext>(ctx: &mut C, text: &[u8]) -> Result<Vec<u8>, ThemeError> {
    Ok(wprs_feeds::content::esc_attr(ctx, text)?)
}

/// esc_html( $text ).
pub fn esc_html<C: ThemeContext>(ctx: &mut C, text: &[u8]) -> Result<Vec<u8>, ThemeError> {
    crate::comments::esc_html(ctx, text)
}

/// is_rtl() via `wprs-i18n`.
pub fn is_rtl<C: ThemeContext>(ctx: &mut C) -> Result<bool, ThemeError> {
    crate::comments::require_unhooked(ctx, &["locale", "pre_determine_locale"])?;
    Ok(wprs_feeds::i18n::is_rtl(ctx)?)
}

/// wp_kses_post( $data ).
pub fn wp_kses_post<C: ThemeContext>(ctx: &mut C, data: &[u8]) -> Result<Vec<u8>, ThemeError> {
    wprs_formatting::kses::kses_context(ctx, data, &Value::String(b"post".to_vec()))
        .map_err(|e| ThemeError::Unsupported(format!("wp_kses_post: {e:?}")))
}

/// get_the_author_meta( $field, $user_id ) for the ported fields.
pub fn get_the_author_meta<C: ThemeContext>(
    ctx: &mut C,
    user_id: i64,
    field: &str,
) -> Result<Vec<u8>, ThemeError> {
    let p = ctx.table_prefix();
    let value = match field {
        "description" => ctx
            .query_column(&format!(
                "SELECT meta_value FROM {p}usermeta WHERE user_id = {user_id} AND meta_key = 'description' ORDER BY umeta_id ASC LIMIT 1"
            ))?
            .into_iter()
            .next()
            .unwrap_or_default(),
        "display_name" | "user_nicename" => ctx
            .query_column(&format!(
                "SELECT {field} FROM {p}users WHERE ID = {user_id} LIMIT 1"
            ))?
            .into_iter()
            .next()
            .unwrap_or_default(),
        _ => return unsupported(format!("get_the_author_meta( {field} )")),
    };
    let filtered = apply_filters(
        ctx,
        &format!("get_the_author_{field}"),
        Value::String(value),
        &[Value::Int(user_id), Value::Bool(false)],
    );
    take_hook_error(ctx)?;
    string(filtered, "get_the_author_meta")
}

/// get_the_author() for a post author.
pub fn get_the_author<C: ThemeContext>(ctx: &mut C, user_id: i64) -> Result<Vec<u8>, ThemeError> {
    let name = get_the_author_meta(ctx, user_id, "display_name")?;
    let filtered = apply_filters(ctx, "the_author", Value::String(name), &[]);
    take_hook_error(ctx)?;
    string(filtered, "the_author")
}

/// get_author_posts_url( $author_id ).
pub fn get_author_posts_url<C: ThemeContext>(
    ctx: &mut C,
    user_id: i64,
) -> Result<Vec<u8>, ThemeError> {
    let nicename = get_the_author_meta(ctx, user_id, "user_nicename")?;
    Ok(wprs_feeds::permalinks::get_author_posts_url(
        ctx, user_id, &nicename,
    )?)
}

/// PHP's round( $value, $precision ) as echo prints the result.
pub fn php_round(value: f64, precision: i32) -> String {
    let factor = 10f64.powi(precision);
    let rounded = (value * factor).round() / factor;
    let text = format!("{rounded:.*}", precision as usize);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

/// single_post_title( '', false ): the queried post's title, or empty.
pub fn single_post_title<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    Ok(single_post_title_opt(ctx)?.unwrap_or_default())
}

/// single_post_title( '', false ): the queried post's title, or None (null).
pub fn single_post_title_opt<C: ThemeContext>(ctx: &mut C) -> Result<Option<Vec<u8>>, ThemeError> {
    let main = super::conditional::main_query(ctx)?;
    let (queried, _) = wprs_query::wp_query::get_queried_object(ctx, &main)?;
    let Some(wprs_query::wp_query::QueriedObject::Post(post)) = queried else {
        return Ok(None);
    };
    let title = wprs_feeds::content::field(&post, "post_title");
    let filtered = apply_filters(
        ctx,
        "single_post_title",
        Value::String(title),
        &[wprs_feeds::content::post_value(&post)],
    );
    take_hook_error(ctx)?;
    string(filtered, "single_post_title").map(Some)
}

/// single_post_title( $prefix, $display ): echoes, or returns the title.
pub fn single_post_title_with<C: ThemeContext>(
    ctx: &mut C,
    prefix: &[u8],
    display: bool,
) -> Result<Option<Vec<u8>>, ThemeError> {
    let Some(title) = single_post_title_opt(ctx)? else {
        return Ok(None);
    };
    let text = [prefix, &title].concat();
    if display {
        echo(ctx, text);
        return Ok(None);
    }
    Ok(Some(text))
}

/// single_term_title( $prefix, $display ), which single_cat_title() and
/// single_tag_title() call.
pub fn single_term_title_with<C: ThemeContext>(
    ctx: &mut C,
    prefix: &[u8],
    display: bool,
) -> Result<Option<Vec<u8>>, ThemeError> {
    let main = super::conditional::main_query(ctx)?;
    let Some(name) = crate::query_loop::single_term_title(ctx, &main)? else {
        return Ok(None);
    };
    let text = [prefix, &name].concat();
    if display {
        echo(ctx, text);
        return Ok(None);
    }
    Ok(Some(text))
}

/// single_month_title( $prefix, $display ): None is PHP false, Some(None) is
/// the null of an echoed title.
pub fn single_month_title_with<C: ThemeContext>(
    ctx: &mut C,
    prefix: &[u8],
    display: bool,
) -> Result<Option<Option<Vec<u8>>>, ThemeError> {
    let var = |ctx: &mut C, name: &str| -> Result<Vec<u8>, ThemeError> {
        Ok(match super::post::get_query_var(ctx, name)? {
            Some(Value::String(s)) => s,
            Some(Value::Null) | None => Vec::new(),
            Some(other) => other.to_string_bytes(),
        })
    };
    let not_empty = |s: &[u8]| !s.is_empty() && s != b"0";
    let m = var(ctx, "m")?;
    let year = var(ctx, "year")?;
    let monthnum = var(ctx, "monthnum")?;
    let (my_year, month_number): (Vec<u8>, Vec<u8>) = if not_empty(&monthnum) && not_empty(&year) {
        (year, monthnum)
    } else if not_empty(&m) {
        let at = |from: usize, len: usize| -> Vec<u8> {
            m.get(from..)
                .map_or_else(Vec::new, |rest| rest[..rest.len().min(len)].to_vec())
        };
        (at(0, 4), at(4, 2))
    } else {
        return Ok(None);
    };
    // WP_Locale::get_month( zeroise( $month_number, 2 ) ): an unknown number
    // reads an undefined array key, which is null.
    let number = String::from_utf8_lossy(&month_number)
        .trim()
        .parse::<i64>()
        .ok();
    let Some(month) = number
        .filter(|n| (1..=12).contains(n) && month_number.iter().all(u8::is_ascii_digit))
        .and_then(|n| crate::widgets::month_name(n).ok())
    else {
        return Ok(None);
    };
    let text = [prefix, month.as_bytes(), prefix, &my_year].concat();
    if display {
        echo(ctx, text);
        return Ok(Some(None));
    }
    Ok(Some(Some(text)))
}

/// get_the_archive_title().
pub fn get_the_archive_title<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let main = super::conditional::main_query(ctx)?;
    crate::query_loop::archive_title(ctx, &main, true)
}

/// the_archive_title( $before, $after ).
pub fn the_archive_title<C: ThemeContext>(
    ctx: &mut C,
    before: &[u8],
    after: &[u8],
) -> Result<(), ThemeError> {
    let title = get_the_archive_title(ctx)?;
    if !title.is_empty() {
        echo(ctx, [before, &title, after].concat());
    }
    Ok(())
}

/// the_archive_description( $before, $after ).
pub fn the_archive_description<C: ThemeContext>(
    ctx: &mut C,
    before: &[u8],
    after: &[u8],
) -> Result<(), ThemeError> {
    let description = get_the_archive_description(ctx)?;
    if !description.is_empty() && description != b"0" {
        echo(ctx, [before, &description, after].concat());
    }
    Ok(())
}

/// get_the_archive_description().
pub fn get_the_archive_description<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let main = super::conditional::main_query(ctx)?;
    let description = if main.flags.is_author {
        let (_, id) = wprs_query::wp_query::get_queried_object(ctx, &main)?;
        get_the_author_meta(ctx, id, "description")?
    } else if main.flags.is_post_type_archive {
        return unsupported("post type archive descriptions");
    } else {
        crate::query_loop::queried_term_description(ctx)?
    };
    let filtered = apply_filters(
        ctx,
        "get_the_archive_description",
        Value::String(description),
        &[],
    );
    take_hook_error(ctx)?;
    string(filtered, "get_the_archive_description")
}

/// wpautop( $text ).
pub fn wpautop(text: &[u8]) -> Result<Vec<u8>, ThemeError> {
    wprs_formatting::autop::wpautop(text, true)
        .map_err(|e| ThemeError::Unsupported(format!("wpautop: {e:?}")))
}

/// get_avatar( $user_id, $size ).
pub fn get_avatar_for_user<C: ThemeContext>(
    ctx: &mut C,
    user_id: i64,
    size: i64,
) -> Result<Vec<u8>, ThemeError> {
    crate::comments::get_user_avatar(ctx, user_id, size, b"", b"")
}

fn query_var_text<C: ThemeContext>(ctx: &mut C, name: &str) -> Result<Vec<u8>, ThemeError> {
    Ok(match super::post::get_query_var(ctx, name)? {
        Some(Value::String(s)) => s,
        Some(Value::Null) | None => Vec::new(),
        Some(other) => other.to_string_bytes(),
    })
}

fn truthy_bytes(value: &[u8]) -> bool {
    !value.is_empty() && value != b"0"
}

/// post_type_archive_title( $prefix, $display ): `None` is PHP's null (also
/// after echoing).
pub fn post_type_archive_title<C: ThemeContext>(
    ctx: &mut C,
) -> Result<Option<Vec<u8>>, ThemeError> {
    post_type_archive_title_args(ctx, b"", true)
}

/// post_type_archive_title( $prefix, $display ).
pub fn post_type_archive_title_args<C: ThemeContext>(
    ctx: &mut C,
    prefix: &[u8],
    display: bool,
) -> Result<Option<Vec<u8>>, ThemeError> {
    let main = super::conditional::main_query(ctx)?;
    if !main.flags.is_post_type_archive {
        return Ok(None);
    }
    let post_type = match super::post::get_query_var(ctx, "post_type")? {
        Some(Value::Array(arr)) => arr
            .iter()
            .next()
            .map(|(_, v)| v.to_string_bytes())
            .unwrap_or_default(),
        Some(v) => v.to_string_bytes(),
        None => Vec::new(),
    };
    let label_name: &[u8] = match post_type.as_slice() {
        b"post" => b"Posts",
        b"page" => b"Pages",
        b"attachment" => b"Media",
        _ => return unsupported("post type archive titles for non-core post types"),
    };
    let filtered = apply_filters(
        ctx,
        "post_type_archive_title",
        Value::String(label_name.to_vec()),
        &[Value::String(post_type)],
    );
    take_hook_error(ctx)?;
    let mut out = prefix.to_vec();
    out.extend_from_slice(&filtered.to_string_bytes());
    if display {
        echo(ctx, out);
        Ok(None)
    } else {
        Ok(Some(out))
    }
}

/// get_the_post_type_description().
pub fn get_the_post_type_description<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let filtered = apply_filters(
        ctx,
        "get_the_post_type_description",
        Value::String(Vec::new()),
        &[Value::Null],
    );
    take_hook_error(ctx)?;
    Ok(filtered.to_string_bytes())
}

/// wp_title( $sep, $display, $seplocation ): `None` after echoing.
pub fn wp_title<C: ThemeContext>(
    ctx: &mut C,
    sep: &[u8],
    display: bool,
    seplocation: &[u8],
) -> Result<Option<Vec<u8>>, ThemeError> {
    const T_SEP: &[u8] = b"%WP_TITLE_SEP%";
    let main = super::conditional::main_query(ctx)?;
    let f = main.flags;
    let m = query_var_text(ctx, "m")?;
    let year = query_var_text(ctx, "year")?;
    let monthnum = query_var_text(ctx, "monthnum")?;
    let day = query_var_text(ctx, "day")?;
    let search = query_var_text(ctx, "s")?;
    let mut title: Option<Vec<u8>> = Some(Vec::new());
    let front = super::conditional::is_front_page(ctx)?;
    if f.is_single || (f.is_home && !front) || (f.is_page && !front) {
        title = single_post_title_opt(ctx)?;
    }
    if f.is_post_type_archive {
        return unsupported("wp_title for post type archives");
    }
    if f.is_category || f.is_tag {
        title = crate::query_loop::single_term_title(ctx, &main)?;
    }
    if f.is_tax {
        return unsupported("wp_title for taxonomy archives");
    }
    if f.is_author {
        let (queried, _) = wprs_query::wp_query::get_queried_object(ctx, &main)?;
        if let Some(wprs_query::wp_query::QueriedObject::User(author)) = queried {
            title = Some(
                wprs_query::cache::get_user_field(ctx, author, "display_name")?.unwrap_or_default(),
            );
        }
    }
    let month_name = |text: &[u8]| -> Vec<u8> {
        // WP_Locale::get_month( zeroise( $month, 2 ) ): unknown months are null.
        let number = String::from_utf8_lossy(text).trim().parse::<i64>().ok();
        number
            .filter(|n| (1..=12).contains(n) && text.iter().all(u8::is_ascii_digit))
            .and_then(|n| crate::widgets::month_name(n).ok())
            .map_or_else(Vec::new, |name| name.as_bytes().to_vec())
    };
    if f.is_archive && truthy_bytes(&m) {
        let at = |from: usize, len: usize| -> Vec<u8> {
            m.get(from..)
                .map_or_else(Vec::new, |rest| rest[..rest.len().min(len)].to_vec())
        };
        let (my_year, my_month, my_day) = (at(0, 4), at(4, 2), at(6, 2));
        let mut text = my_year;
        if truthy_bytes(&my_month) {
            text.extend_from_slice(T_SEP);
            text.extend(month_name(&my_month));
        }
        // (int) substr( $m, 6, 2 )
        let day_number = String::from_utf8_lossy(&my_day)
            .trim()
            .parse::<i64>()
            .unwrap_or_else(|_| {
                my_day
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .fold(0, |n, c| n * 10 + i64::from(c - b'0'))
            });
        if day_number != 0 {
            text.extend_from_slice(T_SEP);
            text.extend_from_slice(day_number.to_string().as_bytes());
        }
        title = Some(text);
    }
    if f.is_archive && truthy_bytes(&year) {
        let mut text = year.clone();
        if truthy_bytes(&monthnum) {
            text.extend_from_slice(T_SEP);
            text.extend(month_name(&monthnum));
        }
        if truthy_bytes(&day) {
            text.extend_from_slice(T_SEP);
            // zeroise( $day, 2 )
            if day.len() < 2 {
                text.extend(std::iter::repeat_n(b'0', 2 - day.len()));
            }
            text.extend_from_slice(&day);
        }
        title = Some(text);
    }
    if f.is_search {
        let mut text = b"Search Results ".to_vec();
        text.extend_from_slice(T_SEP);
        text.push(b' ');
        text.extend(wprs_php::tags::strip_tags(&search));
        title = Some(text);
    }
    if f.is_404 {
        title = Some(b"Page not found".to_vec());
    }
    let title = title.unwrap_or_default();
    let mut prefix = Vec::new();
    let mut parts: Vec<Vec<u8>> = Vec::new();
    if !title.is_empty() {
        prefix = [b" ".as_slice(), sep, b" "].concat();
        let mut rest = title.as_slice();
        loop {
            match rest.windows(T_SEP.len()).position(|w| w == T_SEP) {
                Some(at) => {
                    parts.push(rest[..at].to_vec());
                    rest = &rest[at + T_SEP.len()..];
                }
                None => {
                    parts.push(rest.to_vec());
                    break;
                }
            }
        }
    }
    let mut array = PhpArray::new();
    for (index, part) in parts.iter().enumerate() {
        array.insert(Key::Int(index as i64), Value::String(part.clone()));
    }
    let filtered = apply_filters(ctx, "wp_title_parts", Value::Array(array), &[]);
    take_hook_error(ctx)?;
    let Value::Array(filtered) = filtered else {
        return unsupported("non-array wp_title_parts results");
    };
    let mut parts: Vec<Vec<u8>> = filtered
        .iter()
        .map(|(_, v)| match v {
            Value::String(s) => s.clone(),
            other => other.to_string_bytes(),
        })
        .collect();
    let glue = [b" ".as_slice(), sep, b" "].concat();
    let title = if seplocation == b"right" {
        parts.reverse();
        let mut text = parts.join(glue.as_slice());
        text.extend(prefix);
        text
    } else {
        let mut text = prefix;
        text.extend(parts.join(glue.as_slice()));
        text
    };
    // The default 'wp_title' callbacks (default-filters.php): wptexturize,
    // convert_chars and esc_html at 10, capital_P_dangit at 11.
    let pcre = |e: &dyn std::fmt::Debug| {
        ThemeError::Unsupported(format!("regular expression failure: {e:?}"))
    };
    let title = wprs_formatting::texturize::wptexturize(ctx, &title).map_err(|e| pcre(&e))?;
    let title = wprs_formatting::chars::convert_chars(&title).map_err(|e| pcre(&e))?;
    let title = match wprs_formatting::escaping::esc_html(ctx, &title) {
        Ok(Value::String(s)) => s,
        Ok(_) => return unsupported("non-string esc_html results"),
        Err(e) => return unsupported(format!("esc_html: {e}")),
    };
    let title = String::from_utf8_lossy(&title)
        .replace("Wordpress", "WordPress")
        .into_bytes();
    let filtered = apply_filters(
        ctx,
        "wp_title",
        Value::String(title),
        &[
            Value::String(sep.to_vec()),
            Value::String(seplocation.to_vec()),
        ],
    );
    take_hook_error(ctx)?;
    let title = string(filtered, "wp_title")?;
    if display {
        echo(ctx, title);
        return Ok(None);
    }
    Ok(Some(title))
}
