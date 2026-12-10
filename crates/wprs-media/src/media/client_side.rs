//! WordPress 7.2 client-side media processing & cross-origin isolation helpers
//! (`wp-includes/media.php` & `wp-includes/deprecated.php`).
//!
//! Ports:
//! - `wp_is_client_side_media_processing_enabled()`
//! - `wp_set_client_side_media_processing_flag()`
//! - `wp_get_chromium_major_version()`
//! - `wp_is_document_isolation_policy_supported()` (`@since 7.2.0`)
//! - `wp_set_up_cross_origin_isolation()` (`@since 7.2.0`)
//! - `wp_get_media_library_mode()` (`@since 7.2.0`)
//! - `_wp_get_client_side_media_image_settings()` (`@since 7.2.0`)
//! - `wp_get_media_library_upload_settings()` (`@since 7.2.0`)
//! - `_wp_enqueue_media_upload_pipeline_script()` (`@since 7.2.0`)
//! - `wp_send_document_isolation_policy_header()` (`@since 7.2.0`)
//! - `wp_add_crossorigin_attributes()` (`@deprecated 7.2.0` no-op)

use crate::MediaError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// HTTP header name sent by `wp_send_document_isolation_policy_header()`.
pub const DOCUMENT_ISOLATION_POLICY_HEADER_NAME: &str = "Document-Isolation-Policy";

/// HTTP header value sent by `wp_send_document_isolation_policy_header()`.
pub const DOCUMENT_ISOLATION_POLICY_HEADER_VALUE: &str = "isolate-and-credentialless";

/// Minimum Chromium major version that honors `Document-Isolation-Policy`.
pub const MIN_CHROMIUM_DIP_VERSION: u32 = 137;

/// Default `big_image_size_threshold` value (pixels).
pub const DEFAULT_BIG_IMAGE_SIZE_THRESHOLD: u32 = 2560;

/// Default `image_max_bit_depth` value for client-side media processing.
pub const DEFAULT_IMAGE_MAX_BIT_DEPTH: u32 = 16;

/// Filter hook for `wp_is_client_side_media_processing_enabled()`.
pub const FILTER_CLIENT_SIDE_MEDIA_PROCESSING_ENABLED: &str =
    "wp_client_side_media_processing_enabled";

/// Filter hook for preserving animation in client-generated image sub-sizes (`@since 7.2.0`).
pub const FILTER_GENERATE_ANIMATED_IMAGE_SUBSIZES: &str = "wp_generate_animated_image_subsizes";

/// Shared pipeline script handle (`@since 7.2.0`).
pub const MEDIA_UPLOAD_PIPELINE_SCRIPT_HANDLE: &str = "media-upload-pipeline";

/// Media frame upload integration script handle (`@since 7.2.0`).
pub const MEDIA_FRAME_UPLOAD_SCRIPT_HANDLE: &str = "media-frame-upload";

/// "Add New Media File" screen upload integration script handle (`@since 7.2.0`).
pub const MEDIA_NEW_UPLOAD_SCRIPT_HANDLE: &str = "media-new-upload";

/// Default secure-context check inside `wp_is_client_side_media_processing_enabled()`.
///
/// SharedArrayBuffer requires a secure context: HTTPS, `localhost`, or `*.localhost`.
/// Any port suffix on `HTTP_HOST` is stripped before comparison.
pub fn is_secure_context_for_client_side_media(is_ssl: bool, http_host: Option<&str>) -> bool {
    if is_ssl {
        return true;
    }
    let host = http_host
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    host == "localhost" || host.ends_with(".localhost")
}

/// `wp_is_client_side_media_processing_enabled()` with a callback representing
/// the `wp_client_side_media_processing_enabled` filter.
pub fn wp_is_client_side_media_processing_enabled<F>(
    is_ssl: bool,
    http_host: Option<&str>,
    filter: F,
) -> bool
where
    F: FnOnce(bool) -> bool,
{
    let default = is_secure_context_for_client_side_media(is_ssl, http_host);
    filter(default)
}

/// `wp_get_chromium_major_version()`: extracts the major Chromium version from
/// a `User-Agent` header (`#Chrome/(\d+)#`), matching Chrome, Edge, Opera, Brave.
pub fn wp_get_chromium_major_version(user_agent: Option<&str>) -> Option<u32> {
    let ua = user_agent?;
    if ua.is_empty() {
        return None;
    }
    let idx = ua.find("Chrome/")?;
    let rest = &ua[idx + "Chrome/".len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u32>().ok()
}

/// `wp_is_document_isolation_policy_supported()` (`@since 7.2.0`):
/// true when the request's browser is Chromium 137 or newer.
pub fn wp_is_document_isolation_policy_supported(user_agent: Option<&str>) -> bool {
    wp_get_chromium_major_version(user_agent).is_some_and(|v| v >= MIN_CHROMIUM_DIP_VERSION)
}

/// `wp_send_document_isolation_policy_header()` (`@since 7.2.0`):
/// returns the `Document-Isolation-Policy` header tuple when headers have not
/// yet been sent and the browser supports Document-Isolation-Policy.
pub fn wp_send_document_isolation_policy_header(
    headers_sent: bool,
    user_agent: Option<&str>,
) -> Option<(&'static str, &'static str)> {
    if headers_sent || !wp_is_document_isolation_policy_supported(user_agent) {
        return None;
    }
    Some((
        DOCUMENT_ISOLATION_POLICY_HEADER_NAME,
        DOCUMENT_ISOLATION_POLICY_HEADER_VALUE,
    ))
}

/// Media Library display mode (`'grid'` or `'list'`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaLibraryMode {
    #[default]
    Grid,
    List,
}

impl MediaLibraryMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::List => "list",
        }
    }
}

/// `wp_get_media_library_mode()` (`@since 7.2.0`):
/// replicates `wp-admin/upload.php` mode resolution without mutating user options.
///
/// - Valid `$_GET['mode']` (`"grid"` or `"list"`) wins.
/// - Otherwise valid saved `media_library_mode` user option (`"grid"` or `"list"`) wins.
/// - Otherwise PHP truthiness fallback: falsey (`None`, `""`, `"0"`) resolves to `Grid`,
///   any other truthy saved value resolves to `List`.
pub fn wp_get_media_library_mode(
    query_mode: Option<&str>,
    saved_user_option: Option<&str>,
) -> MediaLibraryMode {
    if let Some(mode) = query_mode {
        match mode {
            "grid" => return MediaLibraryMode::Grid,
            "list" => return MediaLibraryMode::List,
            _ => {}
        }
    }
    match saved_user_option {
        Some("grid") => MediaLibraryMode::Grid,
        Some("list") => MediaLibraryMode::List,
        None | Some("") | Some("0") => MediaLibraryMode::Grid,
        Some(_) => MediaLibraryMode::List,
    }
}

/// Request/screen state evaluated by `wp_set_up_cross_origin_isolation()`.
#[derive(Debug, Clone, Default)]
pub struct CrossOriginIsolationContext<'a> {
    /// Result of `wp_is_client_side_media_processing_enabled()`.
    pub client_side_enabled: bool,
    /// `get_current_screen()->id` (e.g. `"media"`, `"upload"`, `"site-editor"`, `"widgets"`, `"post"`).
    pub screen_id: Option<&'a str>,
    /// `get_current_screen()->is_block_editor()`.
    pub is_block_editor: bool,
    /// `wp_use_widgets_block_editor()`.
    pub use_widgets_block_editor: bool,
    /// Resolved `wp_get_media_library_mode()`.
    pub media_library_mode: MediaLibraryMode,
    /// Global `$pagenow` (e.g. `"site-editor.php"`).
    pub pagenow: Option<&'a str>,
    /// `wp_is_block_theme()`.
    pub is_block_theme: bool,
    /// `$_GET['p']` on `site-editor.php`.
    pub site_editor_path: Option<&'a str>,
    /// `$_GET['action']`.
    pub action_param: Option<&'a str>,
    /// `current_user_can( 'upload_files' )`.
    pub can_upload_files: bool,
    /// `$_SERVER['HTTP_USER_AGENT']`.
    pub user_agent: Option<&'a str>,
    /// `headers_sent()`.
    pub headers_sent: bool,
}

/// `wp_set_up_cross_origin_isolation()` (`@since 7.1.0`, `@since 7.2.0`):
/// returns `true` when the `Document-Isolation-Policy: isolate-and-credentialless`
/// header should be emitted for this screen/request.
pub fn should_set_up_cross_origin_isolation(ctx: &CrossOriginIsolationContext<'_>) -> bool {
    if !ctx.client_side_enabled {
        return false;
    }

    let Some(screen_id) = ctx.screen_id else {
        return false;
    };

    let is_media_screen = screen_id == "media"
        || (screen_id == "upload" && ctx.media_library_mode == MediaLibraryMode::Grid);

    if !is_media_screen
        && !ctx.is_block_editor
        && screen_id != "site-editor"
        && !(screen_id == "widgets" && ctx.use_widgets_block_editor)
    {
        return false;
    }

    // Classic-theme site-editor home route shows a same-origin preview iframe
    // whose contentDocument must remain accessible.
    if ctx.pagenow == Some("site-editor.php")
        && !ctx.is_block_theme
        && matches!(ctx.site_editor_path, None | Some("/"))
    {
        return false;
    }

    // Third-party page builder override via a custom `action` query param.
    if !is_media_screen && ctx.action_param.is_some_and(|action| action != "edit") {
        return false;
    }

    if !ctx.can_upload_files {
        return false;
    }

    wp_send_document_isolation_policy_header(ctx.headers_sent, ctx.user_agent).is_some()
}

/// Guard inside `_wp_enqueue_media_upload_pipeline_script()` (`@since 7.2.0`).
pub fn should_enqueue_media_upload_pipeline_script(
    client_side_enabled: bool,
    user_agent: Option<&str>,
    is_cross_origin_isolated_request: bool,
) -> bool {
    client_side_enabled
        && wp_is_document_isolation_policy_supported(user_agent)
        && is_cross_origin_isolated_request
}

/// Inline scripts added to `wp-block-editor` by `wp_set_client_side_media_processing_flag()`.
pub fn client_side_media_block_editor_inline_scripts(
    client_side_enabled: bool,
    user_agent: Option<&str>,
) -> Vec<&'static str> {
    if !client_side_enabled {
        return Vec::new();
    }
    let mut scripts = vec!["window.__clientSideMediaProcessing = true;"];
    if wp_is_document_isolation_policy_supported(user_agent) {
        scripts.push("window.__documentIsolationPolicy = true;");
    }
    scripts
}

/// Single registered image sub-size descriptor shared with the client pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientSideImageSize {
    pub width: u32,
    pub height: u32,
    /// `bool` or `[x_pos, y_pos]` tuple array matching `wp_get_registered_image_subsizes()`.
    pub crop: serde_json::Value,
}

/// `_wp_get_client_side_media_image_settings()` (`@since 7.2.0`):
/// snake_case settings exposed on the REST API index and consumed by
/// `wp_get_media_library_upload_settings()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientSideMediaImageSettings {
    pub image_sizes: BTreeMap<String, ClientSideImageSize>,
    pub image_size_threshold: u32,
    pub image_strip_meta: bool,
    pub image_max_bit_depth: u32,
    pub generate_animated_image_subsizes: bool,
}

impl Default for ClientSideMediaImageSettings {
    fn default() -> Self {
        Self {
            image_sizes: BTreeMap::new(),
            image_size_threshold: DEFAULT_BIG_IMAGE_SIZE_THRESHOLD,
            image_strip_meta: true,
            image_max_bit_depth: DEFAULT_IMAGE_MAX_BIT_DEPTH,
            generate_animated_image_subsizes: true,
        }
    }
}

impl ClientSideMediaImageSettings {
    /// Build settings by running filter callbacks corresponding to
    /// `big_image_size_threshold`, `image_strip_meta`, `image_max_bit_depth`,
    /// and `wp_generate_animated_image_subsizes`.
    pub fn with_filters<FThresh, FStrip, FDepth, FAnim>(
        image_sizes: BTreeMap<String, ClientSideImageSize>,
        filter_threshold: FThresh,
        filter_strip_meta: FStrip,
        filter_max_bit_depth: FDepth,
        filter_animated_subsizes: FAnim,
    ) -> Self
    where
        FThresh: FnOnce(i64) -> i64,
        FStrip: FnOnce(bool) -> bool,
        FDepth: FnOnce(i64, i64) -> i64,
        FAnim: FnOnce(bool) -> bool,
    {
        let image_size_threshold = filter_threshold(i64::from(DEFAULT_BIG_IMAGE_SIZE_THRESHOLD))
            .clamp(0, i64::from(u32::MAX)) as u32;
        let image_strip_meta = filter_strip_meta(true);
        let depth_default = i64::from(DEFAULT_IMAGE_MAX_BIT_DEPTH);
        let image_max_bit_depth =
            filter_max_bit_depth(depth_default, depth_default).clamp(0, i64::from(u32::MAX)) as u32;
        let generate_animated_image_subsizes = filter_animated_subsizes(true);

        Self {
            image_sizes,
            image_size_threshold,
            image_strip_meta,
            image_max_bit_depth,
            generate_animated_image_subsizes,
        }
    }
}

/// `wp_get_media_library_upload_settings()` (`@since 7.2.0`):
/// camelCase settings passed to `window._wpMediaUploadPipelineSettings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaLibraryUploadSettings {
    pub max_upload_file_size: u64,
    pub allowed_mime_types: BTreeMap<String, String>,
    pub all_image_sizes: BTreeMap<String, ClientSideImageSize>,
    pub big_image_size_threshold: u32,
    pub image_strip_meta: bool,
    pub image_max_bit_depth: u32,
    pub generate_animated_image_subsizes: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_block_editor: Option<bool>,
}

impl MediaLibraryUploadSettings {
    /// Construct from `_wp_get_client_side_media_image_settings()`, `wp_max_upload_size()`,
    /// and `get_allowed_mime_types()`.
    pub fn from_image_settings(
        max_upload_size: i64,
        allowed_mime_types: BTreeMap<String, String>,
        image_settings: ClientSideMediaImageSettings,
    ) -> Self {
        Self {
            max_upload_file_size: max_upload_size.max(0) as u64,
            allowed_mime_types,
            all_image_sizes: image_settings.image_sizes,
            big_image_size_threshold: image_settings.image_size_threshold,
            image_strip_meta: image_settings.image_strip_meta,
            image_max_bit_depth: image_settings.image_max_bit_depth,
            generate_animated_image_subsizes: image_settings.generate_animated_image_subsizes,
            is_block_editor: None,
        }
    }
}

/// Builds the inline JavaScript attached `'before'` `media-upload-pipeline`
/// by `_wp_enqueue_media_upload_pipeline_script()` (`@since 7.2.0`).
///
/// Escapes `<` and `>` as `\u003C` / `\u003E` (matching PHP's `JSON_HEX_TAG | JSON_UNESCAPED_SLASHES`).
pub fn build_media_upload_pipeline_inline_script(
    settings: &MediaLibraryUploadSettings,
) -> Result<String, MediaError> {
    let encoded = serde_json::to_string(settings)
        .map_err(|e| MediaError::Io(e.to_string()))?
        .replace('<', "\\u003C")
        .replace('>', "\\u003E");
    Ok(format!(
        "( ( settings ) => {{\n\twindow._wpMediaUploadPipelineSettings = settings;\n}} )( {encoded} );"
    ))
}

/// `wp_add_crossorigin_attributes()` (`@deprecated 7.2.0`):
/// no longer modifies HTML; under `Document-Isolation-Policy: isolate-and-credentialless`,
/// cross-origin resources load without `crossorigin="anonymous"`.
pub fn wp_add_crossorigin_attributes(html: &str) -> &str {
    html
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn secure_context_matches_wp_rules() {
        assert!(is_secure_context_for_client_side_media(true, None));
        assert!(is_secure_context_for_client_side_media(
            false,
            Some("localhost")
        ));
        assert!(is_secure_context_for_client_side_media(
            false,
            Some("LOCALHOST:8080")
        ));
        assert!(is_secure_context_for_client_side_media(
            false,
            Some("site.localhost:3000")
        ));
        assert!(!is_secure_context_for_client_side_media(
            false,
            Some("example.com")
        ));
        assert!(!is_secure_context_for_client_side_media(
            false,
            Some("notlocalhost")
        ));
        assert!(!is_secure_context_for_client_side_media(false, None));

        // Filter override works both ways.
        assert!(!wp_is_client_side_media_processing_enabled(
            true,
            Some("example.com"),
            |_| false
        ));
        assert!(wp_is_client_side_media_processing_enabled(
            false,
            Some("example.com"),
            |_| true
        ));
    }

    #[test]
    fn chromium_version_and_dip_support() {
        let chrome_137 = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/137.0.0.0 Safari/537.36";
        let chrome_136 = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/136.0.7103.93 Safari/537.36";
        let edge_140 =
            "Mozilla/5.0 AppleWebKit/537.36 Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0";
        let firefox = "Mozilla/5.0 (X11; Linux x86_64; rv:138.0) Gecko/20100101 Firefox/138.0";
        let safari = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.4 Safari/605.1.15";

        assert_eq!(wp_get_chromium_major_version(Some(chrome_137)), Some(137));
        assert_eq!(wp_get_chromium_major_version(Some(chrome_136)), Some(136));
        assert_eq!(wp_get_chromium_major_version(Some(edge_140)), Some(140));
        assert_eq!(wp_get_chromium_major_version(Some(firefox)), None);
        assert_eq!(wp_get_chromium_major_version(Some(safari)), None);
        assert_eq!(wp_get_chromium_major_version(None), None);
        assert_eq!(wp_get_chromium_major_version(Some("")), None);

        assert!(wp_is_document_isolation_policy_supported(Some(chrome_137)));
        assert!(wp_is_document_isolation_policy_supported(Some(edge_140)));
        assert!(!wp_is_document_isolation_policy_supported(Some(chrome_136)));
        assert!(!wp_is_document_isolation_policy_supported(Some(firefox)));
        assert!(!wp_is_document_isolation_policy_supported(Some(safari)));

        assert_eq!(
            wp_send_document_isolation_policy_header(false, Some(chrome_137)),
            Some(("Document-Isolation-Policy", "isolate-and-credentialless"))
        );
        assert_eq!(
            wp_send_document_isolation_policy_header(true, Some(chrome_137)),
            None
        );
        assert_eq!(
            wp_send_document_isolation_policy_header(false, Some(firefox)),
            None
        );
    }

    #[test]
    fn media_library_mode_matches_wp_7_2() {
        assert_eq!(
            wp_get_media_library_mode(None, None),
            MediaLibraryMode::Grid
        );
        assert_eq!(
            wp_get_media_library_mode(None, Some("")),
            MediaLibraryMode::Grid
        );
        assert_eq!(
            wp_get_media_library_mode(None, Some("0")),
            MediaLibraryMode::Grid
        );
        assert_eq!(
            wp_get_media_library_mode(None, Some("grid")),
            MediaLibraryMode::Grid
        );
        assert_eq!(
            wp_get_media_library_mode(None, Some("list")),
            MediaLibraryMode::List
        );
        // Truthy unknown saved value falls back to list, matching upload.php.
        assert_eq!(
            wp_get_media_library_mode(None, Some("custom")),
            MediaLibraryMode::List
        );
        // Valid query param overrides saved option.
        assert_eq!(
            wp_get_media_library_mode(Some("grid"), Some("list")),
            MediaLibraryMode::Grid
        );
        assert_eq!(
            wp_get_media_library_mode(Some("list"), Some("grid")),
            MediaLibraryMode::List
        );
        // Invalid query param falls back to saved option.
        assert_eq!(
            wp_get_media_library_mode(Some("invalid"), Some("grid")),
            MediaLibraryMode::Grid
        );
    }

    #[test]
    fn cross_origin_isolation_screen_rules() {
        let chrome_137 = Some("Chrome/137.0.0.0");
        let base = CrossOriginIsolationContext {
            client_side_enabled: true,
            screen_id: Some("media"),
            can_upload_files: true,
            user_agent: chrome_137,
            ..Default::default()
        };
        // "Add New Media File" screen (`media`) is isolated in 7.2.
        assert!(should_set_up_cross_origin_isolation(&base));

        // Media Library (`upload`) is isolated in grid mode, not list mode.
        let mut upload_grid = base.clone();
        upload_grid.screen_id = Some("upload");
        upload_grid.media_library_mode = MediaLibraryMode::Grid;
        assert!(should_set_up_cross_origin_isolation(&upload_grid));

        let mut upload_list = upload_grid.clone();
        upload_list.media_library_mode = MediaLibraryMode::List;
        assert!(!should_set_up_cross_origin_isolation(&upload_list));

        // Media screens ignore custom `action` query param; block editor skips custom `action`.
        let mut media_with_action = base.clone();
        media_with_action.action_param = Some("custom");
        assert!(should_set_up_cross_origin_isolation(&media_with_action));

        let mut block_editor_custom = base.clone();
        block_editor_custom.screen_id = Some("post");
        block_editor_custom.is_block_editor = true;
        block_editor_custom.action_param = Some("elementor");
        assert!(!should_set_up_cross_origin_isolation(&block_editor_custom));

        block_editor_custom.action_param = Some("edit");
        assert!(should_set_up_cross_origin_isolation(&block_editor_custom));

        // Classic-theme site-editor home route is skipped, sub-routes allowed.
        let mut classic_se = base.clone();
        classic_se.screen_id = Some("site-editor");
        classic_se.pagenow = Some("site-editor.php");
        classic_se.is_block_theme = false;
        classic_se.site_editor_path = None;
        assert!(!should_set_up_cross_origin_isolation(&classic_se));
        classic_se.site_editor_path = Some("/");
        assert!(!should_set_up_cross_origin_isolation(&classic_se));
        classic_se.site_editor_path = Some("/pattern");
        assert!(should_set_up_cross_origin_isolation(&classic_se));
        classic_se.site_editor_path = None;
        classic_se.is_block_theme = true;
        assert!(should_set_up_cross_origin_isolation(&classic_se));

        // Block widgets screen requires use_widgets_block_editor.
        let mut widgets = base.clone();
        widgets.screen_id = Some("widgets");
        widgets.use_widgets_block_editor = false;
        assert!(!should_set_up_cross_origin_isolation(&widgets));
        widgets.use_widgets_block_editor = true;
        assert!(should_set_up_cross_origin_isolation(&widgets));

        // Missing capability blocks isolation.
        let mut no_cap = base.clone();
        no_cap.can_upload_files = false;
        assert!(!should_set_up_cross_origin_isolation(&no_cap));
    }

    #[test]
    fn client_side_settings_and_inline_script() {
        let mut sizes = BTreeMap::new();
        sizes.insert(
            "thumbnail".into(),
            ClientSideImageSize {
                width: 150,
                height: 150,
                crop: json!(true),
            },
        );
        let img_settings = ClientSideMediaImageSettings::with_filters(
            sizes,
            |_| 2048,
            |_| false,
            |_, _| 8,
            |_| false,
        );
        assert_eq!(img_settings.image_size_threshold, 2048);
        assert!(!img_settings.image_strip_meta);
        assert_eq!(img_settings.image_max_bit_depth, 8);
        assert!(!img_settings.generate_animated_image_subsizes);

        let mut mimes = BTreeMap::new();
        mimes.insert("jpg|jpeg|jpe".into(), "image/jpeg".into());
        let mut upload_settings =
            MediaLibraryUploadSettings::from_image_settings(10_485_760, mimes, img_settings);
        upload_settings.is_block_editor = Some(true);

        let script = build_media_upload_pipeline_inline_script(&upload_settings).unwrap();
        assert!(script.contains("window._wpMediaUploadPipelineSettings = settings;"));
        assert!(script.contains("\"generateAnimatedImageSubsizes\":false"));
        assert!(script.contains("\"bigImageSizeThreshold\":2048"));
        assert!(script.contains("\"isBlockEditor\":true"));
        assert!(!script.contains("</script>"));

        assert!(should_enqueue_media_upload_pipeline_script(
            true,
            Some("Chrome/137.0.0.0"),
            true
        ));
        assert!(!should_enqueue_media_upload_pipeline_script(
            true,
            Some("Chrome/137.0.0.0"),
            false
        ));
        assert!(!should_enqueue_media_upload_pipeline_script(
            true,
            Some("Firefox/138.0"),
            true
        ));

        assert_eq!(
            client_side_media_block_editor_inline_scripts(true, Some("Chrome/137.0.0.0")),
            vec![
                "window.__clientSideMediaProcessing = true;",
                "window.__documentIsolationPolicy = true;",
            ]
        );
        assert_eq!(
            client_side_media_block_editor_inline_scripts(true, Some("Firefox/138.0")),
            vec!["window.__clientSideMediaProcessing = true;"]
        );
        assert!(
            client_side_media_block_editor_inline_scripts(false, Some("Chrome/137.0.0.0"))
                .is_empty()
        );

        // Deprecated helper returns unmodified HTML.
        let html = "<img src=\"https://cdn.example/a.jpg\">";
        assert_eq!(wp_add_crossorigin_attributes(html), html);
    }
}
