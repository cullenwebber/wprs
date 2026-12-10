//! Bundled theme pattern functions, translated from the pinned PHP theme.
//! English-only output for the currently implemented locale. Static markup is
//! bundled HTML; no PHP source is read, executed or parsed by the product.
use crate::{ThemeContext, ThemeError};
use wprs_hooks::apply_filters;
use wprs_php::Value;

/// esc_url(get_template_directory_uri()) for the bundled theme, with
/// WP_CONTENT_URL defaulting to siteurl . '/wp-content'.
pub fn template_directory_uri<C: ThemeContext>(ctx: &mut C) -> Result<String, ThemeError> {
    for hook in ["template", "theme_root_uri", "content_url", "site_url"] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return Err(ThemeError::Unsupported(format!("{hook} callbacks")));
        }
    }
    let template = match wprs_options::get(ctx, "template", None)? {
        Value::String(s) => s,
        _ => return Err(ThemeError::Unsupported("non-string template option".into())),
    };
    let site = match wprs_options::get(ctx, "siteurl", None)? {
        Value::String(s) => s,
        _ => return Err(ThemeError::Unsupported("non-string siteurl option".into())),
    };
    if !(site.starts_with(b"http://") || site.starts_with(b"https://")) {
        return Err(ThemeError::Unsupported(
            "non-HTTP siteurl for theme assets".into(),
        ));
    }
    let root = [site.as_slice(), b"/wp-content/themes"].concat();
    let uri = [root.as_slice(), b"/", &template].concat();
    let uri = apply_filters(
        ctx,
        "template_directory_uri",
        Value::String(uri),
        &[Value::String(template.clone()), Value::String(root)],
    );
    let Value::String(uri) = uri else {
        return Err(ThemeError::Unsupported(
            "non-string template_directory_uri".into(),
        ));
    };
    let uri = wprs_feeds::content::esc_url(ctx, &uri)?;
    String::from_utf8(uri).map_err(|_| ThemeError::Unsupported("non-UTF-8 theme URI".into()))
}

/// A bundled theme pattern by slug, whichever bundled theme registers it.
pub fn get(slug: &str) -> Result<&'static str, ThemeError> {
    crate::bundled::ALL
        .into_iter()
        .find_map(|theme| (theme.pattern)(slug))
        .ok_or_else(|| ThemeError::Unsupported(format!("theme pattern {slug}")))
}

/// WP_Block_Patterns_Registry::get_registered for the active theme's
/// patterns: `Some(content)` for a pattern of `theme`, `Err(Unsupported)` for
/// core patterns (not looked up here), and `Ok(None)` for unregistered slugs
/// (such as another theme's pattern or offline Pattern Directory slugs like
/// TT4's `clients-section`).
pub fn registered(
    theme: &crate::bundled::Bundled,
    slug: &str,
) -> Result<Option<&'static str>, ThemeError> {
    if let Some(content) = (theme.pattern)(slug) {
        return Ok(Some(content));
    }
    if slug.starts_with("core/") {
        return Err(ThemeError::Unsupported(format!("core pattern {slug}")));
    }
    Ok(None)
}

pub(crate) fn twentytwentyfive(slug: &str) -> Option<&'static str> {
    match slug {
        "twentytwentyfive/banner-about-book" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/banner-about-book.html"
        )),
        "twentytwentyfive/banner-cover-big-heading" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/banner-cover-big-heading.html"
        )),
        "twentytwentyfive/banner-intro-image" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/banner-intro-image.html"
        )),
        "twentytwentyfive/banner-intro" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/banner-intro.html"
        )),
        "twentytwentyfive/banner-poster" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/banner-poster.html"
        )),
        "twentytwentyfive/banner-description-images-grid" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/banner-with-description-and-images-grid.html"
        )),
        "twentytwentyfive/binding-format" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/binding-format.html"
        )),
        "twentytwentyfive/comments" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/comments.html"
        )),
        "twentytwentyfive/contact-centered-social-link" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/contact-centered-social-link.html"
        )),
        "twentytwentyfive/contact-info-locations" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/contact-info-locations.html"
        )),
        "twentytwentyfive/contact-location-and-link" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/contact-location-and-link.html"
        )),
        "twentytwentyfive/cta-book-links" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/cta-book-links.html"
        )),
        "twentytwentyfive/cta-book-locations" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/cta-book-locations.html"
        )),
        "twentytwentyfive/cta-centered-heading" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/cta-centered-heading.html"
        )),
        "twentytwentyfive/cta-events-list" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/cta-events-list.html"
        )),
        "twentytwentyfive/cta-grid-products-link" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/cta-grid-products-link.html"
        )),
        "twentytwentyfive/cta-heading-search" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/cta-heading-search.html"
        )),
        "twentytwentyfive/cta-newsletter" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/cta-newsletter.html"
        )),
        "twentytwentyfive/event-3-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/event-3-col.html"
        )),
        "twentytwentyfive/event-rsvp" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/event-rsvp.html"
        )),
        "twentytwentyfive/event-schedule" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/event-schedule.html"
        )),
        "twentytwentyfive/footer-centered" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/footer-centered.html"
        )),
        "twentytwentyfive/footer-columns" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/footer-columns.html"
        )),
        "twentytwentyfive/footer-newsletter" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/footer-newsletter.html"
        )),
        "twentytwentyfive/footer-social" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/footer-social.html"
        )),
        "twentytwentyfive/footer" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/footer.html"
        )),
        "twentytwentyfive/format-audio" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/format-audio.html"
        )),
        "twentytwentyfive/format-link" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/format-link.html"
        )),
        "twentytwentyfive/grid-videos" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/grid-videos.html"
        )),
        "twentytwentyfive/grid-with-categories" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/grid-with-categories.html"
        )),
        "twentytwentyfive/header-centered" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/header-centered.html"
        )),
        "twentytwentyfive/header-columns" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/header-columns.html"
        )),
        "twentytwentyfive/header-large-title" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/header-large-title.html"
        )),
        "twentytwentyfive/header" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/header.html"
        )),
        "twentytwentyfive/heading-and-paragraph-with-image" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/heading-and-paragraph-with-image.html"
        )),
        "twentytwentyfive/hero-book" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/hero-book.html"
        )),
        "twentytwentyfive/hero-full-width-image" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/hero-full-width-image.html"
        )),
        "twentytwentyfive/hero-overlapped-book-cover-with-links" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/hero-overlapped-book-cover-with-links.html"
        )),
        "twentytwentyfive/hero-podcast" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/hero-podcast.html"
        )),
        "twentytwentyfive/hidden-404" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/hidden-404.html"
        )),
        "twentytwentyfive/hidden-blog-heading" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/hidden-blog-heading.html"
        )),
        "twentytwentyfive/hidden-search" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/hidden-search.html"
        )),
        "twentytwentyfive/hidden-sidebar" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/hidden-sidebar.html"
        )),
        "twentytwentyfive/hidden-written-by" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/hidden-written-by.html"
        )),
        "twentytwentyfive/logos" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/logos.html"
        )),
        "twentytwentyfive/media-instagram-grid" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/media-instagram-grid.html"
        )),
        "twentytwentyfive/more-posts" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/more-posts.html"
        )),
        "twentytwentyfive/overlapped-images" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/overlapped-images.html"
        )),
        "twentytwentyfive/page-business-home" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/page-business-home.html"
        )),
        "twentytwentyfive/page-coming-soon" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/page-coming-soon.html"
        )),
        "twentytwentyfive/page-cv-bio" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/page-cv-bio.html"
        )),
        "twentytwentyfive/page-landing-book" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/page-landing-book.html"
        )),
        "twentytwentyfive/page-landing-event" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/page-landing-event.html"
        )),
        "twentytwentyfive/page-landing-podcast" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/page-landing-podcast.html"
        )),
        "twentytwentyfive/page-link-in-bio-heading-paragraph-links-image" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/page-link-in-bio-heading-paragraph-links-image.html"
        )),
        "twentytwentyfive/page-link-in-bio-wide-margins" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/page-link-in-bio-wide-margins.html"
        )),
        "twentytwentyfive/page-link-in-bio-with-tight-margins" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/page-link-in-bio-with-tight-margins.html"
        )),
        "twentytwentyfive/page-portfolio-home" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/page-portfolio-home.html"
        )),
        "twentytwentyfive/page-shop-home" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/page-shop-home.html"
        )),
        "twentytwentyfive/post-navigation" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/post-navigation.html"
        )),
        "twentytwentyfive/pricing-2-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/pricing-2-col.html"
        )),
        "twentytwentyfive/pricing-3-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/pricing-3-col.html"
        )),
        "twentytwentyfive/services-3-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/services-3-col.html"
        )),
        "twentytwentyfive/services-subscriber-only-section" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/services-subscriber-only-section.html"
        )),
        "twentytwentyfive/services-team-photos" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/services-team-photos.html"
        )),
        "twentytwentyfive/template-404-vertical-header-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-404-vertical-header-blog.html"
        )),
        "twentytwentyfive/template-archive-news-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-archive-news-blog.html"
        )),
        "twentytwentyfive/template-archive-photo-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-archive-photo-blog.html"
        )),
        "twentytwentyfive/template-archive-text-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-archive-text-blog.html"
        )),
        "twentytwentyfive/template-archive-vertical-header-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-archive-vertical-header-blog.html"
        )),
        "twentytwentyfive/template-home-news-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-home-news-blog.html"
        )),
        "twentytwentyfive/template-home-photo-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-home-photo-blog.html"
        )),
        "twentytwentyfive/template-home-posts-grid-news-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-home-posts-grid-news-blog.html"
        )),
        "twentytwentyfive/template-home-text-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-home-text-blog.html"
        )),
        "twentytwentyfive/template-home-vertical-header-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-home-vertical-header-blog.html"
        )),
        "twentytwentyfive/template-home-with-sidebar-news-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-home-with-sidebar-news-blog.html"
        )),
        "twentytwentyfive/template-page-photo-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-page-photo-blog.html"
        )),
        "twentytwentyfive/template-page-vertical-header-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-page-vertical-header-blog.html"
        )),
        "twentytwentyfive/template-query-loop-news-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-query-loop-news-blog.html"
        )),
        "twentytwentyfive/template-query-loop-photo-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-query-loop-photo-blog.html"
        )),
        "twentytwentyfive/template-query-loop-text-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-query-loop-text-blog.html"
        )),
        "twentytwentyfive/template-query-loop-vertical-header-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-query-loop-vertical-header-blog.html"
        )),
        "twentytwentyfive/template-query-loop" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-query-loop.html"
        )),
        "twentytwentyfive/template-search-news-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-search-news-blog.html"
        )),
        "twentytwentyfive/template-search-photo-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-search-photo-blog.html"
        )),
        "twentytwentyfive/template-search-text-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-search-text-blog.html"
        )),
        "twentytwentyfive/template-search-vertical-header-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-search-vertical-header-blog.html"
        )),
        "twentytwentyfive/post-with-left-aligned-content" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-single-left-aligned-content.html"
        )),
        "twentytwentyfive/template-single-news-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-single-news-blog.html"
        )),
        "twentytwentyfive/template-single-offset" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-single-offset.html"
        )),
        "twentytwentyfive/template-single-photo-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-single-photo-blog.html"
        )),
        "twentytwentyfive/template-single-text-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-single-text-blog.html"
        )),
        "twentytwentyfive/template-single-vertical-header-blog" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/template-single-vertical-header-blog.html"
        )),
        "twentytwentyfive/testimonials-2-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/testimonials-2-col.html"
        )),
        "twentytwentyfive/testimonials-6-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/testimonials-6-col.html"
        )),
        "twentytwentyfive/testimonials-large" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/testimonials-large.html"
        )),
        "twentytwentyfive/text-faqs" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/text-faqs.html"
        )),
        "twentytwentyfive/vertical-header" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfive/patterns/vertical-header.html"
        )),
        _ => None,
    }
}

pub(crate) fn twentytwentythree(slug: &str) -> Option<&'static str> {
    match slug {
        "twentytwentythree/cta" => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/patterns/call-to-action.html"
        )),
        "twentytwentythree/footer-default" => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/patterns/footer-default.html"
        )),
        "twentytwentythree/hidden-404" => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/patterns/hidden-404.html"
        )),
        "twentytwentythree/hidden-comments" => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/patterns/hidden-comments.html"
        )),
        "twentytwentythree/hidden-heading" => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/patterns/hidden-heading.html"
        )),
        "twentytwentythree/hidden-no-results-content" => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/patterns/hidden-no-results.html"
        )),
        "twentytwentythree/post-meta" => Some(include_str!(
            "../../../wp-content/themes/twentytwentythree/patterns/post-meta.html"
        )),
        _ => None,
    }
}

pub(crate) fn twentytwentyfour(slug: &str) -> Option<&'static str> {
    match slug {
        "twentytwentyfour/banner-hero" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/banner-hero.html"
        )),
        "twentytwentyfour/banner-project-description" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/banner-project-description.html"
        )),
        "twentytwentyfour/cta-content-image-on-right" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/cta-content-image-on-right.html"
        )),
        "twentytwentyfour/cta-pricing" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/cta-pricing.html"
        )),
        "twentytwentyfour/cta-rsvp" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/cta-rsvp.html"
        )),
        "twentytwentyfour/cta-services-image-left" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/cta-services-image-left.html"
        )),
        "twentytwentyfour/cta-subscribe-centered" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/cta-subscribe-centered.html"
        )),
        "twentytwentyfour/footer" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/footer.html"
        )),
        "twentytwentyfour/footer-centered-logo-nav" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/footer-centered-logo-nav.html"
        )),
        "twentytwentyfour/footer-colophon-3-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/footer-colophon-3-col.html"
        )),
        "twentytwentyfour/gallery-full-screen-image" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/gallery-full-screen-image.html"
        )),
        "twentytwentyfour/gallery-offset-images-grid-2-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/gallery-offset-images-grid-2-col.html"
        )),
        "twentytwentyfour/gallery-offset-images-grid-3-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/gallery-offset-images-grid-3-col.html"
        )),
        "twentytwentyfour/gallery-offset-images-grid-4-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/gallery-offset-images-grid-4-col.html"
        )),
        "twentytwentyfour/gallery-project-layout" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/gallery-project-layout.html"
        )),
        "twentytwentyfour/hidden-404" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/hidden-404.html"
        )),
        "twentytwentyfour/hidden-comments" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/hidden-comments.html"
        )),
        "twentytwentyfour/hidden-no-results" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/hidden-no-results.html"
        )),
        "twentytwentyfour/hidden-portfolio-hero" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/hidden-portfolio-hero.html"
        )),
        "twentytwentyfour/hidden-post-meta" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/hidden-post-meta.html"
        )),
        "twentytwentyfour/hidden-post-navigation" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/hidden-post-navigation.html"
        )),
        "twentytwentyfour/hidden-posts-heading" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/hidden-posts-heading.html"
        )),
        "twentytwentyfour/hidden-search" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/hidden-search.html"
        )),
        "twentytwentyfour/hidden-sidebar" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/hidden-sidebar.html"
        )),
        "twentytwentyfour/page-about-business" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/page-about-business.html"
        )),
        "twentytwentyfour/page-home-blogging" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/page-home-blogging.html"
        )),
        "twentytwentyfour/page-home-business" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/page-home-business.html"
        )),
        "twentytwentyfour/page-home-gallery" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/page-home-portfolio-gallery.html"
        )),
        "twentytwentyfour/page-home-portfolio" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/page-home-portfolio.html"
        )),
        "twentytwentyfour/page-newsletter-landing" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/page-newsletter-landing.html"
        )),
        "twentytwentyfour/page-portfolio-overview" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/page-portfolio-overview.html"
        )),
        "twentytwentyfour/page-rsvp-landing" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/page-rsvp-landing.html"
        )),
        "twentytwentyfour/posts-1-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/posts-1-col.html"
        )),
        "twentytwentyfour/posts-3-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/posts-3-col.html"
        )),
        "twentytwentyfour/posts-grid-2-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/posts-grid-2-col.html"
        )),
        "twentytwentyfour/posts-images-only-3-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/posts-images-only-3-col.html"
        )),
        "twentytwentyfour/posts-images-only-offset-4-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/posts-images-only-offset-4-col.html"
        )),
        "twentytwentyfour/posts-list" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/posts-list.html"
        )),
        "twentytwentyfour/team-4-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/team-4-col.html"
        )),
        "twentytwentyfour/template-archive-blogging" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/template-archive-blogging.html"
        )),
        "twentytwentyfour/template-archive-portfolio" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/template-archive-portfolio.html"
        )),
        "twentytwentyfour/template-home-blogging" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/template-home-blogging.html"
        )),
        "twentytwentyfour/template-home-business" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/template-home-business.html"
        )),
        "twentytwentyfour/template-home-portfolio" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/template-home-portfolio.html"
        )),
        "twentytwentyfour/template-index-blogging" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/template-index-blogging.html"
        )),
        "twentytwentyfour/template-index-portfolio" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/template-index-portfolio.html"
        )),
        "twentytwentyfour/template-search-blogging" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/template-search-blogging.html"
        )),
        "twentytwentyfour/template-search-portfolio" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/template-search-portfolio.html"
        )),
        "twentytwentyfour/template-single-portfolio" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/template-single-portfolio.html"
        )),
        "twentytwentyfour/testimonial-centered" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/testimonial-centered.html"
        )),
        "twentytwentyfour/text-alternating-images" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/text-alternating-images.html"
        )),
        "twentytwentyfour/text-centered-statement" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/text-centered-statement.html"
        )),
        "twentytwentyfour/text-centered-statement-small" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/text-centered-statement-small.html"
        )),
        "twentytwentyfour/text-faq" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/text-faq.html"
        )),
        "twentytwentyfour/text-feature-grid-3-col" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/text-feature-grid-3-col.html"
        )),
        "twentytwentyfour/text-project-details" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/text-project-details.html"
        )),
        "twentytwentyfour/text-title-left-image-right" => Some(include_str!(
            "../../../wp-content/themes/twentytwentyfour/patterns/text-title-left-image-right.html"
        )),
        _ => None,
    }
}

pub(crate) fn ipsum(slug: &str) -> Option<&'static str> {
    match slug {
        "ipsum/about-row" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/about-row.html"
        )),
        "ipsum/archive-columns" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/archive-columns.html"
        )),
        "ipsum/archive-compact" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/archive-compact.html"
        )),
        "ipsum/archive-full" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/archive-full.html"
        )),
        "ipsum/archive-lead" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/archive-lead.html"
        )),
        "ipsum/archive-minimal" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/archive-minimal.html"
        )),
        "ipsum/archive-photographic" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/archive-photographic.html"
        )),
        "ipsum/archive-simple" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/archive-simple.html"
        )),
        "ipsum/archive-standard" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/archive-standard.html"
        )),
        "ipsum/contact-say-hi" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/contact-say-hi.html"
        )),
        "ipsum/cta-membership" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/cta-membership.html"
        )),
        "ipsum/cta-search" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/cta-search.html"
        )),
        "ipsum/events-list" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/events-list.html"
        )),
        "ipsum/footer-centered" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/footer-centered.html"
        )),
        "ipsum/footer-social" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/footer-social.html"
        )),
        "ipsum/footer-subscribe" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/footer-subscribe.html"
        )),
        "ipsum/footer-wide" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/footer-wide.html"
        )),
        "ipsum/footer" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/footer.html"
        )),
        "ipsum/format-audio" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/format-audio.html"
        )),
        "ipsum/format-link" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/format-link.html"
        )),
        "ipsum/gallery-grid-full" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/gallery-grid-full.html"
        )),
        "ipsum/gallery-grid-wide" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/gallery-grid-wide.html"
        )),
        "ipsum/gallery-grid" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/gallery-grid.html"
        )),
        "ipsum/gallery-offset-full" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/gallery-offset-full.html"
        )),
        "ipsum/gallery-offset" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/gallery-offset.html"
        )),
        "ipsum/header-collapsed" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/header-collapsed.html"
        )),
        "ipsum/header-default" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/header-default.html"
        )),
        "ipsum/header-sticky" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/header-sticky.html"
        )),
        "ipsum/header-vertical" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/header-vertical.html"
        )),
        "ipsum/hero-colophon" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hero-colophon.html"
        )),
        "ipsum/hero-epigraph" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hero-epigraph.html"
        )),
        "ipsum/hidden-404" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-404.html"
        )),
        "ipsum/hidden-archive-sidebar" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-archive-sidebar.html"
        )),
        "ipsum/hidden-archive" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-archive.html"
        )),
        "ipsum/hidden-comments" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-comments.html"
        )),
        "ipsum/hidden-index-sidebar" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-index-sidebar.html"
        )),
        "ipsum/hidden-index" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-index.html"
        )),
        "ipsum/hidden-keep-reading" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-keep-reading.html"
        )),
        "ipsum/hidden-page-no-title" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-page-no-title.html"
        )),
        "ipsum/hidden-page-sidebar" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-page-sidebar.html"
        )),
        "ipsum/hidden-page" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-page.html"
        )),
        "ipsum/hidden-search-bar" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-search-bar.html"
        )),
        "ipsum/hidden-search" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-search.html"
        )),
        "ipsum/hidden-sidebar" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-sidebar.html"
        )),
        "ipsum/hidden-single-sidebar" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-single-sidebar.html"
        )),
        "ipsum/hidden-single" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/hidden-single.html"
        )),
        "ipsum/kind-words" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/kind-words.html"
        )),
        "ipsum/navigation-overlay" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/navigation-overlay.html"
        )),
        "ipsum/overlay-contents" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/overlay-contents.html"
        )),
        "ipsum/overlay-profile" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/overlay-profile.html"
        )),
        "ipsum/page-bio" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/page-bio.html"
        )),
        "ipsum/page-blog-home" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/page-blog-home.html"
        )),
        "ipsum/page-soon" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/page-soon.html"
        )),
        "ipsum/text-alternating" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/text-alternating.html"
        )),
        "ipsum/text-faqs" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/text-faqs.html"
        )),
        "ipsum/text-statement-wide" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/text-statement-wide.html"
        )),
        "ipsum/text-statement" => Some(include_str!(
            "../../../wp-content/themes/ipsum/patterns/text-statement.html"
        )),
        _ => None,
    }
}

/// The bundled themes' pattern metadata as `_register_theme_block_patterns`
/// registers it (generated from the pinned reference by
/// `harness/php/theme-pattern-data.php`).
fn pattern_data() -> &'static serde_json::Value {
    static DATA: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../data/theme-patterns.json"))
            .expect("pinned theme pattern data")
    })
}

/// The registered properties (without content) of the active theme's
/// pattern `slug`, in registration order of the theme's patterns.
pub fn theme_patterns(theme: &crate::bundled::Bundled) -> Vec<&'static serde_json::Value> {
    pattern_data()["themes"][theme.stylesheet]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| &entry["pattern"])
        .collect()
}

/// One registered theme pattern's properties (without content).
pub fn theme_pattern(
    theme: &crate::bundled::Bundled,
    slug: &str,
) -> Option<&'static serde_json::Value> {
    theme_patterns(theme)
        .into_iter()
        .find(|pattern| pattern["name"] == slug)
}

/// The registered pattern's `content` as the registry loads it from the
/// pattern file: the bundled markup with get_template_directory_uri()
/// filled in. None for another bundled theme's pattern.
pub fn registered_content<C: ThemeContext>(
    ctx: &mut C,
    theme: &crate::bundled::Bundled,
    slug: &str,
) -> Result<Option<String>, ThemeError> {
    let Some(content) = registered(theme, slug)? else {
        return Ok(None);
    };
    // Patterns call get_template_directory_uri() for theme assets.
    Ok(Some(if content.contains("{{template_directory_uri}}") {
        let uri = template_directory_uri(ctx)?;
        content.replace("{{template_directory_uri}}", &uri)
    } else {
        content.to_string()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_theme_pattern_has_markup() {
        for theme in crate::bundled::ALL {
            let patterns = theme_patterns(theme);
            assert!(
                !patterns.is_empty(),
                "no pattern metadata for {}",
                theme.stylesheet
            );
            for pattern in patterns {
                let slug = pattern["name"].as_str().expect("pattern name");
                assert!(
                    (theme.pattern)(slug).is_some(),
                    "missing bundled markup for {slug}"
                );
                assert!(get(slug).is_ok(), "patterns::get missing {slug}");
            }
        }
    }
}
