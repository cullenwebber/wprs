#![forbid(unsafe_code)]
//! Public content/feed responses, robots and scoped canonical redirects.
//! Content filters use wp-includes/feed.php,
//! feed-rss2.php and post-template.php content/excerpt/title paths. Only the
//! anonymous, plain-permalink single-site paths are ported; unported
//! branches raise [`FeedError::Unsupported`].
pub mod atomlib;
pub mod canonical;
pub mod class_wp_feed_cache;
pub mod class_wp_simplepie_sanitize_kses;
pub mod clickable;
#[path = "feed.rs"]
pub mod content;
pub mod feed_tags_compat;
pub mod formats;
pub mod i18n;
pub mod links;
pub mod media;
pub mod permalinks;
pub mod robots;
#[path = "feed_rss2.rs"]
pub mod rss2;
pub mod rss_magpie;
pub mod sitemaps;
pub mod terms;

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

use std::fmt;
use wprs_query::Row;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedError {
    Unsupported(String),
    Database,
}
impl fmt::Display for FeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(part) => write!(f, "Feed behavior is not implemented: {part}"),
            Self::Database => f.write_str("Feed database operation failed"),
        }
    }
}
impl std::error::Error for FeedError {}
pub(crate) fn unsupported<T>(part: impl Into<String>) -> Result<T, FeedError> {
    Err(FeedError::Unsupported(part.into()))
}
impl From<wprs_php::pcre::PcreError> for FeedError {
    fn from(error: wprs_php::pcre::PcreError) -> Self {
        Self::Unsupported(error.to_string())
    }
}
impl From<wprs_query::QueryError> for FeedError {
    fn from(error: wprs_query::QueryError) -> Self {
        match error {
            wprs_query::QueryError::Database => Self::Database,
            other => Self::Unsupported(other.to_string()),
        }
    }
}
impl From<wprs_options::OptionError> for FeedError {
    fn from(error: wprs_options::OptionError) -> Self {
        Self::Unsupported(error.to_string())
    }
}
impl From<wprs_blocks::render::RenderError> for FeedError {
    fn from(error: wprs_blocks::render::RenderError) -> Self {
        Self::Unsupported(error.to_string())
    }
}

/// Request-owned loop state: `global $post` and hook-callback failures.
#[derive(Debug, Default)]
pub struct FeedState {
    /// wp_unique_prefixed_id counters used by media shortcodes.
    pub shortcodes: content::shortcodes::State,
    pub post: Option<Row>,
    /// `WP_Embed::$return_false_on_fail` (set by `wp_ajax_parse_embed`).
    pub embed_return_false_on_fail: bool,
    /// `WP_Embed::$last_attr` from the most recent `WP_Embed::shortcode()` call.
    pub embed_last_attr: PhpArray,
    pub error: Option<FeedError>,
    pub media: media::MediaState,
    /// The global `$wp_query` that generate_postdata() and
    /// get_queried_object_id() read; None while it has not run a query
    /// (REST requests), which reads as an empty WP_Query.
    pub wp_query: Option<std::sync::Arc<wprs_query::wp_query::WpQuery>>,
    /// `did_action('the_post')`: the query whose setup_postdata() ran last
    /// and the post it set up. The `$page`, `$pages`, `$multipage`, `$more`
    /// and `$numpages` globals are generated from this pair when read.
    pub postdata: Option<(content::PostdataQuery, Row)>,
    /// The `{$taxonomy}_relationships` object cache: term rows per (object
    /// ID, taxonomy), in the order the priming query returned them.
    pub object_terms: std::collections::HashMap<(i64, String), Vec<Row>>,
    /// wp_get_document_title() for archive, search and singular posts feeds,
    /// computed by the theme before the feed renders.
    pub document_title: Option<Vec<u8>>,
    /// The template_redirect Link headers (rest_output_link_header with the
    /// queried resource route), computed by the theme before the feed renders.
    pub link_headers: Option<Vec<(String, String)>>,
    /// Nesting depth of `the_content` default fast-path execution, so
    /// `wp_get_loading_optimization_attributes` still observes `doing('the_content')`.
    pub doing_the_content: u32,
    /// True once `do_blocks` + `_restore_wpautop_hook` has removed and re-added
    /// `wpautop` at priority 10 on `the_content`, moving it after
    /// `shortcode_unautop` for the remainder of the request (matching PHP).
    pub wpautop_after_unautop: bool,
    /// The `$content_width` global a classic theme sets.
    pub content_width: Option<i64>,
    /// When true, `WP_Embed::$usecache` is false (set by `cache_oembed`).
    pub embed_bypass_cache: bool,
    /// Global `$wp_sitemaps` server instance initialized by `wp_sitemaps_get_server()`.
    pub sitemaps_server: Option<sitemaps::api::WpSitemaps>,
}

use wprs_php::PhpArray;

/// A local post's oEmbed (title, html).
pub type LocalOembed = (Vec<u8>, Vec<u8>);

pub trait FeedContext:
    wprs_query::QueryContext
    + wprs_formatting::smilies::SmiliesContext
    + wprs_blocks::render::RenderContext
{
    fn feed_state(&mut self) -> &mut FeedState;
    /// `$_SERVER['HTTP_IF_NONE_MATCH']` and `$_SERVER['HTTP_IF_MODIFIED_SINCE']`.
    fn conditional_headers(&self) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
        (None, None)
    }
    /// `$_SERVER['REQUEST_URI']`.
    fn request_uri(&self) -> Vec<u8>;
    /// The HTTP Host header, used as the requested authority in canonical URLs.
    fn request_host(&self) -> Vec<u8>;
    /// wp_is_block_theme() for the active theme.
    fn is_block_theme(&self) -> bool;
    /// current_theme_supports( 'html5', $kind ); None when it cannot be
    /// answered.
    fn theme_supports_html5(&mut self, _kind: &str) -> Option<bool> {
        Some(self.is_block_theme())
    }
    /// get_bloginfo('version').
    fn version(&self) -> &'static str;
    /// is_admin(): the request loaded wp-admin/admin.php (internal REST
    /// requests such as the block editor's preloads run inside it).
    fn is_admin(&self) -> bool {
        false
    }
    /// Returns true when the current request's `wp-postpass_<COOKIEHASH>` cookie
    /// unlocks `post_password`.
    fn post_password_cookie_matches(&mut self, _post_password: &[u8]) -> bool {
        false
    }
    /// wp_kses_one_attr( $attr, $element ) for do_shortcodes_in_html_tags();
    /// None refuses.
    fn kses_one_attr(
        &mut self,
        _attr: &[u8],
        _element: &[u8],
    ) -> Option<Result<Vec<u8>, FeedError>> {
        None
    }
    /// gallery_shortcode( $attr ), rendered by the theme layer (its image
    /// and link helpers live there); None refuses.
    fn gallery_shortcode(
        &mut self,
        _attr: &PhpArray,
        _instance: i64,
    ) -> Option<Result<Vec<u8>, FeedError>> {
        None
    }
    /// wp_enqueue_style( 'wp-mediaelement' ) and wp_enqueue_script(
    /// 'wp-mediaelement' ), then 'mediaelement-vimeo' for video. Hosts that
    /// never print the queues ignore it.
    fn enqueue_mediaelement(&mut self, _vimeo: bool) -> Result<(), FeedError> {
        Ok(())
    }
    /// wp_playlist_shortcode( $attr ), rendered by the theme layer; None
    /// refuses.
    fn playlist_shortcode(&mut self, _attr: &PhpArray) -> Option<Result<Vec<u8>, FeedError>> {
        None
    }
    /// get_site_icon_url( $size ), resolved by the theme layer (its attachment
    /// helpers live there).
    fn site_icon_url(&mut self, _size: i64) -> Result<Vec<u8>, FeedError> {
        Err(FeedError::Unsupported("site icon URLs".into()))
    }
    /// Whether any active compiled-in plugin registered shortcodes.
    fn has_plugin_shortcodes(&self) -> bool {
        false
    }
    /// Dispatch a shortcode registered by an active compiled-in plugin; None
    /// means no plugin registered `tag`.
    fn plugin_shortcode(
        &mut self,
        _tag: &[u8],
        _attr: &PhpArray,
        _content: Option<&[u8]>,
    ) -> Option<Result<Vec<u8>, FeedError>> {
        None
    }
    /// WP_HTTP_BLOCK_EXTERNAL: requests to other hosts fail with
    /// WP_Http::block_request()'s error. wprs has no HTTP client, so code
    /// that would fetch refuses unless this is set.
    fn block_external_http(&self) -> bool {
        false
    }
    /// update_post_meta( $id, $key, $value ) for a string value.
    fn update_post_meta(&mut self, _id: i64, _key: &str, _value: &[u8]) -> Result<(), FeedError> {
        Err(FeedError::Unsupported(
            "post meta writes outside the host".into(),
        ))
    }
    /// get_oembed_response_data_for_url( $url, array( 'width' => $width ) )
    /// for wp_filter_pre_oembed_result(): the rich response's title and
    /// html, or None where it returns false.
    fn local_oembed(&mut self, _url: &[u8], _width: i64) -> Result<Option<LocalOembed>, FeedError> {
        Err(FeedError::Unsupported("oEmbed for local URLs".into()))
    }
    /// wp_enqueue_script( $handle ) for a registered core script.
    fn enqueue_script(&mut self, handle: &str) -> Result<(), FeedError> {
        Err(FeedError::Unsupported(format!(
            "wp_enqueue_script( '{handle}' )"
        )))
    }
    /// wp_get_attachment_url( $id ), owned by the theme layer.
    fn attachment_url(&mut self, _id: i64) -> Result<Option<Vec<u8>>, FeedError> {
        Err(FeedError::Unsupported(
            "wp_get_attachment_url outside the theme layer".into(),
        ))
    }
    /// `wp_maybe_enqueue_oembed_host_js` / `wp_oembed_add_host_js`.
    fn enqueue_wp_embed(&mut self) -> Result<(), FeedError> {
        Ok(())
    }
    /// wp_oembed_get( $url, $args ) via wprs-http-client.
    fn oembed_get(
        &mut self,
        _url: &str,
        _width: i64,
        _height: i64,
        _discover: bool,
    ) -> Result<Option<Vec<u8>>, FeedError> {
        Err(FeedError::Unsupported(
            "oEmbed provider requests outside the host".into(),
        ))
    }
    /// Insert or update an `oembed_cache` post when no post ID is in context.
    fn upsert_oembed_cache_post(
        &mut self,
        _cached_post_id: Option<i64>,
        _key_suffix: &str,
        _content: &[u8],
    ) -> Result<(), FeedError> {
        Err(FeedError::Unsupported(
            "oembed_cache post writes outside the host".into(),
        ))
    }
    /// WP_LANG_DIR (`wp-content/languages`), where `.mo` language packs live.
    fn languages_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
}
