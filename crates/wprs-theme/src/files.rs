//! Compiled, unchanged non-PHP template and template part files of the
//! bundled block themes.

/// The active theme's template or template part file.
pub fn file(theme: &str, kind: &str, slug: &str) -> Option<&'static str> {
    crate::bundled::by_stylesheet(theme).and_then(|theme| (theme.file)(kind, slug))
}

pub(crate) fn ipsum(kind: &str, slug: &str) -> Option<&'static str> {
    match (kind, slug) {
        ("wp_template", "404") => Some(include_str!(
            "../../../wp-content/themes/ipsum/templates/404.html"
        )),
        ("wp_template", "archive-sidebar") => Some(include_str!(
            "../../../wp-content/themes/ipsum/templates/archive-sidebar.html"
        )),
        ("wp_template", "archive") => Some(include_str!(
            "../../../wp-content/themes/ipsum/templates/archive.html"
        )),
        ("wp_template", "index-sidebar") => Some(include_str!(
            "../../../wp-content/themes/ipsum/templates/index-sidebar.html"
        )),
        ("wp_template", "index") => Some(include_str!(
            "../../../wp-content/themes/ipsum/templates/index.html"
        )),
        ("wp_template", "page-no-title") => Some(include_str!(
            "../../../wp-content/themes/ipsum/templates/page-no-title.html"
        )),
        ("wp_template", "page-sidebar") => Some(include_str!(
            "../../../wp-content/themes/ipsum/templates/page-sidebar.html"
        )),
        ("wp_template", "page") => Some(include_str!(
            "../../../wp-content/themes/ipsum/templates/page.html"
        )),
        ("wp_template", "search") => Some(include_str!(
            "../../../wp-content/themes/ipsum/templates/search.html"
        )),
        ("wp_template", "single-sidebar") => Some(include_str!(
            "../../../wp-content/themes/ipsum/templates/single-sidebar.html"
        )),
        ("wp_template", "single") => Some(include_str!(
            "../../../wp-content/themes/ipsum/templates/single.html"
        )),
        ("wp_template_part", "footer-wide") => Some(include_str!(
            "../../../wp-content/themes/ipsum/parts/footer-wide.html"
        )),
        ("wp_template_part", "footer") => Some(include_str!(
            "../../../wp-content/themes/ipsum/parts/footer.html"
        )),
        ("wp_template_part", "header-collapsed") => Some(include_str!(
            "../../../wp-content/themes/ipsum/parts/header-collapsed.html"
        )),
        ("wp_template_part", "header-sticky") => Some(include_str!(
            "../../../wp-content/themes/ipsum/parts/header-sticky.html"
        )),
        ("wp_template_part", "header") => Some(include_str!(
            "../../../wp-content/themes/ipsum/parts/header.html"
        )),
        ("wp_template_part", "navigation-overlay") => Some(include_str!(
            "../../../wp-content/themes/ipsum/parts/navigation-overlay.html"
        )),
        ("wp_template_part", "search-bar") => Some(include_str!(
            "../../../wp-content/themes/ipsum/parts/search-bar.html"
        )),
        ("wp_template_part", "sidebar") => Some(include_str!(
            "../../../wp-content/themes/ipsum/parts/sidebar.html"
        )),
        _ => None,
    }
}

pub(crate) fn twentytwentyfive(kind: &str, slug: &str) -> Option<&'static str> {
    match (kind, slug) {
        ("wp_template", "404") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/templates/404.html"
        )),
        ("wp_template", "archive") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/templates/archive.html"
        )),
        ("wp_template", "home") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/templates/home.html"
        )),
        ("wp_template", "index") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/templates/index.html"
        )),
        ("wp_template", "page-no-title") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/templates/page-no-title.html"
        )),
        ("wp_template", "page") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/templates/page.html"
        )),
        ("wp_template", "search") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/templates/search.html"
        )),
        ("wp_template", "single") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/templates/single.html"
        )),
        ("wp_template_part", "footer-columns") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/parts/footer-columns.html"
        )),
        ("wp_template_part", "footer-newsletter") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/parts/footer-newsletter.html"
        )),
        ("wp_template_part", "footer") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/parts/footer.html"
        )),
        ("wp_template_part", "header-large-title") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/parts/header-large-title.html"
        )),
        ("wp_template_part", "header") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/parts/header.html"
        )),
        ("wp_template_part", "sidebar") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/parts/sidebar.html"
        )),
        ("wp_template_part", "vertical-header") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/parts/vertical-header.html"
        )),
        _ => None,
    }
}

pub(crate) fn twentytwentythree(kind: &str, slug: &str) -> Option<&'static str> {
    match (kind, slug) {
        ("wp_template", "404") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/templates/404.html"
        )),
        ("wp_template", "archive") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/templates/archive.html"
        )),
        ("wp_template", "blank") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/templates/blank.html"
        )),
        ("wp_template", "blog-alternative") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/templates/blog-alternative.html"
        )),
        ("wp_template", "home") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/templates/home.html"
        )),
        ("wp_template", "index") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/templates/index.html"
        )),
        ("wp_template", "page") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/templates/page.html"
        )),
        ("wp_template", "search") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/templates/search.html"
        )),
        ("wp_template", "single") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/templates/single.html"
        )),
        ("wp_template_part", "comments") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/parts/comments.html"
        )),
        ("wp_template_part", "footer") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/parts/footer.html"
        )),
        ("wp_template_part", "header") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/parts/header.html"
        )),
        ("wp_template_part", "post-meta") => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/parts/post-meta.html"
        )),
        _ => None,
    }
}

pub(crate) fn twentytwentyfour(kind: &str, slug: &str) -> Option<&'static str> {
    match (kind, slug) {
        ("wp_template", "404") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/templates/404.html"
        )),
        ("wp_template", "archive") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/templates/archive.html"
        )),
        ("wp_template", "home") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/templates/home.html"
        )),
        ("wp_template", "index") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/templates/index.html"
        )),
        ("wp_template", "page-no-title") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/templates/page-no-title.html"
        )),
        ("wp_template", "page-wide") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/templates/page-wide.html"
        )),
        ("wp_template", "page-with-sidebar") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/templates/page-with-sidebar.html"
        )),
        ("wp_template", "page") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/templates/page.html"
        )),
        ("wp_template", "search") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/templates/search.html"
        )),
        ("wp_template", "single-with-sidebar") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/templates/single-with-sidebar.html"
        )),
        ("wp_template", "single") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/templates/single.html"
        )),
        ("wp_template_part", "footer") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/parts/footer.html"
        )),
        ("wp_template_part", "header") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/parts/header.html"
        )),
        ("wp_template_part", "post-meta") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/parts/post-meta.html"
        )),
        ("wp_template_part", "sidebar") => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/parts/sidebar.html"
        )),
        _ => None,
    }
}

/// The bundled theme's template or template part slugs in the order
/// _get_block_templates_paths() lists the files on the pinned reference
/// (the directory iteration order of its RecursiveDirectoryIterator).
pub fn slugs(theme: &str, kind: &str) -> &'static [&'static str] {
    match (theme, kind) {
        ("twentytwentyfive", "wp_template") => &[
            "single",
            "page",
            "index",
            "home",
            "404",
            "page-no-title",
            "search",
            "archive",
        ],
        ("twentytwentyfive", "wp_template_part") => &[
            "vertical-header",
            "footer-columns",
            "footer-newsletter",
            "header-large-title",
            "footer",
            "sidebar",
            "header",
        ],
        ("twentytwentyfour", "wp_template") => &[
            "single",
            "page",
            "index",
            "home",
            "page-with-sidebar",
            "404",
            "page-no-title",
            "page-wide",
            "search",
            "single-with-sidebar",
            "archive",
        ],
        ("twentytwentyfour", "wp_template_part") => &["post-meta", "footer", "sidebar", "header"],
        ("twentytwentythree", "wp_template") => &[
            "single",
            "page",
            "index",
            "home",
            "404",
            "blank",
            "blog-alternative",
            "search",
            "archive",
        ],
        ("twentytwentythree", "wp_template_part") => &["post-meta", "comments", "footer", "header"],
        _ => &[],
    }
}
