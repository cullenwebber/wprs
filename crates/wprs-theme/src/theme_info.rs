//! WP_Theme facts for the bundled block themes: the style.css headers read
//! by get_file_data(), and the theme supports their setup leaves registered
//! (functions.php plus _add_default_theme_supports and
//! wp_enable_block_templates on after_setup_theme).
use crate::bundled::Bundled;
use serde_json::{Value, json};

/// search_theme_directories() remembers the discovered theme roots.
pub fn cache_theme_roots<'a, C: crate::ThemeContext>(
    ctx: &mut C,
    stylesheets: impl IntoIterator<Item = &'a str>,
) -> Result<(), wprs_options::OptionError> {
    cache_theme_roots_with_expiration(ctx, stylesheets, 1800)
}

/// search_theme_directories() remembers the discovered theme roots with a
/// custom expiration (from `wp_cache_themes_persistently`).
pub fn cache_theme_roots_with_expiration<'a, C: crate::ThemeContext>(
    ctx: &mut C,
    stylesheets: impl IntoIterator<Item = &'a str>,
    expiration: i64,
) -> Result<(), wprs_options::OptionError> {
    use wprs_options::site_transients;
    use wprs_php::{Key, PhpArray, Value};

    let mut roots = PhpArray::new();
    for stylesheet in stylesheets {
        roots.insert(
            Key::from_bytes(stylesheet.as_bytes().to_vec()),
            Value::String(b"/themes".to_vec()),
        );
    }
    let roots = Value::Array(roots);
    if site_transients::get(ctx, "theme_roots")? != roots {
        site_transients::set(ctx, "theme_roots", roots, &Value::Int(expiration))?;
    }
    Ok(())
}

/// WP_Theme::$file_headers, in declaration order.
const FILE_HEADERS: &[(&str, &str)] = &[
    ("Name", "Theme Name"),
    ("ThemeURI", "Theme URI"),
    ("Description", "Description"),
    ("Author", "Author"),
    ("AuthorURI", "Author URI"),
    ("Version", "Version"),
    ("Template", "Template"),
    ("Status", "Status"),
    ("Tags", "Tags"),
    ("TextDomain", "Text Domain"),
    ("DomainPath", "Domain Path"),
    ("RequiresWP", "Requires at least"),
    ("RequiresPHP", "Requires PHP"),
    ("UpdateURI", "Update URI"),
];

/// _cleanup_header_comment(): drop a trailing `*/` or `?>` and what
/// follows it (with the whitespace before it), then trim.
fn cleanup_header_comment(value: &str) -> String {
    let mut end = value.len();
    for marker in ["*/", "?>"] {
        if let Some(at) = value.find(marker) {
            end = end.min(at);
        }
    }
    value[..end].trim_end().trim().to_string()
}

/// get_file_data( style.css, $file_headers ) for one header: the first line
/// matching `^(?:[ \t]*<\?php)?[ \t\/*#@]*Name:(.*)$` (case-insensitive)
/// within the first 8 KiB, with CR normalized to LF.
pub fn file_header(theme: &Bundled, header: &str) -> String {
    style_header(theme.style_css, header)
}

/// file_header() over any theme's style.css source.
pub fn style_header(style_css: &str, header: &str) -> String {
    let Some((_, name)) = FILE_HEADERS.iter().find(|(key, _)| *key == header) else {
        return String::new();
    };
    let source = &style_css.as_bytes()[..style_css.len().min(8192)];
    let source = String::from_utf8_lossy(source).replace('\r', "\n");
    let needle = format!("{}:", name.to_ascii_lowercase());
    for line in source.split('\n') {
        let mut rest = line;
        let trimmed = rest.trim_start_matches([' ', '\t']);
        if trimmed
            .as_bytes()
            .get(..5)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"<?php"))
        {
            rest = &trimmed[5..];
        }
        let rest = rest.trim_start_matches([' ', '\t', '/', '*', '#', '@']);
        if rest
            .as_bytes()
            .get(..needle.len())
            .is_some_and(|b| b.eq_ignore_ascii_case(needle.as_bytes()))
        {
            return cleanup_header_comment(&rest[needle.len()..]);
        }
    }
    String::new()
}

/// get_theme_support( $feature ) for the active bundled theme: None when
/// the theme does not support the feature (current_theme_supports() is
/// false), otherwise the registered value as WordPress stores it (`true`,
/// or the list of add_theme_support() argument arrays).
pub fn theme_support(theme: &Bundled, feature: &str) -> Option<Value> {
    match feature {
        "post-formats" => theme.post_formats.map(|formats| json!([formats])),
        "editor-style" if !theme.editor_styles.is_empty() => Some(json!(true)),
        // _add_default_theme_supports() for block themes.
        "post-thumbnails" | "responsive-embeds" | "editor-styles" | "automatic-feed-links" => {
            Some(json!(true))
        }
        "html5" => Some(json!([[
            "comment-form",
            "comment-list",
            "search-form",
            "gallery",
            "caption",
            "style",
            "script"
        ]])),
        // wp_enable_block_templates(): block themes support block templates.
        "block-templates" => Some(json!(true)),
        _ => None,
    }
}

/// get_theme_feature_list( false ) merged into WP_Theme::translate_header's
/// static tag list: tag slug => English display name.
pub const TAG_NAMES: &[(&str, &str)] = &[
    ("black", "Black"),
    ("blue", "Blue"),
    ("brown", "Brown"),
    ("gray", "Gray"),
    ("green", "Green"),
    ("orange", "Orange"),
    ("pink", "Pink"),
    ("purple", "Purple"),
    ("red", "Red"),
    ("silver", "Silver"),
    ("tan", "Tan"),
    ("white", "White"),
    ("yellow", "Yellow"),
    ("dark", "Dark"),
    ("light", "Light"),
    ("fixed-layout", "Fixed Layout"),
    ("fluid-layout", "Fluid Layout"),
    ("responsive-layout", "Responsive Layout"),
    ("blavatar", "Blavatar"),
    ("photoblogging", "Photoblogging"),
    ("seasonal", "Seasonal"),
    ("blog", "Blog"),
    ("e-commerce", "E-Commerce"),
    ("education", "Education"),
    ("entertainment", "Entertainment"),
    ("food-and-drink", "Food & Drink"),
    ("holiday", "Holiday"),
    ("news", "News"),
    ("photography", "Photography"),
    ("portfolio", "Portfolio"),
    ("accessibility-ready", "Accessibility Ready"),
    ("block-patterns", "Block Editor Patterns"),
    ("block-styles", "Block Editor Styles"),
    ("custom-background", "Custom Background"),
    ("custom-colors", "Custom Colors"),
    ("custom-header", "Custom Header"),
    ("custom-logo", "Custom Logo"),
    ("editor-style", "Editor Style"),
    ("featured-image-header", "Featured Image Header"),
    ("featured-images", "Featured Images"),
    ("footer-widgets", "Footer Widgets"),
    ("full-site-editing", "Site Editor"),
    ("full-width-template", "Full Width Template"),
    ("post-formats", "Post Formats"),
    ("sticky-post", "Sticky Post"),
    ("style-variations", "Style Variations"),
    ("template-editing", "Template Editing"),
    ("theme-options", "Theme Options"),
    ("grid-layout", "Grid Layout"),
    ("one-column", "One Column"),
    ("two-columns", "Two Columns"),
    ("three-columns", "Three Columns"),
    ("four-columns", "Four Columns"),
    ("left-sidebar", "Left Sidebar"),
    ("right-sidebar", "Right Sidebar"),
    ("wide-blocks", "Wide Blocks"),
];

/// current_theme_supports( $feature ) without arguments, for the active
/// theme: a loaded classic theme's registered supports, else the bundled
/// block theme's.
pub fn current_theme_supports<C: crate::ThemeContext>(
    ctx: &mut C,
    feature: &str,
) -> Result<bool, crate::ThemeError> {
    if crate::classic::loaded(ctx).is_some() || ctx.theme_state().dropin_stylesheet.is_some() {
        return crate::classic::supports::current_theme_supports(ctx, feature, &[]);
    }
    let theme = crate::bundled::active(ctx)?;
    if theme_support(theme, feature).is_none() {
        return Ok(false);
    }
    let hook = format!("current_theme_supports-{feature}");
    if ctx.hooks().has(&hook, None, None).to_bool() {
        return Err(crate::ThemeError::Unsupported(format!("{hook} filters")));
    }
    Ok(true)
}
