//! kses.php::safecss_filter_attr, translated with its filters and the
//! recursive function-stripping test.
use crate::protocols::{self, ProtocolContext, ProtocolError};
use std::collections::HashSet;
use std::sync::LazyLock;
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value, pcre};

static DEFAULT_SAFE_STYLE_SET: LazyLock<HashSet<&'static [u8]>> =
    LazyLock::new(|| SAFE_STYLE_CSS.iter().map(|s| s.as_bytes()).collect());

const SAFE_STYLE_CSS: &[&str] = &[
    "background",
    "background-color",
    "background-image",
    "background-position",
    "background-repeat",
    "background-size",
    "background-attachment",
    "background-blend-mode",
    "background-clip",
    "-webkit-background-clip",
    "-webkit-text-fill-color",
    "border",
    "border-radius",
    "border-width",
    "border-color",
    "border-style",
    "border-right",
    "border-right-color",
    "border-right-style",
    "border-right-width",
    "border-bottom",
    "border-bottom-color",
    "border-bottom-left-radius",
    "border-bottom-right-radius",
    "border-bottom-style",
    "border-bottom-width",
    "border-bottom-right-radius",
    "border-bottom-left-radius",
    "border-left",
    "border-left-color",
    "border-left-style",
    "border-left-width",
    "border-top",
    "border-top-color",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-top-style",
    "border-top-width",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-spacing",
    "border-collapse",
    "caption-side",
    "columns",
    "column-count",
    "column-fill",
    "column-gap",
    "column-rule",
    "column-span",
    "column-width",
    "display",
    "color",
    "filter",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-variant",
    "font-weight",
    "letter-spacing",
    "line-height",
    "text-align",
    "text-decoration",
    "text-indent",
    "text-shadow",
    "text-transform",
    "white-space",
    "height",
    "min-height",
    "max-height",
    "width",
    "min-width",
    "max-width",
    "margin",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "margin-top",
    "margin-block-start",
    "margin-block-end",
    "margin-inline-start",
    "margin-inline-end",
    "padding",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "padding-top",
    "padding-block-start",
    "padding-block-end",
    "padding-inline-start",
    "padding-inline-end",
    "flex",
    "flex-basis",
    "flex-direction",
    "flex-flow",
    "flex-grow",
    "flex-shrink",
    "flex-wrap",
    "gap",
    "column-gap",
    "row-gap",
    "grid-template-columns",
    "grid-auto-columns",
    "grid-column-start",
    "grid-column-end",
    "grid-column",
    "grid-column-gap",
    "grid-template-rows",
    "grid-auto-rows",
    "grid-row-start",
    "grid-row-end",
    "grid-row",
    "grid-row-gap",
    "grid-gap",
    "justify-content",
    "justify-items",
    "justify-self",
    "align-content",
    "align-items",
    "align-self",
    "clear",
    "cursor",
    "direction",
    "float",
    "list-style-type",
    "object-fit",
    "object-position",
    "opacity",
    "overflow",
    "vertical-align",
    "writing-mode",
    "position",
    "top",
    "right",
    "bottom",
    "left",
    "z-index",
    "box-shadow",
    "aspect-ratio",
    "container-type",
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "color-interpolation",
    "color-interpolation-filters",
    "paint-order",
    "stop-color",
    "stop-opacity",
    "flood-color",
    "flood-opacity",
    "lighting-color",
    "marker",
    "marker-end",
    "marker-mid",
    "marker-start",
    "clip-path",
    "clip-rule",
    "mask",
    "mask-type",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "x",
    "y",
    "d",
    "alignment-baseline",
    "baseline-shift",
    "dominant-baseline",
    "glyph-orientation-horizontal",
    "glyph-orientation-vertical",
    "text-anchor",
    "unicode-bidi",
    "word-spacing",
    "font-size-adjust",
    "font-stretch",
    "color-rendering",
    "image-rendering",
    "shape-rendering",
    "text-rendering",
    "vector-effect",
    "transform",
    "transform-origin",
    "pointer-events",
    "visibility",
    "anchor-name",
    "anchor-scope",
    "position-anchor",
    "position-area",
    "position-try",
    "position-try-fallbacks",
    "position-try-order",
    "position-visibility",
    // Custom CSS properties.
    "--*",
];

const URL_DATA_TYPES: &[&str] = &[
    "background",
    "background-image",
    "cursor",
    "filter",
    "list-style",
    "list-style-image",
    "clip-path",
    "fill",
    "marker",
    "marker-end",
    "marker-mid",
    "marker-start",
    "mask",
    "stroke",
];

const GRADIENT_DATA_TYPES: &[&str] = &["background", "background-image"];

const FUNCTIONS: &[u8] = b"/\\b(?:var|calc|min|max|minmax|clamp|repeat|matrix|matrix3d|perspective|rotate|rotate3d|rotateX|rotateY|rotateZ|scale|scale3d|scaleX|scaleY|scaleZ|skew|skewX|skewY|translate|translate3d|translateX|translateY|translateZ|circle|ellipse|inset|path|polygon|rect|shape|xywh)(\\((?:[^()]|(?1))*\\))/";

fn pcre_error(_: pcre::PcreError) -> ProtocolError {
    ProtocolError("safecss_filter_attr PCRE failure")
}

fn list(values: &[&str]) -> PhpArray {
    let mut array = PhpArray::new();
    for (index, value) in values.iter().enumerate() {
        array.insert(
            Key::Int(index as i64),
            Value::String(value.as_bytes().to_vec()),
        );
    }
    array
}

/// kses.php::safecss_filter_attr.
pub fn safecss_filter_attr<C: ProtocolContext>(
    ctx: &mut C,
    css: &[u8],
) -> Result<Vec<u8>, ProtocolError> {
    let has_null_or_ctrl = css.iter().any(|&b| b < 0x20 || b == b'\\');
    let css: std::borrow::Cow<'_, [u8]> = if has_null_or_ctrl {
        let stripped = protocols::no_null(css, true);
        std::borrow::Cow::Owned(
            stripped
                .into_iter()
                .filter(|byte| !matches!(byte, b'\n' | b'\r' | b'\t'))
                .collect(),
        )
    } else {
        std::borrow::Cow::Borrowed(css)
    };
    let mut allowed_protocols_cache: Option<PhpArray> = None;
    // Trigger kses_allowed_protocols observation/validation identically to wp_allowed_protocols().
    let _ = protocols::allowed_protocols_ref(ctx)?;
    let custom_allowed: Option<Vec<Vec<u8>>> = if !ctx.hooks().observes_filter("safe_style_css") {
        ctx.hooks().record_unobserved_filter("safe_style_css");
        None
    } else {
        let allowed = apply_filters(
            ctx,
            "safe_style_css",
            Value::Array(list(SAFE_STYLE_CSS)),
            &[],
        );
        let list_out = match allowed {
            Value::Array(values) => {
                let mut out = Vec::with_capacity(values.len());
                for (_, value) in values.iter() {
                    match value {
                        Value::String(value) => out.push(value.clone()),
                        _ => return Err(ProtocolError("non-string safe_style_css entry")),
                    }
                }
                out
            }
            Value::Null | Value::Bool(false) => Vec::new(),
            _ => return Err(ProtocolError("non-array safe_style_css result")),
        };
        if list_out.is_empty() {
            return Ok(css.into_owned());
        }
        Some(list_out)
    };
    let contains = |list: &[&str], name: &[u8]| list.iter().any(|item| item.as_bytes() == name);
    let mut custom_allowed = custom_allowed;
    let mut out = Vec::with_capacity(css.len());
    for raw_item in protocols::trim(&css).split(|byte| *byte == b';') {
        if raw_item.is_empty() {
            continue;
        }
        let css_item = protocols::trim(raw_item);
        let mut css_test_string: std::borrow::Cow<'_, [u8]> = std::borrow::Cow::Borrowed(css_item);
        let mut found = false;
        let mut url_attr = false;
        let mut gradient_attr = false;
        let mut is_custom_var = false;
        let mut value_part: &[u8] = b"";
        if let Some(colon) = wprs_php::find_byte(css_item, b':') {
            let selector = protocols::trim(&css_item[..colon]);
            value_part = &css_item[colon + 1..];
            let valid_custom_var = selector.len() > 2
                && selector.starts_with(b"--")
                && selector[2..]
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
            if let Some(allowed_attr) = custom_allowed.as_mut() {
                let has_wildcard = allowed_attr.iter().any(|item| item == b"--*");
                if has_wildcard && valid_custom_var {
                    allowed_attr.push(selector.to_vec());
                    is_custom_var = true;
                }
                if allowed_attr.iter().any(|item| item.as_slice() == selector) {
                    found = true;
                    url_attr = contains(URL_DATA_TYPES, selector);
                    gradient_attr = contains(GRADIENT_DATA_TYPES, selector);
                }
            } else {
                if valid_custom_var {
                    is_custom_var = true;
                    found = true;
                } else if DEFAULT_SAFE_STYLE_SET.contains(selector) {
                    found = true;
                    url_attr = contains(URL_DATA_TYPES, selector);
                    gradient_attr = contains(GRADIENT_DATA_TYPES, selector);
                }
            }
            if is_custom_var {
                let css_value = protocols::trim(value_part);
                url_attr = css_value.starts_with(b"url(");
                gradient_attr = wprs_php::contains_bytes(css_value, b"-gradient(");
            }
        } else {
            found = true;
        }
        if found
            && url_attr
            && value_part
                .windows(4)
                .any(|w| w.eq_ignore_ascii_case(b"url("))
        {
            if allowed_protocols_cache.is_none() {
                allowed_protocols_cache = Some(protocols::allowed_protocols_ref(ctx)?.clone());
            }
            let allowed_protocols = allowed_protocols_cache.as_ref().expect("set");
            let matches =
                pcre::preg_match_all(b"/url\\([^)]+\\)/i", value_part).map_err(pcre_error)?;
            for groups in matches {
                let Some((start, end)) = groups[0] else {
                    continue;
                };
                let url_match = &value_part[start..end];
                let pieces =
                    pcre::preg_match(b"/^url\\(\\s*(['\"]?)(.*)(\\g1)\\s*\\)$/i", url_match)
                        .map_err(pcre_error)?;
                let inner = pieces
                    .as_ref()
                    .and_then(|groups| groups.get(2).copied().flatten())
                    .map(|(s, e)| &url_match[s..e])
                    .unwrap_or_default();
                if inner.is_empty() || inner == b"0" {
                    found = false;
                    break;
                }
                let url = protocols::trim(inner);
                if url.is_empty()
                    || url == b"0"
                    || protocols::bad_protocol(url, allowed_protocols)? != url
                {
                    found = false;
                    break;
                }
                css_test_string =
                    std::borrow::Cow::Owned(replace_all(&css_test_string, url_match, b""));
            }
        }
        if found && gradient_attr && wprs_php::contains_bytes(&css_test_string, b"-gradient(") {
            let matches = pcre::preg_match_all(
                b"/(?:repeating-)?(?:linear|radial|conic)-gradient\\((?:[^()]|\\([^()]*\\))*\\)/",
                &css_test_string,
            )
            .map_err(pcre_error)?;
            let found_matches: Vec<Vec<u8>> = matches
                .iter()
                .filter_map(|groups| groups[0].map(|(s, e)| css_test_string[s..e].to_vec()))
                .collect();
            for gradient in found_matches {
                css_test_string =
                    std::borrow::Cow::Owned(replace_all(&css_test_string, &gradient, b""));
            }
        }
        if found {
            let needs_regex = css_test_string
                .iter()
                .any(|&b| matches!(b, b'\\' | b'(' | b'&' | b'=' | b'}' | b'/'));
            let (allow, stripped) = if !needs_regex {
                (true, css_test_string)
            } else {
                let Ok((stripped, _)) = pcre::preg_replace(FUNCTIONS, b"", &css_test_string, None)
                else {
                    continue;
                };
                let allow = pcre::preg_match(b"%[\\\\(&=}]|/\\*%", &stripped)
                    .map_err(pcre_error)?
                    .is_none();
                (allow, std::borrow::Cow::Owned(stripped))
            };
            let allow = if !ctx.hooks().observes_filter("safecss_filter_attr_allow_css") {
                ctx.hooks()
                    .record_unobserved_filter("safecss_filter_attr_allow_css");
                allow
            } else {
                apply_filters(
                    ctx,
                    "safecss_filter_attr_allow_css",
                    Value::Bool(allow),
                    &[Value::String(stripped.into_owned())],
                )
                .to_bool()
            };
            if allow {
                if !out.is_empty() {
                    out.push(b';');
                }
                out.extend_from_slice(css_item);
            }
        }
    }
    Ok(out)
}

/// PHP str_replace with a single non-empty search string.
fn replace_all(subject: &[u8], search: &[u8], replace: &[u8]) -> Vec<u8> {
    if search.is_empty() {
        return subject.to_vec();
    }
    let mut out = Vec::with_capacity(subject.len());
    let mut at = 0;
    while at < subject.len() {
        if subject[at..].starts_with(search) {
            out.extend_from_slice(replace);
            at += search.len();
        } else {
            out.push(subject[at]);
            at += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocols::{ProtocolContext, ProtocolState};
    use wprs_hooks::{HookContext, Hooks};

    #[derive(Default)]
    struct TestCtx {
        hooks: Hooks<Self>,
        protocols: ProtocolState,
    }

    impl HookContext for TestCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    impl ProtocolContext for TestCtx {
        fn protocol_state(&mut self) -> &mut ProtocolState {
            &mut self.protocols
        }
    }

    #[test]
    fn safecss_blocks_uppercase_url_in_gradient_and_strips_control_chars() {
        let mut ctx = TestCtx::default();
        let out = safecss_filter_attr(
            &mut ctx,
            b"background-image: linear-gradient(red, URL(javascript:alert(1)))",
        )
        .unwrap();
        assert!(
            out.is_empty(),
            "uppercase URL() inside gradient must be rejected: {}",
            String::from_utf8_lossy(&out)
        );
        let ctrl = safecss_filter_attr(&mut ctx, b"background-image: u\x0crl(javascript:alert(1))")
            .unwrap();
        assert!(
            ctrl.is_empty(),
            "control-char obfuscated url() must be rejected: {}",
            String::from_utf8_lossy(&ctrl)
        );
    }

    #[test]
    fn wp72_allows_text_shadow_background_clip_and_anchor_positioning() {
        let mut ctx = TestCtx::default();
        let text_shadow = safecss_filter_attr(
            &mut ctx,
            b"text-shadow: 2px 2px 4px #000000; text-shadow: var(--wp--preset--text-shadow--light)",
        )
        .unwrap();
        assert_eq!(
            text_shadow,
            b"text-shadow: 2px 2px 4px #000000;text-shadow: var(--wp--preset--text-shadow--light)"
        );

        let bg_clip = safecss_filter_attr(
            &mut ctx,
            b"background-clip: text; -webkit-background-clip: text; -webkit-text-fill-color: transparent",
        )
        .unwrap();
        assert_eq!(
            bg_clip,
            b"background-clip: text;-webkit-background-clip: text;-webkit-text-fill-color: transparent"
        );

        let anchor = safecss_filter_attr(
            &mut ctx,
            b"anchor-name: --my-anchor; position-anchor: --my-anchor; position-area: bottom; position-try-fallbacks: flip-block; position-visibility: anchors-visible",
        )
        .unwrap();
        assert_eq!(
            anchor,
            b"anchor-name: --my-anchor;position-anchor: --my-anchor;position-area: bottom;position-try-fallbacks: flip-block;position-visibility: anchors-visible"
        );
    }
}
