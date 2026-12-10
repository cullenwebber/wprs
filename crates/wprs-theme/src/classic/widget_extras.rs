//! Remaining widget class methods for Slice 39:
//! - `WP_Widget_Custom_HTML::{_register_one, enqueue_admin_scripts, add_help_text}`
//! - `WP_Widget_Recent_Comments::{recent_comments_style, flush_widget_cache}`
//! - `WP_Widget_RSS::widget`
//! - `WP_Widget_Text::{_register_one, is_legacy_instance, enqueue_preview_scripts, enqueue_admin_scripts}`

use wprs_formatting::escaping::{esc_attr, esc_html};
use wprs_formatting::text::strip_all_tags;
use wprs_formatting::url::esc_url;
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_html::tag_processor::TagProcessor;
use wprs_php::{Key, PhpArray, Value};

use crate::{ThemeContext, ThemeError};

fn wp_strip_all_tags(bytes: &[u8], remove_breaks: bool) -> Vec<u8> {
    strip_all_tags::<()>(&Value::String(bytes.to_vec()), remove_breaks).unwrap_or_default()
}

fn esc_url_display<C: ThemeContext>(ctx: &mut C, raw: &str) -> String {
    esc_url(
        ctx,
        Value::String(raw.as_bytes().to_vec()),
        Value::Null,
        Value::String(b"display".to_vec()),
    )
    .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
    .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// WP_Widget_Custom_HTML
// ---------------------------------------------------------------------------

/// `WP_Widget_Custom_HTML::_register_one( $number = -1 )`
///
/// Tracks registration and returns the `(hook, callback)` actions registered
/// on the first registration (empty if already registered).
pub fn custom_html_register_one(
    already_registered: &mut bool,
) -> Vec<(&'static str, &'static str)> {
    if *already_registered {
        return Vec::new();
    }
    *already_registered = true;
    vec![
        (
            "admin_print_scripts-widgets.php",
            "WP_Widget_Custom_HTML::enqueue_admin_scripts",
        ),
        (
            "admin_footer-widgets.php",
            "WP_Widget_Custom_HTML::render_control_template_scripts",
        ),
        (
            "admin_head-widgets.php",
            "WP_Widget_Custom_HTML::add_help_text",
        ),
    ]
}

/// `WP_Widget_Custom_HTML::enqueue_admin_scripts()`
///
/// Returns `(script_handle, inline_scripts)` matching PHP's `wp_enqueue_script`
/// and `wp_add_inline_script` calls.
pub fn custom_html_enqueue_admin_scripts(
    id_base: &str,
    code_editor_settings: Option<serde_json::Value>,
) -> (&'static str, Vec<(String, &'static str)>) {
    let settings = code_editor_settings.unwrap_or_else(|| serde_json::json!({"disabled": true}));
    let id_json = serde_json::to_string(id_base).unwrap_or_else(|_| "\"custom_html\"".to_string());
    let settings_json =
        serde_json::to_string(&settings).unwrap_or_else(|_| "{\"disabled\":true}".to_string());
    let l10n = serde_json::json!({
        "errorNotice": {
            "singular": "There is %d error which must be fixed before you can save.",
            "plural": "There are %d errors which must be fixed before you can save."
        }
    });
    let l10n_json = serde_json::to_string(&l10n).unwrap_or_default();
    (
        "custom-html-widgets",
        vec![
            (
                format!("wp.customHtmlWidgets.idBases.push( {id_json} );"),
                "after",
            ),
            (
                format!("wp.customHtmlWidgets.init( {settings_json} );"),
                "after",
            ),
            (
                format!("jQuery.extend( wp.customHtmlWidgets.l10n, {l10n_json} );"),
                "after",
            ),
        ],
    )
}

/// `WP_Widget_Custom_HTML::add_help_text()`
///
/// Builds the help tab `(id, title, content)` passed to `$screen->add_help_tab(...)`.
pub fn custom_html_add_help_text<C: ThemeContext>(
    ctx: &mut C,
    syntax_highlighting_enabled: bool,
    edit_profile_url: &str,
) -> Result<(String, String, String), ThemeError> {
    let mut content = String::from(
        "<p>Use the Custom HTML widget to add arbitrary HTML code to your widget areas.</p>",
    );
    if syntax_highlighting_enabled {
        let profile_esc = esc_url_display(ctx, edit_profile_url);
        content.push_str(&format!(
            "<p>The edit field automatically highlights code syntax. You can disable this in your <a href=\"{profile_esc}\" class=\"external-link\" target=\"_blank\">user profile<span class=\"screen-reader-text\"> (opens in a new tab)</span></a> to work in plain text mode.</p>"
        ));
        content.push_str(
            "<p id=\"editor-keyboard-trap-help-1\">When using a keyboard to navigate:</p>",
        );
        content.push_str("<ul>");
        content.push_str("<li id=\"editor-keyboard-trap-help-2\">In the editing area, the Tab key enters a tab character.</li>");
        content.push_str("<li id=\"editor-keyboard-trap-help-3\">To move away from this area, press the Esc key followed by the Tab key.</li>");
        content.push_str("<li id=\"editor-keyboard-trap-help-4\">Screen reader users: when in forms mode, you may need to press the Esc key twice.</li>");
        content.push_str("</ul>");
    }
    Ok((
        "custom_html_widget".to_string(),
        "Custom HTML Widget".to_string(),
        content,
    ))
}

// ---------------------------------------------------------------------------
// WP_Widget_Recent_Comments
// ---------------------------------------------------------------------------

/// `WP_Widget_Recent_Comments::recent_comments_style()`
pub fn recent_comments_style<C: ThemeContext>(
    ctx: &mut C,
    theme_supports_widgets: bool,
    id_base: &str,
) -> String {
    if !theme_supports_widgets {
        return String::new();
    }
    let show = apply_filters(
        ctx,
        "show_recent_comments_widget_style",
        Value::Bool(true),
        &[Value::String(id_base.as_bytes().to_vec())],
    )
    .to_bool();
    if !show {
        return String::new();
    }
    "<style>.recentcomments a{display:inline !important;padding:0 !important;margin:0 !important;}</style>"
        .to_string()
}

/// `WP_Widget_Recent_Comments::flush_widget_cache()` (deprecated 4.4.0)
pub fn recent_comments_flush_widget_cache<C: HookContext>(ctx: &mut C) {
    do_action(
        ctx,
        "deprecated_function_run",
        &[
            Value::String(b"WP_Widget_Recent_Comments::flush_widget_cache".to_vec()),
            Value::String(Vec::new()),
            Value::String(b"4.4.0".to_vec()),
        ],
    );
}

// ---------------------------------------------------------------------------
// WP_Widget_RSS::widget
// ---------------------------------------------------------------------------

/// Parsed RSS item for `WP_Widget_RSS::widget()`.
#[derive(Debug, Clone)]
pub struct RssWidgetFeed {
    pub title: String,
    pub description: String,
    pub permalink: String,
    pub items: Vec<RssWidgetItem>,
}

#[derive(Debug, Clone)]
pub struct RssWidgetItem {
    pub title: String,
    pub link: String,
    pub description: String,
    pub date_formatted: Option<String>,
    pub author: Option<String>,
}

/// `WP_Widget_RSS::widget( $args, $instance )`
#[allow(clippy::too_many_arguments)]
pub fn rss_widget_render<C: ThemeContext>(
    ctx: &mut C,
    before_widget: &str,
    after_widget: &str,
    before_title: &str,
    after_title: &str,
    instance: &PhpArray,
    site_url_str: &str,
    home_url_str: &str,
    includes_rss_icon_url: &str,
    html5_nav_widgets: bool,
    lazy_loading: bool,
    feed_result: Result<RssWidgetFeed, String>,
    is_admin_or_can_manage: bool,
) -> Result<String, ThemeError> {
    if let Some(err) = instance.get(&Key::from_bytes(b"error".to_vec()))
        && err.to_bool()
    {
        return Ok(String::new());
    }

    let mut url = instance
        .get(&Key::from_bytes(b"url".to_vec()))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default();
    while !url.is_empty() && !url.to_ascii_lowercase().starts_with("http") {
        url.remove(0);
    }
    if url.is_empty() {
        return Ok(String::new());
    }

    let trimmed = url.trim_end_matches('/');
    if trimmed == site_url_str.trim_end_matches('/')
        || trimmed == home_url_str.trim_end_matches('/')
    {
        return Ok(String::new());
    }

    let mut title = instance
        .get(&Key::from_bytes(b"title".to_vec()))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default();
    let mut desc = String::new();
    let mut link = String::new();

    if let Ok(ref feed) = feed_result {
        desc = esc_attr(
            ctx,
            wp_strip_all_tags(feed.description.as_bytes(), false).as_slice(),
        )
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default();
        if title.is_empty() {
            title = String::from_utf8_lossy(&wp_strip_all_tags(feed.title.as_bytes(), false))
                .into_owned();
        }
        link = String::from_utf8_lossy(&wp_strip_all_tags(feed.permalink.as_bytes(), false))
            .into_owned();
        while !link.is_empty() && !link.to_ascii_lowercase().starts_with("http") {
            link.remove(0);
        }
    }

    if title.is_empty() {
        title = if !desc.is_empty() {
            desc.clone()
        } else {
            "Unknown Feed".to_string()
        };
    }

    let title_val = apply_filters(
        ctx,
        "widget_title",
        Value::String(title.into_bytes()),
        &[
            Value::Array(instance.clone()),
            Value::String(b"rss".to_vec()),
        ],
    );
    let mut title = String::from_utf8_lossy(&title_val.to_string_bytes()).into_owned();

    if !title.is_empty() {
        let feed_url =
            String::from_utf8_lossy(&wp_strip_all_tags(url.as_bytes(), false)).into_owned();
        let feed_url_esc = esc_url_display(ctx, &feed_url);
        let icon_esc = esc_url_display(ctx, includes_rss_icon_url);
        let plain_title =
            String::from_utf8_lossy(&wp_strip_all_tags(title.as_bytes(), false)).into_owned();
        let alt = esc_attr(ctx, format!("RSS feed: {plain_title}").as_bytes())
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        let lazy_attr = if lazy_loading {
            " loading=\"lazy\""
        } else {
            ""
        };
        let feed_link_raw = format!(
            "<a class=\"rsswidget rss-widget-feed\" href=\"{feed_url_esc}\"><img class=\"rss-widget-icon\" style=\"border:0\" width=\"14\" height=\"14\" src=\"{icon_esc}\" alt=\"{alt}\"{lazy_attr} /></a> "
        );
        let feed_link_val = apply_filters(
            ctx,
            "rss_widget_feed_link",
            Value::String(feed_link_raw.into_bytes()),
            &[Value::Array(instance.clone())],
        );
        let feed_link = String::from_utf8_lossy(&feed_link_val.to_string_bytes()).into_owned();
        let link_esc = esc_url_display(ctx, &link);
        let title_esc = esc_html(ctx, title.as_bytes())
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        title = format!(
            "{feed_link}<a class=\"rsswidget rss-widget-title\" href=\"{link_esc}\">{title_esc}</a>"
        );
    }

    let mut out = String::new();
    out.push_str(before_widget);
    if !title.is_empty() {
        out.push_str(before_title);
        out.push_str(&title);
        out.push_str(after_title);
    }

    let default_fmt = if html5_nav_widgets { "html5" } else { "xhtml" };
    let fmt_val = apply_filters(
        ctx,
        "navigation_widgets_format",
        Value::String(default_fmt.as_bytes().to_vec()),
        &[],
    );
    let fmt = String::from_utf8_lossy(&fmt_val.to_string_bytes()).into_owned();

    if fmt == "html5" {
        let stripped = String::from_utf8_lossy(&wp_strip_all_tags(title.as_bytes(), false))
            .trim()
            .to_string();
        let aria_label = if stripped.is_empty() {
            "RSS Feed".to_string()
        } else {
            stripped
        };
        let aria_esc = esc_attr(ctx, aria_label.as_bytes())
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        out.push_str(&format!("<nav aria-label=\"{aria_esc}\">"));
    }

    match feed_result {
        Err(err_msg) => {
            if is_admin_or_can_manage {
                let msg_esc = esc_html(ctx, err_msg.as_bytes())
                    .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                    .unwrap_or_default();
                out.push_str(&format!("<p><strong>RSS Error:</strong> {msg_esc}</p>"));
            }
        }
        Ok(feed) => {
            if feed.items.is_empty() {
                out.push_str(
                    "<ul><li>An error has occurred, which probably means the feed is down. Try again later.</li></ul>",
                );
            } else {
                let mut limit = instance
                    .get(&Key::from_bytes(b"items".to_vec()))
                    .map(|v| v.to_int())
                    .unwrap_or(0);
                if !(1..=20).contains(&limit) {
                    limit = 10;
                }
                out.push_str("<ul>");
                for item in feed.items.iter().take(limit as usize) {
                    let ilink = item
                        .link
                        .as_bytes()
                        .windows(4)
                        .position(|w| w.eq_ignore_ascii_case(b"http"))
                        .map(|idx| &item.link[idx..])
                        .unwrap_or("");
                    let stripped_ilink =
                        String::from_utf8_lossy(&wp_strip_all_tags(ilink.as_bytes(), false))
                            .into_owned();
                    let ilink_esc = esc_url_display(ctx, &stripped_ilink);
                    let ititle_raw =
                        String::from_utf8_lossy(&wp_strip_all_tags(item.title.as_bytes(), false))
                            .trim()
                            .to_string();
                    let ititle = if ititle_raw.is_empty() {
                        "Untitled".to_string()
                    } else {
                        esc_html(ctx, ititle_raw.as_bytes())
                            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                            .unwrap_or_default()
                    };
                    if ilink_esc.is_empty() {
                        out.push_str(&format!("<li>{ititle}</li>"));
                    } else {
                        out.push_str(&format!(
                            "<li><a class='rsswidget' href='{ilink_esc}'>{ititle}</a></li>"
                        ));
                    }
                }
                out.push_str("</ul>");
            }
        }
    }

    if fmt == "html5" {
        out.push_str("</nav>");
    }
    out.push_str(after_widget);
    Ok(out)
}

// ---------------------------------------------------------------------------
// WP_Widget_Text
// ---------------------------------------------------------------------------

/// `WP_Widget_Text::_register_one( $number = -1 )`
pub fn text_widget_register_one(
    already_registered: &mut bool,
    is_preview: bool,
) -> Vec<(&'static str, &'static str)> {
    if *already_registered {
        return Vec::new();
    }
    *already_registered = true;
    let mut regs = Vec::new();
    if is_preview {
        regs.push((
            "wp_enqueue_scripts",
            "WP_Widget_Text::enqueue_preview_scripts",
        ));
    }
    regs.push((
        "admin_print_scripts-widgets.php",
        "WP_Widget_Text::enqueue_admin_scripts",
    ));
    regs.push((
        "admin_footer-widgets.php",
        "WP_Widget_Text::render_control_template_scripts",
    ));
    regs
}

/// `WP_Widget_Text::enqueue_preview_scripts()`
///
/// Enqueues audio and video playlist scripts (`wp_playlist_scripts('audio')`, `wp_playlist_scripts('video')`).
pub fn text_widget_enqueue_preview_scripts() -> (&'static [&'static str], &'static [&'static str]) {
    (&["wp-playlist"], &["wp-mediaelement"])
}

/// `WP_Widget_Text::enqueue_admin_scripts()`
pub fn text_widget_enqueue_admin_scripts(
    id_base: &str,
) -> (&'static str, Vec<(String, &'static str)>) {
    let id_json = serde_json::to_string(id_base).unwrap_or_else(|_| "\"text\"".to_string());
    (
        "text-widgets",
        vec![
            (
                format!("wp.textWidgets.idBases.push( {id_json} );"),
                "after",
            ),
            ("wp.textWidgets.init();".to_string(), "after"),
        ],
    )
}

/// `WP_Widget_Text::is_legacy_instance( $instance )`
pub fn text_widget_is_legacy_instance(instance: &PhpArray) -> bool {
    if let Some(visual) = instance.get(&Key::from_bytes(b"visual".to_vec()))
        && *visual != Value::Null
    {
        return !visual.to_bool();
    }

    if let Some(filter) = instance.get(&Key::from_bytes(b"filter".to_vec()))
        && filter.to_string_bytes() == b"content"
    {
        return false;
    }

    let text = match instance.get(&Key::from_bytes(b"text".to_vec())) {
        Some(v) if v.to_bool() => String::from_utf8_lossy(&v.to_string_bytes()).into_owned(),
        _ => return false,
    };

    let wpautop = instance
        .get(&Key::from_bytes(b"filter".to_vec()))
        .is_some_and(|v| v.to_bool());
    let has_line_breaks = text.trim().contains('\n');
    if !wpautop && has_line_breaks {
        return true;
    }

    if text.contains("<!--") {
        return true;
    }

    // Inspect HTML tags and attributes against the TinyMCE-safe allowlist.
    let safe_empty = ["img", "hr", "iframe"];
    let mut p = TagProcessor::new(text.as_bytes());
    let mut open_stack: Vec<(String, usize)> = Vec::new();

    while p.next_token() {
        let Some(tag_bytes) = p.get_tag() else {
            continue;
        };
        let tag = String::from_utf8_lossy(&tag_bytes).to_ascii_lowercase();
        if p.is_tag_closer() {
            if let Some(pos) = open_stack.iter().rposition(|(t, _)| t == &tag) {
                let (t, start_byte) = open_stack.remove(pos);
                let _ = (t, start_byte);
            }
            continue;
        }

        let allowed_attrs: &[&str] = match tag.as_str() {
            "strong" | "em" | "b" | "i" | "u" | "s" | "ul" | "ol" | "li" | "hr" | "abbr"
            | "acronym" | "code" | "dfn" => &[],
            "a" => &["href"],
            "img" => &["src", "alt"],
            _ => return true,
        };

        if let Some(attrs) = p.get_attribute_names_with_prefix(b"") {
            for attr in attrs {
                let attr_lower = String::from_utf8_lossy(&attr).to_ascii_lowercase();
                if !allowed_attrs.contains(&attr_lower.as_str()) {
                    return true;
                }
            }
        }

        if !safe_empty.contains(&tag.as_str()) {
            // Check whether this element has non-empty inner text content.
            // Find matching closing tag in the raw HTML (simple balanced check).
            let needle_open = format!("<{tag}");
            let needle_close = format!("</{tag}>");
            let lower = text.to_ascii_lowercase();
            let mut search_from = 0usize;
            while let Some(rel) = lower[search_from..].find(&needle_open) {
                let pos = search_from + rel;
                let after = pos + needle_open.len();
                let boundary = lower.as_bytes().get(after).copied().unwrap_or(b'>');
                if !matches!(boundary, b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/') {
                    search_from = after;
                    continue;
                }
                if let Some(gt) = lower[after..].find('>') {
                    let body_start = after + gt + 1;
                    if let Some(close_rel) = lower[body_start..].find(&needle_close) {
                        let inner = &text[body_start..body_start + close_rel];
                        let stripped = wp_strip_all_tags(inner.as_bytes(), false);
                        if String::from_utf8_lossy(&stripped).trim().is_empty() {
                            return true;
                        }
                        search_from = body_start + close_rel + needle_close.len();
                    } else {
                        // Unclosed tag: check trailing text.
                        let inner = &text[body_start..];
                        let stripped = wp_strip_all_tags(inner.as_bytes(), false);
                        if String::from_utf8_lossy(&stripped).trim().is_empty() {
                            return true;
                        }
                        break;
                    }
                } else {
                    break;
                }
            }
            open_stack.push((tag, 0));
        }
    }

    false
}
