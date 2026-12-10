//! WP_Block_Supports `apply` callbacks used by get_block_wrapper_attributes:
//! colors, typography, border, spacing, dimensions and shadow, in
//! registration order, through the style engine.
use crate::{ThemeContext, ThemeError, blocks::attribute, style_engine};
use wprs_blocks::{Block, registry};
use wprs_php::Value;

fn key(name: &str) -> wprs_php::Key {
    wprs_php::Key::from_bytes(name.as_bytes().to_vec())
}

/// `isset( $value )` on an optional value.
fn isset(value: Option<&Value>) -> bool {
    value.is_some_and(|value| !matches!(value, Value::Null))
}

/// A string block attribute as prepare_attributes_for_render leaves it: values
/// failing the registered `string` schema are dropped.
fn preset_attribute(block: &Block, name: &str) -> Option<Vec<u8>> {
    match attribute(block, &[name]) {
        Some(Value::String(value)) => Some(value.clone()),
        _ => None,
    }
}

/// Classes and inline style returned by one WP_Block_Supports `apply` callback.
#[derive(Default)]
pub struct Applied {
    pub class: Vec<u8>,
    pub style: Vec<u8>,
}

fn styles_to_applied(styles: style_engine::Styles) -> Applied {
    Applied {
        class: styles.classnames,
        style: styles.css,
    }
}

/// block-supports/colors.php::wp_apply_colors_support.
pub fn colors<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Applied, ThemeError> {
    if matches!(&block.attrs, Value::Array(a) if a.is_empty()) {
        return Ok(Applied::default());
    }
    if attribute(block, &["textColor"]).is_none()
        && attribute(block, &["backgroundColor"]).is_none()
        && attribute(block, &["gradient"]).is_none()
        && attribute(block, &["style", "color"]).is_none()
    {
        return Ok(Applied::default());
    }
    let Some(block_type) = block.name.as_deref().and_then(registry::get_registered) else {
        return Ok(Applied::default());
    };
    // render_block_core_navigation_submenu sets
    // `$block->block_type->supports['color'] = true` on the shared block type
    // for the rest of the request.
    let forced = Value::Bool(true);
    let support = if block.name.as_deref() == Some(b"core/navigation-submenu")
        && crate::navigation_items::submenu_color_support(ctx)
    {
        Some(&forced)
    } else {
        registry::array_get(&block_type.supports, &["color"])
    };
    let is_array = matches!(support, Some(Value::Array(_)));
    if is_array && registry::should_skip_serialization(Some(block_type), "color", None) {
        return Ok(Applied::default());
    }
    let is_true = matches!(support, Some(Value::Bool(true)));
    let feature = |name: &str| -> Option<&Value> {
        match support {
            Some(Value::Array(support)) => registry::array_get(support, &[name]),
            _ => None,
        }
    };
    let has_text = is_true
        || isset(feature("text")) && feature("text").is_some_and(Value::to_bool)
        || is_array && !isset(feature("text"));
    let has_background = is_true
        || isset(feature("background")) && feature("background").is_some_and(Value::to_bool)
        || is_array && !isset(feature("background"));
    let has_gradients = feature("gradients").is_some_and(Value::to_bool);
    let mut color = wprs_php::PhpArray::new();
    let custom = |name: &str| attribute(block, &["style", "color", name]).cloned();
    let pick = |preset: Option<Vec<u8>>, kind: &str, custom: Option<Value>| match preset {
        Some(slug) => Value::String([format!("var:preset|{kind}|").into_bytes(), slug].concat()),
        None => custom.unwrap_or(Value::Null),
    };
    if has_text && !registry::should_skip_serialization(Some(block_type), "color", Some("text")) {
        color.insert(
            key("text"),
            pick(
                preset_attribute(block, "textColor"),
                "color",
                custom("text"),
            ),
        );
    }
    if has_background
        && !registry::should_skip_serialization(Some(block_type), "color", Some("background"))
    {
        color.insert(
            key("background"),
            pick(
                preset_attribute(block, "backgroundColor"),
                "color",
                custom("background"),
            ),
        );
    }
    let background_gradient_support =
        registry::block_has_support(Some(block_type), &["background", "gradient"], false);
    let background_gradient_value =
        attribute(block, &["style", "background", "gradient"]).is_some_and(Value::to_bool);
    if has_gradients
        && !registry::should_skip_serialization(Some(block_type), "color", Some("gradients"))
        && !(background_gradient_support && background_gradient_value)
    {
        color.insert(
            key("gradient"),
            pick(
                preset_attribute(block, "gradient"),
                "gradient",
                custom("gradient"),
            ),
        );
    }
    let mut styles = wprs_php::PhpArray::new();
    styles.insert(key("color"), Value::Array(color));
    let mut styles = style_engine::get_styles(ctx, &Value::Array(styles), None, false, true)?;
    // WordPress 7.2: a background color clipped to the text paints the glyphs,
    // not the box, so only a gradient still adds `has-background`.
    let clips_to_text = matches!(
        attribute(block, &["style", "background", "backgroundClip"]),
        Some(Value::String(s)) if s == b"text"
    ) && registry::block_has_support(
        Some(block_type),
        &["background", "backgroundClip"],
        false,
    ) && !registry::should_skip_serialization(
        Some(block_type),
        "background",
        Some("backgroundClip"),
    );
    let color_has_gradient = has_gradients
        && !registry::should_skip_serialization(Some(block_type), "color", Some("gradients"))
        && !(background_gradient_support && background_gradient_value)
        && (attribute(block, &["gradient"]).is_some_and(Value::to_bool)
            || attribute(block, &["style", "color", "gradient"]).is_some_and(Value::to_bool));
    if clips_to_text && !styles.classnames.is_empty() && !color_has_gradient {
        let filtered: Vec<&[u8]> = styles
            .classnames
            .split(|b| *b == b' ')
            .filter(|c| !c.is_empty() && *c != b"has-background")
            .collect();
        styles.classnames = filtered.join(&b' ');
    }
    Ok(styles_to_applied(styles))
}

/// block-supports/border.php::wp_has_border_feature_support.
fn has_border_feature(block_type: &registry::BlockType, feature: &str) -> bool {
    if matches!(
        registry::array_get(&block_type.supports, &["__experimentalBorder"]),
        Some(Value::Bool(true))
    ) {
        return true;
    }
    registry::block_has_support(Some(block_type), &["__experimentalBorder", feature], false)
}

fn px(value: &Value) -> Result<Value, ThemeError> {
    if value.numeric_value().is_some() {
        let text = style_engine::php_string(value)?;
        return Ok(Value::String([text, b"px".to_vec()].concat()));
    }
    Ok(value.clone())
}

/// block-supports/border.php::wp_apply_border_support.
pub fn border<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Applied, ThemeError> {
    if attribute(block, &["borderColor"]).is_none()
        && attribute(block, &["style", "border"]).is_none()
    {
        return Ok(Applied::default());
    }
    let Some(block_type) = block.name.as_deref().and_then(registry::get_registered) else {
        return Ok(Applied::default());
    };
    if registry::should_skip_serialization(Some(block_type), "border", None) {
        return Ok(Applied::default());
    }
    let skip = |feature: &str| {
        registry::should_skip_serialization(Some(block_type), "__experimentalBorder", Some(feature))
    };
    let mut border = wprs_php::PhpArray::new();
    let has_color = has_border_feature(block_type, "color");
    let has_width = has_border_feature(block_type, "width");
    let stored = |name: &str| attribute(block, &["style", "border", name]);
    if has_border_feature(block_type, "radius") && isset(stored("radius")) && !skip("radius") {
        border.insert(key("radius"), px(stored("radius").unwrap())?);
    }
    if has_border_feature(block_type, "style") && isset(stored("style")) && !skip("style") {
        border.insert(key("style"), stored("style").unwrap().clone());
    }
    if has_width && isset(stored("width")) && !skip("width") {
        border.insert(key("width"), px(stored("width").unwrap())?);
    }
    if has_color && !skip("color") {
        let value = match preset_attribute(block, "borderColor") {
            Some(slug) => Value::String([b"var:preset|color|".to_vec(), slug].concat()),
            None => stored("color").cloned().unwrap_or(Value::Null),
        };
        border.insert(key("color"), value);
    }
    if has_color || has_width {
        for side in ["top", "right", "bottom", "left"] {
            let side_value = stored(side);
            let field = |name: &str| -> Value {
                let value = match side_value {
                    Some(Value::Array(side)) => registry::array_get(side, &[name]),
                    _ => None,
                };
                if isset(value) && !skip(name) {
                    value.unwrap().clone()
                } else {
                    Value::Null
                }
            };
            let mut values = wprs_php::PhpArray::new();
            values.insert(key("width"), field("width"));
            values.insert(key("color"), field("color"));
            values.insert(key("style"), field("style"));
            border.insert(key(side), Value::Array(values));
        }
    }
    let mut styles = wprs_php::PhpArray::new();
    styles.insert(key("border"), Value::Array(border));
    let styles = style_engine::get_styles(ctx, &Value::Array(styles), None, false, false)?;
    Ok(styles_to_applied(styles))
}

fn group(name: &str, values: Vec<(&str, Value)>) -> Value {
    let mut inner = wprs_php::PhpArray::new();
    for (property, value) in values {
        inner.insert(key(property), value);
    }
    let mut outer = wprs_php::PhpArray::new();
    outer.insert(key(name), Value::Array(inner));
    Value::Array(outer)
}

/// block-supports/typography.php::wp_typography_get_preset_inline_style_value.
fn preset_inline_style_value(value: &Value, property: &str) -> Result<Value, ThemeError> {
    if !value.to_bool() {
        return Ok(value.clone());
    }
    let text = style_engine::php_string(value)?;
    let needle = format!("var:preset|{property}|");
    if !text.windows(needle.len()).any(|w| w == needle.as_bytes()) {
        return Ok(value.clone());
    }
    let index = text.iter().rposition(|b| *b == b'|').map_or(0, |i| i + 1);
    let slug = style_engine::kebab_case(&text[index..])?;
    Ok(Value::String(
        format!(
            "var(--wp--preset--{property}--{});",
            String::from_utf8_lossy(&slug)
        )
        .into_bytes(),
    ))
}

fn to_json(value: &Value) -> Result<serde_json::Value, ThemeError> {
    Ok(match value {
        Value::Null => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Int(i) => serde_json::Value::from(*i),
        Value::Float(f) => serde_json::Number::from_f64(*f)
            .map(serde_json::Value::Number)
            .ok_or_else(|| ThemeError::Unsupported("non-finite font size".into()))?,
        Value::String(s) => serde_json::Value::String(
            String::from_utf8(s.clone())
                .map_err(|_| ThemeError::Unsupported("non-UTF-8 font size".into()))?,
        ),
        _ => return Err(ThemeError::Unsupported("non-scalar font size".into())),
    })
}

/// block-supports/typography.php::wp_get_typography_font_size_value for a
/// block's custom size with the global settings.
pub fn font_size_value<C: ThemeContext>(ctx: &mut C, size: &Value) -> Result<Value, ThemeError> {
    if matches!(size, Value::Null) {
        return Ok(Value::Null);
    }
    if !size.to_bool() {
        return Ok(size.clone());
    }
    let data = crate::global_styles::data(ctx)?;
    let preset = serde_json::json!({ "size": to_json(size)? });
    let raw = style_engine::php_string(size)?;
    match crate::typography::font_size(&preset, &data["settings"], &data["settings"]) {
        Some(value) if value.as_bytes() != raw.as_slice() => Ok(Value::String(value.into_bytes())),
        Some(_) => Ok(size.clone()),
        None => Err(ThemeError::Unsupported("font size value".into())),
    }
}

/// block-supports/typography.php::wp_apply_typography_support.
pub fn typography<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Applied, ThemeError> {
    if attribute(block, &["fontSize"]).is_none()
        && attribute(block, &["fontFamily"]).is_none()
        && attribute(block, &["textShadow"]).is_none()
        && attribute(block, &["style", "typography"]).is_none()
    {
        return Ok(Applied::default());
    }
    let Some(block_type) = block.name.as_deref().and_then(registry::get_registered) else {
        return Ok(Applied::default());
    };
    let Some(supports) =
        registry::array_get(&block_type.supports, &["typography"]).filter(|value| value.to_bool())
    else {
        return Ok(Applied::default());
    };
    if registry::should_skip_serialization(Some(block_type), "typography", None) {
        return Ok(Applied::default());
    }
    let has = |name: &str| match supports {
        Value::Array(supports) => {
            registry::array_get(supports, &[name]).is_some_and(Value::to_bool)
        }
        _ => false,
    };
    let skip = |name: &str| {
        registry::should_skip_serialization(Some(block_type), "typography", Some(name))
    };
    let stored = |name: &str| attribute(block, &["style", "typography", name]);
    let mut styles: Vec<(&str, Value)> = Vec::new();
    if has("fontSize") && !skip("fontSize") {
        let value = match preset_attribute(block, "fontSize") {
            Some(slug) => Value::String([b"var:preset|font-size|".to_vec(), slug].concat()),
            None => font_size_value(ctx, stored("fontSize").unwrap_or(&Value::Null))?,
        };
        styles.push(("fontSize", value));
    }
    if has("__experimentalFontFamily") && !skip("fontFamily") {
        let value = match preset_attribute(block, "fontFamily") {
            Some(slug) => Value::String([b"var:preset|font-family|".to_vec(), slug].concat()),
            None if isset(stored("fontFamily")) => {
                preset_inline_style_value(stored("fontFamily").unwrap(), "font-family")?
            }
            None => Value::Null,
        };
        styles.push(("fontFamily", value));
    }
    for (property, support, css) in [
        ("fontStyle", "__experimentalFontStyle", "font-style"),
        ("fontWeight", "__experimentalFontWeight", "font-weight"),
    ] {
        if has(support) && !skip(property) && isset(stored(property)) {
            styles.push((
                property,
                preset_inline_style_value(stored(property).unwrap(), css)?,
            ));
        }
    }
    if has("lineHeight") && !skip("lineHeight") {
        styles.push((
            "lineHeight",
            stored("lineHeight").cloned().unwrap_or(Value::Null),
        ));
    }
    if has("textAlign") && !skip("textAlign") {
        styles.push((
            "textAlign",
            stored("textAlign").cloned().unwrap_or(Value::Null),
        ));
    }
    if has("textColumns") && !skip("textColumns") && isset(stored("textColumns")) {
        styles.push(("textColumns", stored("textColumns").unwrap().clone()));
    }
    for (property, support, css) in [
        (
            "textDecoration",
            "__experimentalTextDecoration",
            "text-decoration",
        ),
        (
            "textTransform",
            "__experimentalTextTransform",
            "text-transform",
        ),
        (
            "letterSpacing",
            "__experimentalLetterSpacing",
            "letter-spacing",
        ),
    ] {
        if has(support) && !skip(property) && isset(stored(property)) {
            styles.push((
                property,
                preset_inline_style_value(stored(property).unwrap(), css)?,
            ));
        }
    }
    if has("__experimentalWritingMode") && !skip("writingMode") && isset(stored("writingMode")) {
        styles.push(("writingMode", stored("writingMode").unwrap().clone()));
    }
    if has("textIndent") && !skip("textIndent") && isset(stored("textIndent")) {
        styles.push(("textIndent", stored("textIndent").unwrap().clone()));
    }
    if has("textShadow") && !skip("textShadow") {
        let value = match preset_attribute(block, "textShadow") {
            Some(slug) => Value::String([b"var:preset|text-shadow|".to_vec(), slug].concat()),
            None => stored("textShadow").cloned().unwrap_or(Value::Null),
        };
        styles.push(("textShadow", value));
    }
    let engine = if styles.is_empty() {
        style_engine::Styles::default()
    } else {
        style_engine::get_styles(ctx, &group("typography", styles), None, false, true)?
    };
    let mut classes = Vec::new();
    if !engine.classnames.is_empty() {
        classes.push(engine.classnames);
    }
    if has("textAlign") && !skip("textAlign") && isset(stored("textAlign")) {
        let align = style_engine::php_string(stored("textAlign").unwrap())?;
        classes.push([b"has-text-align-".to_vec(), align].concat());
    }
    Ok(Applied {
        class: classes.join(&b' '),
        style: engine.css,
    })
}

/// block-supports/spacing.php::wp_apply_spacing_support.
pub fn spacing<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Applied, ThemeError> {
    if attribute(block, &["style", "spacing"]).is_none() {
        return Ok(Applied::default());
    }
    let Some(block_type) = block.name.as_deref().and_then(registry::get_registered) else {
        return Ok(Applied::default());
    };
    if registry::should_skip_serialization(Some(block_type), "spacing", None) {
        return Ok(Applied::default());
    }
    if !attribute(block, &["style"]).is_some_and(Value::to_bool) {
        return Ok(Applied::default());
    }
    let mut styles = Vec::new();
    for property in ["padding", "margin"] {
        let value = if registry::block_has_support(Some(block_type), &["spacing", property], false)
            && !registry::should_skip_serialization(Some(block_type), "spacing", Some(property))
        {
            attribute(block, &["style", "spacing", property])
                .cloned()
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        styles.push((property, value));
    }
    let engine = style_engine::get_styles(ctx, &group("spacing", styles), None, false, false)?;
    Ok(Applied {
        class: Vec::new(),
        style: engine.css,
    })
}

/// block-supports/dimensions.php::wp_apply_dimensions_support.
pub fn dimensions<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Applied, ThemeError> {
    if attribute(block, &["style", "dimensions"]).is_none() {
        return Ok(Applied::default());
    }
    let Some(block_type) = block.name.as_deref().and_then(registry::get_registered) else {
        return Ok(Applied::default());
    };
    if registry::should_skip_serialization(Some(block_type), "dimensions", None) {
        return Ok(Applied::default());
    }
    if !attribute(block, &["style"]).is_some_and(Value::to_bool) {
        return Ok(Applied::default());
    }
    let mut styles = Vec::new();
    for feature in ["minHeight", "minWidth", "height", "width"] {
        let value =
            if registry::block_has_support(Some(block_type), &["dimensions", feature], false)
                && !registry::should_skip_serialization(
                    Some(block_type),
                    "dimensions",
                    Some(feature),
                )
            {
                attribute(block, &["style", "dimensions", feature])
                    .cloned()
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            };
        styles.push((feature, value));
    }
    let engine = style_engine::get_styles(ctx, &group("dimensions", styles), None, false, false)?;
    Ok(Applied {
        class: Vec::new(),
        style: engine.css,
    })
}

/// block-supports/shadow.php::wp_apply_shadow_support.
pub fn shadow<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Applied, ThemeError> {
    let Some(shadow_val) = attribute(block, &["style", "shadow"]) else {
        return Ok(Applied::default());
    };
    let block_type = block.name.as_deref().and_then(registry::get_registered);
    if !registry::block_has_support(block_type, &["shadow"], false)
        || registry::should_skip_serialization(block_type, "shadow", None)
    {
        return Ok(Applied::default());
    }
    let mut styles = wprs_php::PhpArray::with_capacity(1);
    styles.insert(key("shadow"), shadow_val.clone());
    let engine = style_engine::get_styles(ctx, &Value::Array(styles), None, false, false)?;
    Ok(Applied {
        class: Vec::new(),
        style: engine.css,
    })
}

/// block-supports/typography.php::wp_render_typography_support (the custom
/// font-size and fitText branches).
pub fn render_typography<C: ThemeContext>(
    ctx: &mut C,
    block: &Value,
    content: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    // Fit text (outside wp-admin) supersedes the other typography features:
    // its script module and the Interactivity API directives it reads.
    if style_engine::array_get(block, &["attrs", "fitText"]).is_some_and(Value::to_bool)
        && !wprs_feeds::FeedContext::is_admin(ctx)
    {
        crate::script_modules::enqueue(ctx, "@wordpress/block-editor/utils/fit-text-frontend");
        if content.is_empty() || content == b"0" {
            return Ok(content.to_vec());
        }
        use wprs_html::tag_processor::{Attribute, AttributeValue, TagProcessor};
        let mut p = TagProcessor::new(content);
        if !p.next_tag(None) {
            return Ok(content.to_vec());
        }
        let has_namespace = match p.get_attribute(b"data-wp-interactive") {
            Some(Attribute::True) => true,
            Some(Attribute::Value(v)) => !v.is_empty() && v != b"0",
            None => false,
        };
        if !has_namespace {
            p.set_attribute(b"data-wp-interactive", AttributeValue::Bool(true));
        }
        let text = |s: &str| AttributeValue::Text(s.as_bytes().to_vec());
        p.set_attribute(
            b"data-wp-context---core-fit-text",
            text("core/fit-text::{\"fontSize\":\"\"}"),
        );
        p.set_attribute(
            b"data-wp-init---core-fit-text",
            text("core/fit-text::callbacks.init"),
        );
        p.set_attribute(
            b"data-wp-style--font-size",
            text("core/fit-text::context.fontSize"),
        );
        return Ok(p.get_updated_html());
    }
    let Some(custom) =
        style_engine::array_get(block, &["attrs", "style", "typography", "fontSize"])
            .filter(|value| !matches!(value, Value::Null))
            .cloned()
    else {
        return Ok(content.to_vec());
    };
    let fluid = font_size_value(ctx, &custom)?;
    if !fluid.to_bool() || fluid == custom {
        return Ok(content.to_vec());
    }
    let quoted = wprs_php::pcre::preg_quote(&style_engine::php_string(&custom)?, Some(b'/'));
    let pattern = [b"/font-size\\s*:\\s*".as_slice(), &quoted, b"\\s*;?/"].concat();
    let replacement = [
        b"font-size:".as_slice(),
        &crate::blocks::escaped(ctx, &style_engine::php_string(&fluid)?)?,
        b";",
    ]
    .concat();
    wprs_php::pcre::preg_replace(&pattern, &replacement, content, Some(1))
        .map(|(out, _)| out)
        .map_err(|error| ThemeError::Unsupported(format!("typography font-size replace: {error}")))
}

/// block-supports/background.php::wp_render_background_support, after the
/// support and skip-serialization checks in the render filter.
pub fn render_background<C: ThemeContext>(
    ctx: &mut C,
    block: &Value,
    content: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let block_type = match style_engine::array_get(block, &["blockName"]) {
        Some(Value::String(name)) => registry::get_registered(name),
        _ => None,
    };
    let attrs = match style_engine::array_get(block, &["attrs"]) {
        Some(attrs @ Value::Array(_)) => attrs.clone(),
        _ => Value::Array(wprs_php::PhpArray::new()),
    };
    let image = registry::block_has_support(block_type, &["background", "backgroundImage"], false);
    let gradient = registry::block_has_support(block_type, &["background", "gradient"], false);
    let clip = registry::block_has_support(block_type, &["background", "backgroundClip"], false);
    let skip_image = !image
        || registry::should_skip_serialization(block_type, "background", Some("backgroundImage"));
    let skip_gradient = !gradient
        || registry::should_skip_serialization(block_type, "background", Some("gradient"));
    let skip_clip = !clip
        || registry::should_skip_serialization(block_type, "background", Some("backgroundClip"));
    if skip_image && skip_gradient && skip_clip {
        return Ok(content.to_vec());
    }
    let stored = |name: &str| {
        style_engine::array_get(&attrs, &["style", "background", name])
            .cloned()
            .unwrap_or(Value::Null)
    };
    let mut styles: Vec<(&str, Value)> = Vec::new();
    let mut has_bg_image = false;
    let mut has_bg_gradient = false;
    let mut bg_clip_value: Option<Vec<u8>> = None;
    if !skip_image {
        let image = stored("backgroundImage");
        let mut size = stored("backgroundSize");
        let mut position = stored("backgroundPosition");
        if image.to_bool() {
            has_bg_image = true;
            if matches!(size, Value::Null) {
                size = Value::String(b"cover".to_vec());
            }
            if size == Value::String(b"contain".to_vec()) && !position.to_bool() {
                position = Value::String(b"50% 50%".to_vec());
            }
        }
        styles.push(("backgroundImage", image));
        styles.push(("backgroundSize", size));
        styles.push(("backgroundPosition", position));
        styles.push(("backgroundRepeat", stored("backgroundRepeat")));
        styles.push(("backgroundAttachment", stored("backgroundAttachment")));
    }
    if !skip_gradient {
        let grad = stored("gradient");
        if grad.to_bool() {
            has_bg_gradient = true;
        }
        styles.push(("gradient", grad));
    }
    if !skip_clip {
        let clip_val = stored("backgroundClip");
        if let Value::String(ref bytes) = clip_val {
            bg_clip_value = Some(bytes.clone());
        }
        styles.push(("backgroundClip", clip_val));
    }
    let engine = style_engine::get_styles(ctx, &group("background", styles), None, false, false)?;
    if engine.css.is_empty() {
        return Ok(content.to_vec());
    }
    let mut tags = wprs_html::tag_processor::TagProcessor::new(content.to_vec());
    if tags.next_tag(None) {
        let updated = match tags.get_attribute(b"style") {
            Some(wprs_html::tag_processor::Attribute::Value(existing)) if !existing.is_empty() => {
                let separator: &[u8] = if existing.ends_with(b";") { b"" } else { b";" };
                [existing.as_slice(), separator, &engine.css].concat()
            }
            _ => engine.css.clone(),
        };
        tags.set_attribute(
            b"style",
            wprs_html::tag_processor::AttributeValue::Text(updated),
        );
        // WordPress 7.2: only add `has-background` when there is a background
        // image or gradient and it is not clipped to text.
        let clips_to_text = bg_clip_value.as_deref() == Some(b"text");
        if (has_bg_image || has_bg_gradient) && !clips_to_text {
            tags.add_class(b"has-background");
        }
    }
    Ok(tags.get_updated_html())
}

type PositionDeclarations = Vec<Vec<(&'static str, Value)>>;

/// block-supports/position.php::wp_get_position_support_styles (WordPress 7.2).
fn position_support_rules(
    position: Option<&wprs_php::PhpArray>,
    allowed: &[&[u8]],
) -> Result<Option<(Vec<u8>, PositionDeclarations)>, ThemeError> {
    let Some(pos) = position else {
        return Ok(None);
    };
    let position_type = match pos.get_bytes(b"type") {
        Some(Value::String(kind)) => kind.clone(),
        _ => return Ok(None),
    };
    if !allowed.contains(&position_type.as_slice()) {
        return Ok(None);
    }
    let mut rules: Vec<Vec<(&'static str, Value)>> = Vec::new();
    for side in ["top", "right", "bottom", "left"] {
        let Some(value) = pos
            .get_bytes(side.as_bytes())
            .filter(|v| !matches!(v, Value::Null))
        else {
            continue;
        };
        let mut value = value.clone();
        if side == "top" {
            if matches!(&value, Value::String(s) if s == b"0") || value == Value::Int(0) {
                value = Value::String(b"0px".to_vec());
            }
            let text = style_engine::php_string(&value)?;
            value = Value::String(
                [
                    b"calc(".as_slice(),
                    &text,
                    b" + var(--wp-admin--admin-bar--position-offset, 0px))",
                ]
                .concat(),
            );
        }
        rules.push(vec![(side, value)]);
    }
    rules.push(vec![
        ("position", Value::String(position_type.clone())),
        ("z-index", Value::String(b"10".to_vec())),
    ]);
    Ok(Some((position_type, rules)))
}

/// block-supports/position.php::wp_render_position_support, after the
/// support check in the render filter (WordPress 7.2: adds viewport state support).
pub fn render_position<C: ThemeContext>(
    ctx: &mut C,
    block: &Value,
    content: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let Some(Value::Array(style_attr)) = style_engine::array_get(block, &["attrs", "style"]) else {
        return Ok(content.to_vec());
    };
    let data = crate::global_styles::data(ctx)?;
    let mut allowed: Vec<&[u8]> = Vec::new();
    if data["settings"]["position"]["sticky"] == serde_json::Value::Bool(true) {
        allowed.push(b"sticky");
    }
    if data["settings"]["position"]["fixed"] == serde_json::Value::Bool(true) {
        allowed.push(b"fixed");
    }
    let queries = crate::theme_json::viewport_media_queries(&data["settings"]["viewport"], false);
    // wp_unique_id( 'wp-container-' ).
    ctx.theme_state().unique_id += 1;
    let class_name = format!("wp-container-{}", ctx.theme_state().unique_id);
    let selector = format!(".{class_name}");

    let base_position = match style_attr.get_bytes(b"position") {
        Some(Value::Array(pos)) => Some(pos),
        _ => None,
    };

    // (rules_group, rule_declarations)
    let mut all_rules: Vec<(String, Vec<(&'static str, Value)>)> = Vec::new();
    let mut wrapper_classes: Vec<Vec<u8>> = Vec::new();
    let has_base_styles =
        if let Some((pos_type, rules)) = position_support_rules(base_position, &allowed)? {
            for rule in rules {
                all_rules.push((String::new(), rule));
            }
            wrapper_classes.push([b"is-position-".as_slice(), &pos_type].concat());
            true
        } else {
            false
        };

    // WordPress 7.2: responsive viewport state position styles.
    for (breakpoint, media_query) in queries.iter().map(|(b, q)| (*b, q.as_str())) {
        let Some(Value::Array(vp_style)) = style_attr.get_bytes(breakpoint.as_bytes()) else {
            continue;
        };
        let Some(Value::Array(vp_pos_style)) = vp_style.get_bytes(b"position") else {
            continue;
        };
        if vp_pos_style.is_empty() {
            continue;
        }
        let merged = if let Some(base) = base_position {
            let mut m = base.clone();
            for (k, v) in vp_pos_style.iter() {
                m.insert(k.clone(), v.clone());
            }
            m
        } else {
            vp_pos_style.clone()
        };
        if let Some((pos_type, rules)) = position_support_rules(Some(&merged), &allowed)? {
            let cls = [b"is-position-".as_slice(), &pos_type].concat();
            if !wrapper_classes.contains(&cls) {
                wrapper_classes.push(cls);
            }
            for rule in rules {
                all_rules.push((media_query.to_string(), rule));
            }
        } else if has_base_styles {
            // Viewport state can explicitly clear the inherited position type.
            all_rules.push((
                media_query.to_string(),
                vec![("position", Value::String(b"static".to_vec()))],
            ));
        }
    }

    if all_rules.is_empty() {
        return Ok(content.to_vec());
    }
    for (rules_group, rule) in all_rules {
        let declarations =
            style_engine::declarations_object(ctx, &style_engine::declarations_from(rule))?;
        style_engine::store_grouped_rule(ctx, &selector, &rules_group, &declarations)?;
    }
    let mut tags = wprs_html::tag_processor::TagProcessor::new(content.to_vec());
    tags.next_tag(None);
    tags.add_class(class_name.as_bytes());
    for cls in &wrapper_classes {
        tags.add_class(cls);
    }
    Ok(tags.get_updated_html())
}
