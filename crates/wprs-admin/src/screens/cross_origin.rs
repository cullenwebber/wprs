//! Client-side media processing in wp-admin (wp-includes/media.php, 7.1):
//! wp_is_client_side_media_processing_enabled, wp_get_chromium_major_version,
//! wp_set_up_cross_origin_isolation's output buffer
//! (wp_add_crossorigin_attributes) and the cross-origin pass over
//! wp_print_media_templates' output (media-template.php).
use super::page::lossy;
use crate::Ctx;
use wprs_html::tag_processor::{Attribute, AttributeValue, Query, TagProcessor};

/// wp_is_client_side_media_processing_enabled() for a plain-HTTP request:
/// a `localhost` or `*.localhost` Host. Callers have checked that the
/// `wp_client_side_media_processing_enabled` filter has no callbacks.
pub(crate) fn enabled(ctx: &Ctx) -> bool {
    let host = lossy(&ctx.request_host).to_ascii_lowercase();
    // strtok( $host, ':' ): the part before the first colon.
    let host = host.split(':').find(|part| !part.is_empty()).unwrap_or("");
    host == "localhost" || host.ends_with(".localhost")
}

/// wp_get_chromium_major_version(): `Chrome/(\d+)` in the User-Agent.
pub(crate) fn chromium_major_version(ctx: &Ctx) -> Option<i64> {
    let ua = lossy(ctx.user_agent.as_ref()?);
    if ua.is_empty() {
        return None;
    }
    let mut rest = ua.as_str();
    while let Some(at) = rest.find("Chrome/") {
        let after = &rest[at + 7..];
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            // (int) of a digit run that overflows saturates, as PHP's does.
            return Some(digits.parse::<i64>().unwrap_or(i64::MAX));
        }
        rest = after;
    }
    None
}

/// wp_set_client_side_media_processing_flag().
pub(crate) fn set_client_side_media_processing_flag(
    ctx: &Ctx,
    scripts: &mut wprs_scripts::Dependencies,
) {
    if !enabled(ctx) {
        return;
    }
    scripts.add_inline_script(
        "wp-block-editor",
        "window.__clientSideMediaProcessing = true;",
        false,
    );
    if chromium_major_version(ctx).is_some_and(|v| v >= 137) {
        scripts.add_inline_script(
            "wp-block-editor",
            "window.__documentIsolationPolicy = true;",
            false,
        );
    }
}

pub(crate) const DOCUMENT_ISOLATION_POLICY_HEADER: (&str, &str) =
    ("Document-Isolation-Policy", "isolate-and-credentialless");

/// wp_start_cross_origin_isolation_output_buffer(): whether Chromium >= 137
/// installs the output buffer callback.
pub(crate) fn should_start_cross_origin_isolation_output_buffer(ctx: &Ctx) -> bool {
    chromium_major_version(ctx).is_some_and(|v| v >= 137)
}

/// Output buffer callback installed by
/// wp_start_cross_origin_isolation_output_buffer().
pub(crate) fn apply_cross_origin_isolation_output_buffer(
    ctx: &Ctx,
    site_url: &[u8],
    html: &[u8],
) -> (Option<(&'static str, &'static str)>, Vec<u8>) {
    if !should_start_cross_origin_isolation_output_buffer(ctx) {
        return (None, html.to_vec());
    }
    (
        Some(DOCUMENT_ISOLATION_POLICY_HEADER),
        add_crossorigin_attributes(site_url, html),
    )
}

/// wpview_media_sandbox_styles() (`wp-includes/media.php`).
pub(crate) fn wpview_media_sandbox_styles(ctx: &mut Ctx) -> Result<Vec<String>, String> {
    let version = "ver=7.2";
    let mediaelement = crate::login::includes_url(
        ctx,
        &format!("js/mediaelement/mediaelementplayer-legacy.min.css?{version}"),
    )?;
    let wpmediaelement = crate::login::includes_url(
        ctx,
        &format!("js/mediaelement/wp-mediaelement.css?{version}"),
    )?;
    Ok(vec![lossy(&mediaelement), lossy(&wpmediaelement)])
}

/// wp_add_crossorigin_attributes( $html ).
pub(crate) fn add_crossorigin_attributes(site_url: &[u8], html: &[u8]) -> Vec<u8> {
    let mut processor = TagProcessor::new(html.to_vec());
    let attributes = |tag: &[u8]| -> Option<&'static [&'static [u8]]> {
        match tag {
            b"AUDIO" => Some(&[b"src"]),
            b"LINK" => Some(&[b"href"]),
            b"SCRIPT" => Some(&[b"src"]),
            b"VIDEO" => Some(&[b"src", b"poster"]),
            b"SOURCE" => Some(&[b"src"]),
            _ => None,
        }
    };
    while processor.next_tag(None) {
        let Some(tag) = processor.get_tag() else {
            continue;
        };
        let Some(names) = attributes(&tag) else {
            continue;
        };
        if processor.get_attribute(b"crossorigin").is_some() {
            continue;
        }
        if tag == b"AUDIO" || tag == b"VIDEO" {
            processor.set_bookmark(b"audio-video-parent");
        }
        processor.set_bookmark(b"resume");
        let mut sought = false;
        let mut is_cross_origin = false;
        for name in names {
            // is_string( $url ): a boolean attribute is `true`, not a string.
            if let Some(Attribute::Value(url)) = processor.get_attribute(name)
                && !url.starts_with(site_url)
                && !url.starts_with(b"/")
            {
                is_cross_origin = true;
            }
            if is_cross_origin {
                break;
            }
        }
        if is_cross_origin {
            if tag == b"SOURCE" {
                sought = processor.seek(b"audio-video-parent");
                if sought {
                    processor
                        .set_attribute(b"crossorigin", AttributeValue::Text(b"anonymous".to_vec()));
                }
            } else {
                processor
                    .set_attribute(b"crossorigin", AttributeValue::Text(b"anonymous".to_vec()));
            }
            if sought {
                processor.seek(b"resume");
                processor.release_bookmark(b"audio-video-parent");
            }
        }
    }
    processor.get_updated_html()
}

/// wp_print_media_templates() with cross-origin isolation enabled: every
/// AUDIO and VIDEO tag inside a `<script type="text/html">` template gets
/// crossorigin="anonymous" unless it has a string crossorigin attribute.
pub(crate) fn media_templates(html: &[u8]) -> Vec<u8> {
    let mut scripts = TagProcessor::new(html.to_vec());
    let query = Query {
        tag_name: Some(b"SCRIPT".to_vec()),
        ..Query::default()
    };
    while scripts.next_tag(Some(&query)) {
        if scripts.get_attribute(b"type") != Some(Attribute::Value(b"text/html".to_vec())) {
            continue;
        }
        let mut template = TagProcessor::new(scripts.get_modifiable_text());
        while template.next_tag(None) {
            if matches!(template.get_tag().as_deref(), Some(b"AUDIO" | b"VIDEO"))
                && !matches!(
                    template.get_attribute(b"crossorigin"),
                    Some(Attribute::Value(_))
                )
            {
                template.set_attribute(b"crossorigin", AttributeValue::Text(b"anonymous".to_vec()));
            }
        }
        let updated = template.get_updated_html();
        scripts.set_modifiable_text(&updated);
    }
    scripts.get_updated_html()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossorigin_only_for_cross_origin_urls() {
        let html = br#"<script src="http://site/a.js"></script><script src="https://cdn/b.js"></script><link href="/c.css"><video src="https://cdn/v.mp4"><source src="x"></video><audio><source src="https://cdn/a.mp3"></audio>"#;
        let out = add_crossorigin_attributes(b"http://site", html);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            r#"<script src="http://site/a.js"></script><script crossorigin="anonymous" src="https://cdn/b.js"></script><link href="/c.css"><video crossorigin="anonymous" src="https://cdn/v.mp4"><source src="x"></video><audio crossorigin="anonymous"><source src="https://cdn/a.mp3"></audio>"#
        );
    }

    #[test]
    fn media_templates_mark_audio_and_video() {
        let html = br#"<script type="text/html" id="t"><audio controls><video crossorigin="use-credentials"><img src="x"></script><script>var a = "<video>";</script>"#;
        let out = media_templates(html);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            r#"<script type="text/html" id="t"><audio crossorigin="anonymous" controls><video crossorigin="use-credentials"><img src="x"></script><script>var a = "<video>";</script>"#
        );
    }
}
