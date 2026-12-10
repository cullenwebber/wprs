#![forbid(unsafe_code)]
//! Block-theme template resolution (template.php, block-template.php and
//! block-template-utils.php). Bundled HTML is compiled into the Rust product;
//! no PHP files are loaded. Authenticated pages use the request cookie session.
extern crate self as wprs_theme;

mod accordion;
#[path = "link_template/adjacent_posts.rs"]
pub mod adjacent_posts;
#[path = "admin_bar/core.rs"]
pub mod admin_bar;
#[path = "admin_bar/api.rs"]
pub mod admin_bar_api;
pub mod admin_bar_menus;
#[path = "blocks/archives.rs"]
pub mod archives;
mod assets;
pub mod attachment;
pub mod author_template;
#[path = "block_supports/settings.rs"]
pub mod block_settings;
pub mod block_template_utils_compat;
#[path = "block_template_utils/templates.rs"]
pub mod block_templates;
#[path = "block_supports/block_visibility.rs"]
pub mod block_visibility;
pub mod blocks;
#[path = "blocks/breadcrumbs.rs"]
mod breadcrumbs;
pub mod bundled;
mod button;
#[path = "blocks/calendar.rs"]
pub mod calendar;
mod canonical;
#[path = "block_template.rs"]
pub mod canvas;
#[path = "blocks/categories.rs"]
mod categories;
pub mod class_wp_admin_bar;
pub mod class_wp_classic_to_block_menu_converter;
pub mod class_wp_font_face_resolver;
pub mod class_wp_navigation_fallback;
pub mod classic;
#[path = "feed_rss2_comments.rs"]
pub mod comment_feed;
#[path = "comment_template.rs"]
pub mod comment_tags;
pub mod comments;
#[path = "block_supports/custom_css.rs"]
pub mod custom_css;
pub mod customize_preview;
pub mod date;
#[path = "wp_duotone.rs"]
pub mod duotone;
#[path = "block_supports/elements.rs"]
pub mod elements;
#[path = "blocks/post_excerpt.rs"]
mod excerpt;
pub mod files;
pub mod fonts_api;
#[path = "blocks/footnotes.rs"]
mod footnotes;
#[path = "blocks/gallery.rs"]
mod gallery;
#[path = "media/gallery_shortcode.rs"]
pub mod gallery_shortcode;
pub mod global_styles;
pub mod interactivity;
#[path = "blocks/latest_comments.rs"]
mod latest_comments;
#[path = "blocks/latest_posts.rs"]
mod latest_posts;
#[path = "block_supports/layout.rs"]
pub mod layout;
#[path = "blocks/legacy_widget.rs"]
mod legacy_widget;
#[path = "blocks/image.rs"]
pub mod lightbox;
#[path = "link_template/echo.rs"]
pub mod link_echo;
#[path = "blocks/loginout.rs"]
pub mod loginout;
#[path = "media/filters.rs"]
pub mod media_filters;
#[path = "blocks/media_text.rs"]
mod media_text;
mod navigation;
mod navigation_items;
#[path = "blocks/navigation_link.rs"]
mod navigation_link;
mod overlay_close;
#[path = "template_canvas.rs"]
pub mod page;
pub mod patterns;
mod playlist;
#[path = "media/playlist_shortcode.rs"]
pub mod playlist_shortcode;
mod post_author;
#[path = "blocks/post_featured_image.rs"]
mod post_featured_image;
pub(crate) mod post_navigation;
#[path = "blocks/post_time_to_read.rs"]
mod post_time_to_read;
#[path = "link_template/posts_links.rs"]
pub mod posts_links;
pub mod query_loop;
#[path = "blocks/read_more.rs"]
mod read_more;
#[path = "canonical/redirect.rs"]
pub mod redirect;
#[path = "blocks/block.rs"]
mod reusable_block;
#[path = "blocks/rss.rs"]
mod rss;
#[path = "wp_script_modules.rs"]
pub mod script_modules;
#[path = "blocks/search.rs"]
mod search;
#[path = "blocks/site_logo.rs"]
mod site_logo;
#[path = "block_supports/states.rs"]
pub mod states;
pub mod style_engine;
mod styles;
pub mod stylesheet;
pub mod supports;
mod tabs;
#[path = "blocks/tag_cloud.rs"]
mod tag_cloud;
#[path = "template/api.rs"]
pub mod template_api;
pub use tag_cloud::php_float;
pub mod template;
mod term_blocks;
#[path = "wp_term_query.rs"]
mod term_query;
#[path = "blocks/term_template.rs"]
mod term_template;
mod terms;
#[path = "theme/features.rs"]
pub mod theme_features;
pub mod theme_info;
pub mod theme_json;
pub mod typography;
#[path = "block_supports/block_style_variations.rs"]
pub mod variations;
#[path = "blocks/video.rs"]
mod video;
#[path = "blocks/widget_group.rs"]
mod widget_group;
mod widgets;

use std::fmt;
use wprs_feeds::{FeedContext, Response};
use wprs_php::Value;
pub use wprs_query::Row;
use wprs_query::wp_query::WpQuery;
pub use wprs_theme_macros::html;

#[derive(Debug)]
pub enum ThemeError {
    Unsupported(String),
    Query(wprs_query::QueryError),
    Option(wprs_options::OptionError),
}
impl fmt::Display for ThemeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(part) => write!(f, "Theme rendering is not implemented: {part}"),
            Self::Query(error) => error.fmt(f),
            Self::Option(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for ThemeError {}
impl From<wprs_feeds::FeedError> for ThemeError {
    fn from(value: wprs_feeds::FeedError) -> Self {
        Self::Unsupported(value.to_string())
    }
}
impl From<wprs_query::QueryError> for ThemeError {
    fn from(value: wprs_query::QueryError) -> Self {
        Self::Query(value)
    }
}
impl From<wprs_options::OptionError> for ThemeError {
    fn from(value: wprs_options::OptionError) -> Self {
        Self::Option(value)
    }
}

#[derive(Debug, Default)]
pub struct ThemeState {
    pub main: Option<WpQuery>,
    /// status_header( 404 ) and the no-cache headers were issued for this
    /// request (WP::send_headers for `error=404`, WP::handle_404 or
    /// WP_Sitemaps::send_404). A WP_Query that set is_404 itself makes
    /// handle_404 bail, leaving the 200 status.
    pub sent_404: bool,
    /// Active drop-in MiniJinja/WASM theme slug (ADR 0021), when one is loaded.
    pub dropin_stylesheet: Option<&'static str>,
    pub template_id: String,
    pub admin_bar: bool,
    pub mobile: bool,
    /// vars.php's `$is_IE` ($is_winIE || $is_macIE) from the User-Agent.
    pub is_ie: bool,
    /// The User-Agent names Chrome Frame, whose `$is_IE` goes through a
    /// filter (not ported).
    pub chrome_frame: bool,
    /// The User-Agent matches /Macintosh|Mac OS X|Mac_PowerPC/i.
    pub apple_os: bool,
    pub rendering_content: Vec<i64>,
    pub rendering_patterns: Vec<String>,
    pub rendering_parts: Vec<String>,
    /// WP_Duotone::$global_styles_block_names (block name, preset slug).
    pub duotone_block_names: Option<std::sync::Arc<Vec<(String, String)>>>,
    pub global_data: Option<std::sync::Arc<serde_json::Value>>,
    pub layout_styles: layout::StyleStore,
    pub navigation_names: Vec<(Vec<u8>, usize)>,
    pub unique_id: usize,
    /// wp_unique_prefixed_id() counters, keyed by prefix.
    pub prefixed_ids: Vec<(String, usize)>,
    /// WP_Script_Modules::$queue.
    pub script_modules: Vec<String>,
    /// block_core_image_render_lightbox is on `render_block_core/image`.
    pub lightbox_filter: bool,
    /// block_core_image_print_lightbox_overlay is on wp_footer.
    pub lightbox_overlay: bool,
    /// The last uniqid() value, in microseconds.
    pub last_uniqid: u64,
    /// The WP_Interactivity_API state store of the request.
    pub interactivity: interactivity::InteractivityState,
    /// Inline CSS for the block-style-variation-styles handle, in order.
    pub variation_styles: Vec<String>,
    /// Request cache of the merged theme.json raw data.
    pub merged_data: Option<std::sync::Arc<serde_json::Value>>,
    /// Comment-template globals ($comment_alt, $comment_thread_alt, $comment_depth).
    pub comments: comments::CommentState,
    /// wp_enqueue_script() requests from rendered blocks, in order.
    pub enqueued_scripts: Vec<String>,
    /// WP_Duotone's static filter and CSS state.
    pub duotone: duotone::DuotoneState,
    /// Classic-style theme state (output buffers, included templates, supports).
    pub classic: classic::ClassicState,
    /// Request state owned by one feature module (see [`StateMap`]).
    pub features: StateMap,
}

/// Per-request feature state; see [`StateMap`].
pub use wprs_hooks::StateMap;

pub trait ThemeContext:
    'static
    + FeedContext
    + wprs_formatting::kses::KsesContext
    + wprs_options::transients::TransientContext
{
    fn theme_state(&mut self) -> &mut ThemeState;
    /// Apply the request scheme to a resolved Site Icon attachment URL.
    fn site_icon_attachment_url(&mut self, url: Vec<u8>) -> Result<Vec<u8>, ThemeError> {
        Ok(url)
    }
    /// `$_COOKIE` for the current request, as (name, value) pairs.
    fn request_cookies(&self) -> Vec<(Vec<u8>, Vec<u8>)>;
    /// time() for the current request (current_time() reads it).
    fn request_time(&self) -> Result<i64, ThemeError>;
    /// WP_Navigation_Fallback::get_fallback(): the fallback wp_navigation
    /// post's ID, creating it when no menu is published.
    fn navigation_fallback(&mut self) -> Result<Option<i64>, ThemeError> {
        Err(ThemeError::Unsupported("navigation fallback posts".into()))
    }
    /// user_can_richedit() for the current user.
    fn theme_user_can_richedit(&mut self) -> Result<bool, ThemeError> {
        Err(ThemeError::Unsupported("user_can_richedit()".into()))
    }
    fn theme_can(&mut self, cap: &str, args: &[Value]) -> Result<bool, ThemeError> {
        if self.current_user_id() == 0 {
            return Ok(false);
        }
        Err(ThemeError::Unsupported(format!(
            "capability {cap} with {args:?}"
        )))
    }
    fn theme_nonce(&mut self, _action: &[u8]) -> Result<Vec<u8>, ThemeError> {
        Err(ThemeError::Unsupported(
            "authenticated nonce context".into(),
        ))
    }
    /// The compiled classic-style themes (SPEC §8.3, ADR 0014).
    fn classic_themes(&self) -> &'static [&'static dyn classic::Theme<Self>]
    where
        Self: Sized + 'static,
    {
        &[]
    }
    /// Classic themes explicitly installed in site configuration.
    fn installed_classic_theme_names(&self) -> &[String] {
        &[]
    }
    /// Render a registered public SVG icon (`wp_get_icon`) for `core/icon`.
    fn public_icon_svg(&self, _name: &str, _class: &str, _label: &str) -> Option<String> {
        None
    }
    /// ABSPATH, with a trailing slash: the root of the notional paths that
    /// template hooks see. Template files are compiled in, never read.
    fn abspath(&self) -> Vec<u8> {
        b"/".to_vec()
    }
    /// The real installation directory (ABSPATH), with a trailing slash,
    /// as PHP prints it in warning file paths; None when unknown.
    fn install_root(&self) -> Option<Vec<u8>> {
        None
    }
    /// check_theme_switched(), hooked to `init` at priority 99: the
    /// `after_switch_theme` callbacks once after a theme switch.
    fn check_theme_switched(&mut self) -> Result<(), ThemeError> {
        Err(ThemeError::Unsupported(
            "the first request after a theme switch".into(),
        ))
    }
    /// pluggable.php::wp_hash( $data ) with the default auth scheme.
    fn theme_hash(&mut self, _data: &[u8]) -> Result<Vec<u8>, ThemeError> {
        Err(ThemeError::Unsupported("wp_hash context".into()))
    }
    /// Custom login URL slug set by an active security plugin, if any.
    fn custom_login_slug(&self) -> Option<&str> {
        None
    }
    /// Returns true if `wp_styles_for_blocks` has already been verified to match
    /// `hash` for the current blog and options epoch.
    fn styles_for_blocks_verified(&mut self, _hash: &str) -> bool {
        false
    }
    /// Record that `wp_styles_for_blocks` was verified for `hash` at the current
    /// blog and options epoch.
    fn mark_styles_for_blocks_verified(&mut self, _hash: &str) {}
}

/// The wp_get_current_commenter() array.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Commenter {
    pub author: Vec<u8>,
    pub email: Vec<u8>,
    pub url: Vec<u8>,
}

/// functions.php::wp_unique_id( $prefix ).
pub fn wp_unique_id<C: ThemeContext>(ctx: &mut C, prefix: &[u8]) -> Vec<u8> {
    ctx.theme_state().unique_id += 1;
    [prefix, ctx.theme_state().unique_id.to_string().as_bytes()].concat()
}

pub fn process_interactivity<C: ThemeContext>(
    ctx: &mut C,
    _block: &wprs_blocks::Block,
    content: &[u8],
) -> Result<Option<Vec<u8>>, ThemeError> {
    // WP_Interactivity_API::add_hooks: the render_block pass runs only while
    // interactivity_process_directives is true.
    if !wprs_hooks::apply_filters(
        ctx,
        "interactivity_process_directives",
        Value::Bool(true),
        &[],
    )
    .to_bool()
    {
        return Ok(Some(content.to_vec()));
    }
    interactivity::process_directives(ctx, content).map(Some)
}

/// The priority-10 template_redirect callbacks that can end the request with
/// a redirect: redirect_canonical (wp_old_slug_redirect is not ported and
/// refuses where it would act). render_sitemaps follows in the caller.
pub fn template_redirect<C: ThemeContext>(
    ctx: &mut C,
    main: &mut WpQuery,
) -> Result<Option<Response>, ThemeError> {
    wprs_hooks::do_action(ctx, "template_redirect", &[]);
    // WP_Query::get_posts: update_post_caches() primes the main query's terms.
    wprs_feeds::terms::prime_post_terms(ctx, &main.posts)?;
    let Some(mut response) = redirect::redirect_canonical(ctx, main)? else {
        return Ok(None);
    };
    // WP::send_headers ran before template_redirect: its X-Pingback stays.
    if main.flags.is_singular
        && !main.flags.is_404
        && let Some(post) = main.posts.first().cloned()
        && let Some(header) = comment_feed::pingback_header(ctx, &post)?
    {
        response.headers.push(header);
    }
    Ok(Some(response))
}

/// `wp-includes/template-loader.php`: `exit_on_http_head` check for HEAD requests.
pub fn exit_on_http_head<C: wprs_hooks::HookContext>(ctx: &mut C, method: &str) -> bool {
    method == "HEAD"
        && wprs_hooks::apply_filters(ctx, "exit_on_http_head", Value::Bool(true), &[]).to_bool()
}

/// `wp-includes/template-loader.php`: `template_include` filter and
/// `wp_before_include_template` action for a resolved template path.
pub fn resolve_template_include<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    template: &[u8],
) -> Option<Vec<u8>> {
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "template_include",
        Value::String(template.to_vec()),
        &[],
    );
    match filtered {
        Value::String(path) if !path.is_empty() => {
            wprs_hooks::do_action(
                ctx,
                "wp_before_include_template",
                &[Value::String(path.clone())],
            );
            Some(path)
        }
        _ => None,
    }
}

/// template-loader.php for the theme document, after template_redirect.
pub fn serve<C: ThemeContext + 'static>(
    ctx: &mut C,
    main: &WpQuery,
) -> Result<Response, ThemeError> {
    if let Some(active) = classic::load_theme(ctx)? {
        return classic::serve(ctx, main, active);
    }
    ctx.theme_state().main = Some(main.clone());
    ctx.feed_state().post = main.posts.first().cloned();
    ctx.feed_state().wp_query = Some(std::sync::Arc::new(main.clone()));
    // get_the_block_template_html: a singular template from the active theme
    // with one post runs `while ( have_posts() ) { the_post(); ... }`.
    if main.flags.is_singular
        && main.post_count == 1
        && let Some(post) = main.posts.first()
    {
        wprs_feeds::content::setup_postdata(ctx, main, post);
    }
    ctx.theme_state().admin_bar = admin_bar::showing(ctx)?;
    let body = if main.flags.is_embed {
        page::render_embed(ctx, main)?
    } else {
        page::render(ctx, main)?
    };
    let mut headers = document_headers(ctx, main)?;
    if main.flags.is_embed {
        // header-embed.php.
        headers.push(("X-WP-embed".into(), "true".into()));
    }
    let status = if ctx.theme_state().sent_404 { 404 } else { 200 };
    Ok(Response {
        status,
        headers,
        body,
    })
}

/// wp-trackback.php for a GET request (no trackback fields posted): the
/// redirect to the post's permalink.
pub fn trackback<C: ThemeContext>(ctx: &mut C, main: &WpQuery) -> Result<Response, ThemeError> {
    trackback_response(ctx, main, false)
}

/// wp-trackback.php requested directly: wp( array( 'tb' => '1' ) ) without
/// template_redirect, so no Link headers.
pub fn trackback_entry<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
) -> Result<Response, ThemeError> {
    if ctx.hooks().has("wp", None, None).to_bool() {
        return Err(ThemeError::Unsupported(
            "wp action callbacks on wp-trackback.php".into(),
        ));
    }
    trackback_response(ctx, main, true)
}

fn trackback_response<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
    entry: bool,
) -> Result<Response, ThemeError> {
    let document_headers =
        |ctx: &mut C, main: &WpQuery| -> Result<Vec<(String, String)>, ThemeError> {
            let headers = document_headers(ctx, main)?;
            Ok(if entry {
                headers
                    .into_iter()
                    .filter(|(name, _)| name != "Link")
                    .collect()
            } else {
                headers
            })
        };
    // Without $_GET['tb_id'] the post ID is the last REQUEST_URI segment.
    let uri = ctx.request_uri();
    let tb_id = wprs_php::functions::parse_str(
        uri.iter()
            .position(|c| *c == b'?')
            .map_or(&b""[..], |at| &uri[at + 1..]),
    )
    .and_then(|get| {
        get.get(&wprs_php::Key::from_bytes(b"tb_id".to_vec()))
            .cloned()
    });
    if tb_id.is_some_and(|v| v.to_bool()) {
        return Err(ThemeError::Unsupported("trackback tb_id requests".into()));
    }
    let last = uri.rsplit(|c| *c == b'/').next().unwrap_or_default();
    let mut post_id = Value::String(last.to_vec()).to_int();
    if main.flags.is_single || main.flags.is_page {
        post_id = main.posts.first().map_or(0, wprs_query::wp_query::post_id);
    }
    if post_id == 0 {
        // trackback_response( 1, __( 'I really need an ID for this to work.' ) ):
        // its header() replaces send_headers' Content-Type in place.
        ctx.theme_state().main = Some(main.clone());
        let mut headers = document_headers(ctx, main)?;
        let charset = match wprs_options::get(ctx, "blog_charset", None)? {
            Value::String(s) => s,
            _ => return Err(ThemeError::Unsupported("non-string blog_charset".into())),
        };
        let content_type = format!("text/xml; charset={}", String::from_utf8_lossy(&charset));
        for header in headers.iter_mut() {
            if header.0.eq_ignore_ascii_case("Content-Type") {
                header.1 = content_type.clone();
            }
        }
        let status = if ctx.theme_state().sent_404 { 404 } else { 200 };
        return Ok(Response {
            status,
            headers,
            body: b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<response>\n<error>1</error>\n<message>I really need an ID for this to work.</message>\n</response>".to_vec(),
        });
    }
    let Some(post) = crate::comments::get_post(ctx, post_id)? else {
        return Err(ThemeError::Unsupported(
            "trackback redirects for missing posts".into(),
        ));
    };
    // If it doesn't look like a trackback at all: wp_redirect( get_permalink() ).
    ctx.theme_state().main = Some(main.clone());
    let mut headers = document_headers(ctx, main)?;
    let location = wprs_feeds::content::get_permalink(ctx, &post)?;
    let location = match wprs_hooks::apply_filters(
        ctx,
        "wp_redirect",
        Value::String(location.clone()),
        &[Value::Int(302)],
    ) {
        Value::String(filtered) if filtered == location => filtered,
        _ => {
            return Err(ThemeError::Unsupported(
                "filtered trackback redirects".into(),
            ));
        }
    };
    if wprs_hooks::apply_filters(
        ctx,
        "wp_redirect_status",
        Value::Int(302),
        &[Value::String(location.clone())],
    ) != Value::Int(302)
    {
        return Err(ThemeError::Unsupported(
            "filtered trackback redirect status".into(),
        ));
    }
    if let Value::String(by) = wprs_hooks::apply_filters(
        ctx,
        "x_redirect_by",
        Value::String(b"WordPress".to_vec()),
        &[Value::Int(302), Value::String(location.clone())],
    ) {
        headers.push((
            "X-Redirect-By".into(),
            String::from_utf8_lossy(&by).into_owned(),
        ));
    }
    headers.push((
        "Location".into(),
        String::from_utf8_lossy(&location).into_owned(),
    ));
    Ok(Response {
        status: 302,
        headers,
        body: Vec::new(),
    })
}

/// WP::send_headers and the priority-11 template_redirect Link headers for a
/// theme document.
pub fn document_headers<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
) -> Result<Vec<(String, String)>, ThemeError> {
    let mut headers = vec![(
        "Content-Type".to_string(),
        "text/html; charset=UTF-8".to_string(),
    )];
    headers.extend(page::link_headers(ctx, main)?);
    // WP::send_headers: X-Pingback for a singular post that allows pings.
    if main.flags.is_singular
        && !main.flags.is_404
        && let Some(post) = main.posts.first()
        && let Some(header) = comment_feed::pingback_header(ctx, post)?
    {
        headers.push(header);
    }
    // WP::send_headers: nocache for logged-in viewers, protected singulars,
    // and Customizer preview frames.
    let previewing = customize_preview::is_active(ctx);
    let sent_404 = ctx.theme_state().sent_404;
    if previewing
        || sent_404
        || ctx.current_user_id() != 0
        || main.flags.is_singular
            && !main.flags.is_404
            && main
                .posts
                .first()
                .is_some_and(|post| !wprs_feeds::content::field(post, "post_password").is_empty())
    {
        headers.push(("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()));
        headers.push((
            "Cache-Control".into(),
            "no-cache, must-revalidate, max-age=0, no-store, private".into(),
        ));
    } else if ctx.current_user_id() == 0 && {
        // Unmoderated comments are only visible for 10 minutes via the hash.
        let get = comments::get_params(ctx)?;
        let nonempty = |name: &str| {
            get.get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec()))
                .is_some_and(Value::to_bool)
        };
        nonempty("unapproved") && nonempty("moderation-hash")
    } {
        let expires = chrono::DateTime::from_timestamp(ctx.request_time()? + 600, 0)
            .ok_or_else(|| ThemeError::Unsupported("request time outside range".into()))?;
        headers.push((
            "Expires".into(),
            expires.format("%a, %d %b %Y %H:%M:%S").to_string(),
        ));
        headers.push((
            "Cache-Control".into(),
            "max-age=600, must-revalidate".into(),
        ));
    }
    if previewing {
        headers.push(("X-Robots".into(), "noindex, nofollow, noarchive".into()));
        headers.push(("X-Robots-Tag".into(), "noindex, nofollow, noarchive".into()));
        headers.push(("X-Frame-Options".into(), "SAMEORIGIN".into()));
        headers.push((
            "Content-Security-Policy".into(),
            "frame-ancestors 'self'".into(),
        ));
    }
    Ok(headers)
}
