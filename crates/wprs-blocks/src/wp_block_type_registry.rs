//! WP_Block_Type_Registry for core blocks: block.json metadata parsed once
//! per process. Plugin and theme block registration is not ported yet.
use crate::core_blocks::{CORE_BLOCK_JSON, DYNAMIC, WITHOUT_METADATA};
use std::collections::HashMap;
use std::sync::OnceLock;
use wprs_php::{FastBuildHasher, PhpArray, Value};

/// Precomputed boolean block-support flags derived once from immutable `supports`
/// so hot-path block rendering avoids ~15 nested `PhpArray` hash lookups per block.
#[derive(Debug, Clone, Copy, Default)]
pub struct SupportFlags {
    pub custom_css: bool,
    pub experimental_settings: bool,
    pub layout: bool,
    pub position: bool,
    pub dimensions_aspect_ratio: bool,
    pub duotone: bool,
    pub background_image: bool,
    pub background_gradient: bool,
    pub background_clip: bool,
    pub visibility: bool,
    pub interactive: bool,
}

impl SupportFlags {
    fn compute(supports: &PhpArray) -> Self {
        let has = |path: &[&str], default: bool| match array_get(supports, path) {
            Some(Value::Bool(true)) | Some(Value::Array(_)) => true,
            Some(_) => false,
            None => default,
        };
        let skip = |feature_set: &str, feature: &str| match array_get(
            supports,
            &[feature_set, "__experimentalSkipSerialization"],
        ) {
            Some(Value::Array(list)) => list
                .iter()
                .any(|(_, v)| matches!(v, Value::String(s) if s == feature.as_bytes())),
            Some(value) => value.to_bool(),
            None => false,
        };
        let interactivity = array_get(supports, &["interactivity"]);
        let interactive = matches!(interactivity, Some(Value::Bool(true)))
            || array_get(supports, &["interactivity", "interactive"]).is_some_and(|v| {
                !matches!(v, Value::Null | Value::Bool(false) | Value::Int(0))
                    && !matches!(v, Value::String(s) if s.is_empty() || s == b"0")
                    && !matches!(v, Value::Array(a) if a.is_empty())
            });
        let bg_img = has(&["background", "backgroundImage"], false);
        let bg_grad = has(&["background", "gradient"], false);
        let bg_clip = has(&["background", "backgroundClip"], false);
        Self {
            custom_css: has(&["customCSS"], true),
            experimental_settings: has(&["__experimentalSettings"], false),
            layout: has(&["layout"], false) || has(&["__experimentalLayout"], false),
            position: has(&["position"], false),
            dimensions_aspect_ratio: has(&["dimensions", "aspectRatio"], false)
                && !skip("dimensions", "aspectRatio"),
            duotone: has(&["filter", "duotone"], false),
            background_image: bg_img && !skip("background", "backgroundImage"),
            background_gradient: bg_grad && !skip("background", "gradient"),
            background_clip: bg_clip && !skip("background", "backgroundClip"),
            visibility: has(&["visibility"], true),
            interactive,
        }
    }
}

const LEGACY_POST_COMMENTS_SUPPORTS: &str = r#"{"html":false,"align":["wide","full"],"typography":{"fontSize":true,"lineHeight":true,"__experimentalFontStyle":true,"__experimentalFontWeight":true,"__experimentalLetterSpacing":true,"__experimentalTextTransform":true,"__experimentalDefaultControls":{"fontSize":true}},"color":{"gradients":true,"link":true,"__experimentalDefaultControls":{"background":true,"text":true}},"inserter":false}"#;

#[derive(Debug, Clone)]
pub struct BlockType {
    pub name: &'static str,
    /// `supports` from block.json (empty when absent).
    pub supports: PhpArray,
    /// Registered with a render_callback (WP_Block_Type::is_dynamic).
    pub dynamic: bool,
    /// Front-end style handles from block.json `style`.
    pub style_handles: Vec<String>,
    /// block.json `providesContext`: (context name, attribute name).
    pub provides_context: Vec<(String, String)>,
    /// block.json attribute defaults (attribute name => default).
    pub attribute_defaults: PhpArray,
    /// block.json `selectors` (WP_Block_Type::$selectors; empty object when
    /// absent), in source order.
    pub selectors: serde_json::Map<String, serde_json::Value>,
    /// Precomputed static support checks for zero-lookup rendering.
    pub flags: SupportFlags,
}

fn registry() -> &'static Vec<BlockType> {
    static REGISTRY: OnceLock<Vec<BlockType>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut types: Vec<BlockType> = CORE_BLOCK_JSON
            .iter()
            .map(|(name, source)| {
                let mut json: serde_json::Value =
                    serde_json::from_str(source).expect("pinned core block.json");
                // WordPress 7.2: core/heading and core/paragraph opt in to
                // typography.textShadow and background.backgroundClip.
                if matches!(*name, "core/heading" | "core/paragraph")
                    && let Some(supports_obj) = json
                        .get_mut("supports")
                        .and_then(serde_json::Value::as_object_mut)
                {
                    if let Some(typo) = supports_obj
                        .entry("typography")
                        .or_insert_with(|| serde_json::json!({}))
                        .as_object_mut()
                    {
                        typo.entry("textShadow")
                            .or_insert(serde_json::Value::Bool(true));
                    }
                    if let Some(bg) = supports_obj
                        .entry("background")
                        .or_insert_with(|| serde_json::json!({}))
                        .as_object_mut()
                    {
                        bg.entry("backgroundClip")
                            .or_insert(serde_json::Value::Bool(true));
                        bg.entry("backgroundImage")
                            .or_insert(serde_json::Value::Bool(true));
                        bg.entry("backgroundSize")
                            .or_insert(serde_json::Value::Bool(true));
                        bg.entry("gradient")
                            .or_insert(serde_json::Value::Bool(true));
                    }
                }
                let supports = match Value::from_json(json["supports"].clone()) {
                    Value::Array(list) => list,
                    _ => PhpArray::new(),
                };
                // register_block_style_handle: a core block's first style is
                // always generate_block_asset_handle() = "wp-block-{name}",
                // and register_block_type_from_metadata supplies that style
                // when block.json has none. Later entries keep their handle.
                // The theme-support "-theme" handle (wp-block-styles with
                // separate core assets) is not ported; the bundled block
                // theme does not declare it.
                let base = format!("wp-block-{}", name.trim_start_matches("core/"));
                let style_handles = match &json["style"] {
                    serde_json::Value::Array(list) => list
                        .iter()
                        .enumerate()
                        .filter_map(|(i, v)| {
                            v.as_str()
                                .map(|h| if i == 0 { base.clone() } else { h.to_string() })
                        })
                        .collect(),
                    _ => vec![base],
                };
                let provides_context = json["providesContext"]
                    .as_object()
                    .map(|map| {
                        map.iter()
                            .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                            .collect()
                    })
                    .unwrap_or_default();
                let mut attribute_defaults = PhpArray::new();
                if let Some(attributes) = json["attributes"].as_object() {
                    for (attribute, schema) in attributes {
                        if let Some(default) = schema.get("default") {
                            attribute_defaults.insert(
                                wprs_php::Key::from_bytes(attribute.as_bytes().to_vec()),
                                Value::from_json(default.clone()),
                            );
                        }
                    }
                }
                let selectors = json["selectors"].as_object().cloned().unwrap_or_default();
                let flags = SupportFlags::compute(&supports);
                BlockType {
                    name,
                    supports,
                    selectors,
                    dynamic: DYNAMIC.contains(name),
                    style_handles,
                    provides_context,
                    attribute_defaults,
                    flags,
                }
            })
            .collect();
        for name in WITHOUT_METADATA {
            assert_eq!(
                *name, "core/post-comments",
                "only the legacy comments block lacks block.json"
            );
            // blocks/comments.php::register_legacy_post_comments_block metadata.
            let supports: serde_json::Value =
                serde_json::from_str(LEGACY_POST_COMMENTS_SUPPORTS).expect("legacy supports");
            let supports_arr = match Value::from_json(supports) {
                Value::Array(list) => list,
                _ => PhpArray::new(),
            };
            let flags = SupportFlags::compute(&supports_arr);
            types.push(BlockType {
                name,
                supports: supports_arr,
                dynamic: DYNAMIC.contains(name),
                provides_context: Vec::new(),
                attribute_defaults: PhpArray::new(),
                selectors: serde_json::Map::new(),
                style_handles: vec![
                    "wp-block-post-comments".into(),
                    "wp-block-buttons".into(),
                    "wp-block-button".into(),
                ],
                flags,
            });
        }
        types
    })
}

/// WP_Block_Type_Registry::get_registered.
pub fn get_registered(name: &[u8]) -> Option<&'static BlockType> {
    static INDEX: OnceLock<HashMap<&'static [u8], &'static BlockType, FastBuildHasher>> =
        OnceLock::new();
    let index = INDEX.get_or_init(|| {
        let reg = registry();
        let mut map = HashMap::with_capacity_and_hasher(reg.len(), FastBuildHasher);
        for block_type in reg {
            map.insert(block_type.name.as_bytes(), block_type);
        }
        map
    });
    index.get(name).copied()
}
pub fn all() -> &'static [BlockType] {
    registry()
}

/// functions.php::_wp_array_get.
pub fn array_get<'a>(array: &'a PhpArray, path: &[&str]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    let value = array.get_bytes(first.as_bytes())?;
    if rest.is_empty() {
        return Some(value);
    }
    match value {
        Value::Array(inner) => array_get(inner, rest),
        _ => None,
    }
}

/// blocks.php::block_has_support.
pub fn block_has_support(block_type: Option<&BlockType>, feature: &[&str], default: bool) -> bool {
    let Some(block_type) = block_type else {
        return default;
    };
    match array_get(&block_type.supports, feature) {
        Some(Value::Bool(true)) | Some(Value::Array(_)) => true,
        Some(_) => false,
        None => default,
    }
}

/// block-supports/utils.php::wp_should_skip_block_supports_serialization.
pub fn should_skip_serialization(
    block_type: Option<&BlockType>,
    feature_set: &str,
    feature: Option<&str>,
) -> bool {
    let Some(block_type) = block_type else {
        return false;
    };
    if feature_set.is_empty() {
        return false;
    }
    match array_get(
        &block_type.supports,
        &[feature_set, "__experimentalSkipSerialization"],
    ) {
        Some(Value::Array(list)) => feature.is_some_and(|f| {
            list.iter()
                .any(|(_, v)| matches!(v, Value::String(s) if s == f.as_bytes()))
        }),
        Some(value) => value.to_bool(),
        None => false,
    }
}

/// Compiled source metadata used by the global style resolver.
/// Registered block types in WP_Block_Type_Registry::get_all_registered order.
pub fn registration_order() -> impl Iterator<Item = &'static BlockType> {
    crate::core_blocks::REGISTRATION_ORDER
        .iter()
        .filter_map(|name| get_registered(name.as_bytes()))
}

/// A core block's pinned block.json, parsed once per process.
pub fn metadata(name: &str) -> Option<&'static serde_json::Value> {
    static PARSED: OnceLock<HashMap<&'static str, serde_json::Value, FastBuildHasher>> =
        OnceLock::new();
    PARSED
        .get_or_init(|| {
            let mut map = HashMap::with_capacity_and_hasher(CORE_BLOCK_JSON.len(), FastBuildHasher);
            for (name, source) in CORE_BLOCK_JSON {
                map.insert(
                    *name,
                    serde_json::from_str(source).expect("pinned block metadata"),
                );
            }
            map
        })
        .get(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp72_heading_and_paragraph_support_text_shadow_and_background_clip() {
        for name in [b"core/heading".as_slice(), b"core/paragraph".as_slice()] {
            let bt = get_registered(name).expect("core block registered");
            assert!(
                block_has_support(Some(bt), &["typography", "textShadow"], false),
                "{} should support typography.textShadow",
                bt.name
            );
            assert!(
                block_has_support(Some(bt), &["background", "backgroundClip"], false),
                "{} should support background.backgroundClip",
                bt.name
            );
            assert!(
                bt.flags.background_clip,
                "{} should have flags.background_clip",
                bt.name
            );
        }
    }
}
