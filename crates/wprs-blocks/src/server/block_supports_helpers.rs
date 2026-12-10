//! WordPress 7.1.4 `wp-includes/block-supports/` registration & helper functions:
//! - `align.php`: `wp_register_alignment_support`
//! - `anchor.php`: `wp_register_anchor_support`
//! - `aria-label.php`: `wp_register_aria_label_support`
//! - `auto-register.php`: `wp_mark_auto_generate_control_attributes`
//! - `background.php`: `wp_register_background_support`
//! - `border.php`: `wp_register_border_support`
//! - `colors.php`: `wp_register_colors_support`
//! - `custom-classname.php`: `wp_register_custom_classname_support`
//! - `custom-css.php`: `wp_register_custom_css_support`, `wp_strip_custom_css_from_blocks`,
//!   `wp_custom_css_kses_init_filters`, `wp_custom_css_remove_filters`,
//!   `wp_custom_css_kses_init`, `wp_custom_css_force_filtered_html_on_import_filter`
//! - `dimensions.php`: `wp_register_dimensions_support`
//! - `elements.php`: `wp_get_elements_class_name`
//! - `layout.php`: `wp_register_layout_support`, `wp_get_layout_definitions`,
//!   `wp_sanitize_block_gap_value`, `wp_get_block_style_variation_name_from_registered_style`,
//!   `wp_get_layout_container_values`, `wp_restore_group_inner_container`,
//!   `wp_restore_image_outer_container`
//! - `position.php`: `wp_register_position_support`
//! - `shadow.php`: `wp_register_shadow_support`, `wp_apply_shadow_support`
//! - `spacing.php`: `wp_register_spacing_support`
//! - `typography.php`: `wp_register_typography_support`

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use wprs_blocks::parser::{Parser, TokenKind};
use wprs_blocks::render::has_blocks;
use wprs_blocks::serialize;
use wprs_formatting::comment::{addslashes, stripslashes};
use wprs_formatting::css::safecss_filter_attr;
use wprs_formatting::protocols::ProtocolContext;
use wprs_formatting::text::strip_all_tags;
use wprs_hooks::{Callback, HookContext};
use wprs_html::tag_processor::{AttributeValue, Query, TagProcessor};
use wprs_php::functions_php::{_wp_to_kebab_case, wp_unique_prefixed_id};
use wprs_php::{Key, PhpArray, Value, pcre};

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn s_val(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn arr_push(arr: &mut PhpArray, v: Value) {
    let idx = arr.iter().count() as i64;
    arr.insert(Key::Int(idx), v);
}

fn type_schema(t: &str) -> Value {
    let mut a = PhpArray::new();
    a.insert(key("type"), s_val(t));
    Value::Array(a)
}

/// Mutable representation of a `WP_Block_Type`'s `supports` and `attributes` fields.
#[derive(Debug, Clone)]
pub struct BlockTypeState {
    pub supports: Value,
    pub attributes: Value,
}

fn array_get<'a>(val: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = val;
    for seg in path {
        let Value::Array(arr) = cur else {
            return None;
        };
        cur = arr.get(&key(seg))?;
    }
    Some(cur)
}

fn php_isset(val: Option<&Value>) -> bool {
    val.is_some_and(|v| !matches!(v, Value::Null))
}

fn php_empty(val: &Value) -> bool {
    match val {
        Value::Array(a) => a.is_empty(),
        Value::Object { .. } => false,
        other => !other.to_bool(),
    }
}

/// `blocks.php::block_has_support` on a `BlockTypeState`.
pub fn block_has_support(bt: &BlockTypeState, feature: &[&str], default_value: bool) -> bool {
    let block_support = if feature.len() == 1 {
        let seg = feature[0];
        if let Value::Array(arr) = &bt.supports {
            match arr.get(&key(seg)) {
                Some(v) if !matches!(v, Value::Null) => Some(v),
                _ => None,
            }
        } else {
            None
        }
    } else {
        array_get(&bt.supports, feature)
    };
    match block_support {
        Some(Value::Bool(true)) | Some(Value::Array(_)) => true,
        Some(_) => false,
        None => default_value,
    }
}

fn should_skip_serialization(
    bt: &BlockTypeState,
    feature_set: &str,
    feature: Option<&str>,
) -> bool {
    if feature_set.is_empty() {
        return false;
    }
    match array_get(
        &bt.supports,
        &[feature_set, "__experimentalSkipSerialization"],
    ) {
        Some(Value::Array(list)) => feature.is_some_and(|f| {
            list.iter()
                .any(|(_, v)| matches!(v, Value::String(s) if s == f.as_bytes()))
        }),
        Some(v) => v.to_bool(),
        None => false,
    }
}

/// Ensure `$block_type->attributes` is a `PhpArray` when `!$block_type->attributes`.
fn ensure_attributes_truthy(bt: &mut BlockTypeState) -> &mut PhpArray {
    if php_empty(&bt.attributes) || !matches!(bt.attributes, Value::Array(_)) {
        bt.attributes = Value::Array(PhpArray::new());
    }
    match &mut bt.attributes {
        Value::Array(a) => a,
        _ => unreachable!(),
    }
}

/// Ensure `$block_type->attributes` is a `PhpArray` when `!isset($block_type->attributes)`.
fn ensure_attributes_isset(bt: &mut BlockTypeState) -> &mut PhpArray {
    if !matches!(bt.attributes, Value::Array(_)) {
        bt.attributes = Value::Array(PhpArray::new());
    }
    match &mut bt.attributes {
        Value::Array(a) => a,
        _ => unreachable!(),
    }
}

fn has_attr_key(attrs: &PhpArray, name: &str) -> bool {
    attrs.get(&key(name)).is_some()
}

/// `block-supports/align.php::wp_register_alignment_support`.
pub fn wp_register_alignment_support(bt: &mut BlockTypeState) {
    if block_has_support(bt, &["align"], false) {
        let attrs = ensure_attributes_truthy(bt);
        if !has_attr_key(attrs, "align") {
            let mut schema = PhpArray::new();
            schema.insert(key("type"), s_val("string"));
            let mut enum_vals = PhpArray::new();
            for v in ["left", "center", "right", "wide", "full", ""] {
                arr_push(&mut enum_vals, s_val(v));
            }
            schema.insert(key("enum"), Value::Array(enum_vals));
            attrs.insert(key("align"), Value::Array(schema));
        }
    }
}

/// `block-supports/anchor.php::wp_register_anchor_support`.
pub fn wp_register_anchor_support(bt: &mut BlockTypeState) {
    if !block_has_support(bt, &["anchor"], false) {
        return;
    }
    let attrs = ensure_attributes_isset(bt);
    if !has_attr_key(attrs, "anchor") {
        attrs.insert(key("anchor"), type_schema("string"));
    }
}

/// `block-supports/aria-label.php::wp_register_aria_label_support`.
pub fn wp_register_aria_label_support(bt: &mut BlockTypeState) {
    if !block_has_support(bt, &["ariaLabel"], false) {
        return;
    }
    let attrs = ensure_attributes_truthy(bt);
    if !has_attr_key(attrs, "ariaLabel") {
        attrs.insert(key("ariaLabel"), type_schema("string"));
    }
}

/// `block-supports/auto-register.php::wp_mark_auto_generate_control_attributes`.
pub fn wp_mark_auto_generate_control_attributes(mut args: PhpArray) -> PhpArray {
    let has_attrs = matches!(args.get(&key("attributes")), Some(Value::Array(a)) if !a.is_empty());
    if !has_attrs {
        return args;
    }
    let has_auto = match args.get(&key("supports")) {
        Some(Value::Array(s)) => s.get(&key("autoRegister")).is_some_and(|v| !php_empty(v)),
        _ => false,
    };
    if !has_auto {
        return args;
    }
    if let Some(Value::Array(attrs)) = args.get_mut(&key("attributes")) {
        let keys: Vec<Key> = attrs.iter().map(|(k, _)| k.clone()).collect();
        for k in keys {
            if let Some(Value::Array(schema)) = attrs.get_mut(&k) {
                if schema.get(&key("source")).is_some_and(|v| !php_empty(v)) {
                    continue;
                }
                if matches!(schema.get(&key("role")), Some(Value::String(r)) if r == b"local") {
                    continue;
                }
                let supported_type = matches!(
                    schema.get(&key("type")),
                    Some(Value::String(t))
                        if matches!(
                            t.as_slice(),
                            b"string" | b"number" | b"integer" | b"boolean"
                        )
                );
                if !supported_type {
                    continue;
                }
                schema.insert(key("autoGenerateControl"), Value::Bool(true));
            }
        }
    }
    args
}

/// `block-supports/background.php::wp_register_background_support`.
pub fn wp_register_background_support(bt: &mut BlockTypeState) {
    let has_bg = block_has_support(bt, &["background"], false);
    let attrs = ensure_attributes_truthy(bt);
    if has_attr_key(attrs, "style") {
        return;
    }
    if has_bg {
        attrs.insert(key("style"), type_schema("object"));
    }
}

/// `block-supports/border.php::wp_has_border_feature_support`.
fn wp_has_border_feature_support(bt: &BlockTypeState, feature: &str, default_value: bool) -> bool {
    if let Value::Array(arr) = &bt.supports
        && let Some(Value::Bool(true)) = arr.get(&key("__experimentalBorder"))
    {
        return true;
    }
    block_has_support(bt, &["__experimentalBorder", feature], default_value)
}

/// `block-supports/border.php::wp_register_border_support`.
pub fn wp_register_border_support(bt: &mut BlockTypeState) {
    let has_border = block_has_support(bt, &["__experimentalBorder"], false);
    let has_color = wp_has_border_feature_support(bt, "color", false);
    let attrs = ensure_attributes_truthy(bt);
    if has_border && !has_attr_key(attrs, "style") {
        attrs.insert(key("style"), type_schema("object"));
    }
    if has_color && !has_attr_key(attrs, "borderColor") {
        attrs.insert(key("borderColor"), type_schema("string"));
    }
}

/// `block-supports/colors.php::wp_register_colors_support`.
pub fn wp_register_colors_support(bt: &mut BlockTypeState) {
    let color_support = match &bt.supports {
        Value::Array(arr) => arr
            .get(&key("color"))
            .filter(|v| !matches!(v, Value::Null))
            .cloned()
            .unwrap_or(Value::Bool(false)),
        _ => Value::Bool(false),
    };
    let is_true = matches!(color_support, Value::Bool(true));
    let is_array = matches!(color_support, Value::Array(_));
    let sub = |name: &str| -> Option<&Value> {
        match &color_support {
            Value::Array(a) => a.get(&key(name)),
            _ => None,
        }
    };
    let has_text = is_true
        || (php_isset(sub("text")) && sub("text").is_some_and(Value::to_bool))
        || (is_array && !php_isset(sub("text")));
    let has_bg = is_true
        || (php_isset(sub("background")) && sub("background").is_some_and(Value::to_bool))
        || (is_array && !php_isset(sub("background")));
    let has_gradients = sub("gradients").is_some_and(Value::to_bool);
    let has_link = sub("link").is_some_and(Value::to_bool);
    let has_button = sub("button").is_some_and(Value::to_bool);
    let has_heading = sub("heading").is_some_and(Value::to_bool);
    let has_color = has_text || has_bg || has_gradients || has_link || has_button || has_heading;

    let attrs = ensure_attributes_truthy(bt);
    if has_color && !has_attr_key(attrs, "style") {
        attrs.insert(key("style"), type_schema("object"));
    }
    if has_bg && !has_attr_key(attrs, "backgroundColor") {
        attrs.insert(key("backgroundColor"), type_schema("string"));
    }
    if has_text && !has_attr_key(attrs, "textColor") {
        attrs.insert(key("textColor"), type_schema("string"));
    }
    if has_gradients && !has_attr_key(attrs, "gradient") {
        attrs.insert(key("gradient"), type_schema("string"));
    }
}

/// `block-supports/custom-classname.php::wp_register_custom_classname_support`.
pub fn wp_register_custom_classname_support(bt: &mut BlockTypeState) {
    if block_has_support(bt, &["customClassName"], true) {
        let attrs = ensure_attributes_truthy(bt);
        if !has_attr_key(attrs, "className") {
            attrs.insert(key("className"), type_schema("string"));
        }
    }
}

/// `block-supports/custom-css.php::wp_register_custom_css_support`.
pub fn wp_register_custom_css_support(bt: &mut BlockTypeState) {
    let has_css = block_has_support(bt, &["customCSS"], true);
    let attrs = ensure_attributes_truthy(bt);
    if has_attr_key(attrs, "style") {
        return;
    }
    if has_css {
        attrs.insert(key("style"), type_schema("object"));
    }
}

/// `block-supports/custom-css.php::wp_strip_custom_css_from_blocks`.
pub fn wp_strip_custom_css_from_blocks(content: &[u8]) -> Vec<u8> {
    if !has_blocks(content) {
        return content.to_vec();
    }
    let unslashed = stripslashes(content);
    let mut parser = Parser::new(&unslashed);
    let end = unslashed.len();
    let mut replacements: Vec<(usize, usize, Vec<u8>)> = Vec::new();

    while parser.offset() < end {
        let Some(token) = parser.next_token() else {
            break;
        };
        parser.set_offset(token.start + token.length);
        if !matches!(token.kind, TokenKind::Opener | TokenKind::Void) {
            continue;
        }
        let Value::Array(mut attrs) = token.attrs else {
            continue;
        };
        let has_css = match attrs.get(&key("style")) {
            Some(Value::Array(style)) => php_isset(style.get(&key("css"))),
            _ => false,
        };
        if !has_css {
            continue;
        }
        if let Some(Value::Array(style)) = attrs.get_mut(&key("style")) {
            style.remove(&key("css"));
            if style.is_empty() {
                attrs.remove(&key("style"));
            }
        }
        let token_slice = &unslashed[token.start..token.start + token.length];
        let Some(json_rel_start) = token_slice.iter().position(|&b| b == b'{') else {
            continue;
        };
        let Some(json_rel_end) = token_slice.iter().rposition(|&b| b == b'}') else {
            continue;
        };
        let json_start = token.start + json_rel_start;
        let json_length = json_rel_end - json_rel_start + 1;

        if attrs.is_empty() {
            replacements.push((json_start, json_length + 1, Vec::new()));
        } else {
            let encoded = serialize::attributes(&Value::Array(attrs)).unwrap_or_default();
            replacements.push((json_start, json_length, encoded));
        }
    }

    if replacements.is_empty() {
        return content.to_vec();
    }

    let mut result = Vec::with_capacity(unslashed.len());
    let mut was_at = 0;
    for (offset, length, new_json) in replacements {
        if offset >= was_at && offset <= end {
            result.extend_from_slice(&unslashed[was_at..offset]);
            result.extend_from_slice(&new_json);
            was_at = (offset + length).min(end);
        }
    }
    if was_at < end {
        result.extend_from_slice(&unslashed[was_at..]);
    }
    addslashes(&result)
}

const STRIP_CSS_CB_ID: &str = "wp_strip_custom_css_from_blocks";

fn strip_css_callback<C: HookContext>() -> Callback<C> {
    Callback {
        accepted_args: 1,
        function: Arc::new(|_, args| {
            let content = args.first().map_or_else(Vec::new, Value::to_string_bytes);
            Value::String(wp_strip_custom_css_from_blocks(&content))
        }),
    }
}

/// `block-supports/custom-css.php::wp_custom_css_kses_init_filters`.
pub fn wp_custom_css_kses_init_filters<C: HookContext>(ctx: &mut C) {
    ctx.hooks()
        .add("content_save_pre", STRIP_CSS_CB_ID, 8, strip_css_callback());
    ctx.hooks().add(
        "content_filtered_save_pre",
        STRIP_CSS_CB_ID,
        8,
        strip_css_callback(),
    );
}

/// `block-supports/custom-css.php::wp_custom_css_remove_filters`.
pub fn wp_custom_css_remove_filters<C: HookContext>(ctx: &mut C) {
    ctx.hooks().remove("content_save_pre", STRIP_CSS_CB_ID, 8);
    ctx.hooks()
        .remove("content_filtered_save_pre", STRIP_CSS_CB_ID, 8);
}

/// `block-supports/custom-css.php::wp_custom_css_kses_init`.
pub fn wp_custom_css_kses_init<C: HookContext>(ctx: &mut C, can_edit_css: bool) {
    wp_custom_css_remove_filters(ctx);
    if !can_edit_css {
        wp_custom_css_kses_init_filters(ctx);
    }
}

/// `block-supports/custom-css.php::wp_custom_css_force_filtered_html_on_import_filter`.
pub fn wp_custom_css_force_filtered_html_on_import_filter<C: HookContext>(
    ctx: &mut C,
    arg: Value,
) -> Value {
    if arg.to_bool() {
        wp_custom_css_kses_init_filters(ctx);
    }
    arg
}

/// `block-supports/dimensions.php::wp_register_dimensions_support`.
pub fn wp_register_dimensions_support(bt: &mut BlockTypeState) {
    let has_dim = block_has_support(bt, &["dimensions"], false);
    let attrs = ensure_attributes_truthy(bt);
    if has_attr_key(attrs, "style") {
        return;
    }
    if has_dim {
        attrs.insert(key("style"), type_schema("object"));
    }
}

/// `block-supports/elements.php::wp_get_elements_class_name`.
pub fn wp_get_elements_class_name(counters: &mut HashMap<Vec<u8>, i64>) -> Vec<u8> {
    wp_unique_prefixed_id(&s_val("wp-elements-"), counters)
}

/// `block-supports/layout.php::wp_register_layout_support`.
pub fn wp_register_layout_support(bt: &mut BlockTypeState) {
    let support_layout = block_has_support(bt, &["layout"], false)
        || block_has_support(bt, &["__experimentalLayout"], false);
    if support_layout {
        let attrs = ensure_attributes_truthy(bt);
        if !has_attr_key(attrs, "layout") {
            attrs.insert(key("layout"), type_schema("object"));
        }
    }
}

fn style_entry(selector: &str, rules: &[(&str, Option<&str>)]) -> Value {
    let mut rule_map = PhpArray::new();
    for &(prop, val) in rules {
        rule_map.insert(key(prop), val.map_or(Value::Null, s_val));
    }
    let mut entry = PhpArray::new();
    entry.insert(key("selector"), s_val(selector));
    entry.insert(key("rules"), Value::Array(rule_map));
    Value::Array(entry)
}

/// `block-supports/layout.php::wp_get_layout_definitions`.
pub fn wp_get_layout_definitions() -> Value {
    let mut defs = PhpArray::new();

    // default
    {
        let mut base = PhpArray::new();
        arr_push(
            &mut base,
            style_entry(
                " > .alignleft",
                &[
                    ("float", Some("left")),
                    ("margin-inline-start", Some("0")),
                    ("margin-inline-end", Some("2em")),
                ],
            ),
        );
        arr_push(
            &mut base,
            style_entry(
                " > .alignright",
                &[
                    ("float", Some("right")),
                    ("margin-inline-start", Some("2em")),
                    ("margin-inline-end", Some("0")),
                ],
            ),
        );
        arr_push(
            &mut base,
            style_entry(
                " > .aligncenter",
                &[
                    ("margin-left", Some("auto !important")),
                    ("margin-right", Some("auto !important")),
                ],
            ),
        );
        let mut spacing = PhpArray::new();
        arr_push(
            &mut spacing,
            style_entry(" > :first-child", &[("margin-block-start", Some("0"))]),
        );
        arr_push(
            &mut spacing,
            style_entry(" > :last-child", &[("margin-block-end", Some("0"))]),
        );
        arr_push(
            &mut spacing,
            style_entry(
                " > *",
                &[
                    ("margin-block-start", None),
                    ("margin-block-end", Some("0")),
                ],
            ),
        );
        let mut d = PhpArray::new();
        d.insert(key("name"), s_val("default"));
        d.insert(key("slug"), s_val("flow"));
        d.insert(key("className"), s_val("is-layout-flow"));
        d.insert(key("baseStyles"), Value::Array(base));
        d.insert(key("spacingStyles"), Value::Array(spacing));
        defs.insert(key("default"), Value::Array(d));
    }

    // constrained
    {
        let mut base = PhpArray::new();
        arr_push(
            &mut base,
            style_entry(
                " > .alignleft",
                &[
                    ("float", Some("left")),
                    ("margin-inline-start", Some("0")),
                    ("margin-inline-end", Some("2em")),
                ],
            ),
        );
        arr_push(
            &mut base,
            style_entry(
                " > .alignright",
                &[
                    ("float", Some("right")),
                    ("margin-inline-start", Some("2em")),
                    ("margin-inline-end", Some("0")),
                ],
            ),
        );
        arr_push(
            &mut base,
            style_entry(
                " > .aligncenter",
                &[
                    ("margin-left", Some("auto !important")),
                    ("margin-right", Some("auto !important")),
                ],
            ),
        );
        arr_push(
            &mut base,
            style_entry(
                " > :where(:not(.alignleft):not(.alignright):not(.alignfull))",
                &[
                    ("max-width", Some("var(--wp--style--global--content-size)")),
                    ("margin-left", Some("auto !important")),
                    ("margin-right", Some("auto !important")),
                ],
            ),
        );
        arr_push(
            &mut base,
            style_entry(
                " > .alignwide",
                &[("max-width", Some("var(--wp--style--global--wide-size)"))],
            ),
        );
        let mut spacing = PhpArray::new();
        arr_push(
            &mut spacing,
            style_entry(" > :first-child", &[("margin-block-start", Some("0"))]),
        );
        arr_push(
            &mut spacing,
            style_entry(" > :last-child", &[("margin-block-end", Some("0"))]),
        );
        arr_push(
            &mut spacing,
            style_entry(
                " > *",
                &[
                    ("margin-block-start", None),
                    ("margin-block-end", Some("0")),
                ],
            ),
        );
        let mut d = PhpArray::new();
        d.insert(key("name"), s_val("constrained"));
        d.insert(key("slug"), s_val("constrained"));
        d.insert(key("className"), s_val("is-layout-constrained"));
        d.insert(key("baseStyles"), Value::Array(base));
        d.insert(key("spacingStyles"), Value::Array(spacing));
        defs.insert(key("constrained"), Value::Array(d));
    }

    // flex
    {
        let mut base = PhpArray::new();
        arr_push(
            &mut base,
            style_entry(
                "",
                &[("flex-wrap", Some("wrap")), ("align-items", Some("center"))],
            ),
        );
        arr_push(
            &mut base,
            style_entry(" > :is(*, div)", &[("margin", Some("0"))]),
        );
        let mut spacing = PhpArray::new();
        arr_push(&mut spacing, style_entry("", &[("gap", None)]));
        let mut d = PhpArray::new();
        d.insert(key("name"), s_val("flex"));
        d.insert(key("slug"), s_val("flex"));
        d.insert(key("className"), s_val("is-layout-flex"));
        d.insert(key("displayMode"), s_val("flex"));
        d.insert(key("baseStyles"), Value::Array(base));
        d.insert(key("spacingStyles"), Value::Array(spacing));
        defs.insert(key("flex"), Value::Array(d));
    }

    // grid
    {
        let mut base = PhpArray::new();
        arr_push(
            &mut base,
            style_entry(" > :is(*, div)", &[("margin", Some("0"))]),
        );
        let mut spacing = PhpArray::new();
        arr_push(&mut spacing, style_entry("", &[("gap", None)]));
        let mut d = PhpArray::new();
        d.insert(key("name"), s_val("grid"));
        d.insert(key("slug"), s_val("grid"));
        d.insert(key("className"), s_val("is-layout-grid"));
        d.insert(key("displayMode"), s_val("grid"));
        d.insert(key("baseStyles"), Value::Array(base));
        d.insert(key("spacingStyles"), Value::Array(spacing));
        defs.insert(key("grid"), Value::Array(d));
    }

    Value::Array(defs)
}

fn gap_has_forbidden(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' | b'(' | b'&' | b'=' | b'}' => return true,
            b'/' if bytes.get(i + 1) == Some(&b'*') => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

fn is_scalar(v: &Value) -> bool {
    matches!(
        v,
        Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::String(_)
    )
}

/// `block-supports/layout.php::wp_sanitize_block_gap_value`.
pub fn wp_sanitize_block_gap_value(gap_value: Value) -> Value {
    if let Value::Array(mut arr) = gap_value {
        let keys: Vec<Key> = arr.iter().map(|(k, _)| k.clone()).collect();
        for k in keys {
            if let Some(v) = arr.get(&k) {
                let bad = !is_scalar(v) || (v.to_bool() && gap_has_forbidden(&v.to_string_bytes()));
                if bad {
                    arr.insert(k, Value::Null);
                }
            }
        }
        return Value::Array(arr);
    }
    if gap_value.to_bool() && gap_has_forbidden(&gap_value.to_string_bytes()) {
        Value::Null
    } else {
        gap_value
    }
}

/// `block-supports/layout.php::wp_get_block_style_variation_name_from_registered_style`.
pub fn wp_get_block_style_variation_name_from_registered_style(
    class_name: &[u8],
    registered_styles: &Value,
) -> Option<Vec<u8>> {
    if class_name.is_empty() || class_name == b"0" {
        return None;
    }
    let mut registered_names: Vec<Value> = Vec::new();
    if let Value::Array(styles) = registered_styles {
        for (_, item) in styles.iter() {
            if let Value::Array(entry) = item
                && let Some(name) = entry.get(&key("name"))
                && !php_empty(name)
            {
                registered_names.push(name.clone());
            }
        }
    }
    let prefix = b"is-style-";
    for class in class_name.split(|&b| b == b' ') {
        if let Some(variation) = class.strip_prefix(prefix)
            && variation != b"default"
            && registered_names
                .iter()
                .any(|n| matches!(n, Value::String(s) if s.as_slice() == variation))
        {
            return Some(variation.to_vec());
        }
    }
    None
}

/// `block-supports/layout.php::wp_get_layout_container_values`.
pub fn wp_get_layout_container_values(layout: &Value) -> PhpArray {
    let Value::Array(arr) = layout else {
        return PhpArray::new();
    };
    let excluded: &[&[u8]] = &[
        b"selfStretch",
        b"flexSize",
        b"columnStart",
        b"columnSpan",
        b"rowStart",
        b"rowSpan",
    ];
    let mut out = PhpArray::new();
    for (k, v) in arr.iter() {
        let drop = matches!(k, Key::String(s) if excluded.contains(&s.as_slice()));
        if !drop {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

fn class_query(class_name: &[u8]) -> Query {
    Query {
        tag_name: None,
        class_name: Some(class_name.to_vec()),
        match_offset: 1,
        visit_closers: false,
    }
}

fn tag_query(tag_name: &[u8]) -> Query {
    Query {
        tag_name: Some(tag_name.to_vec()),
        class_name: None,
        match_offset: 1,
        visit_closers: false,
    }
}

/// `block-supports/layout.php::wp_restore_group_inner_container`.
pub fn wp_restore_group_inner_container(
    block_content: &[u8],
    block: &Value,
    has_theme_json: bool,
) -> Vec<u8> {
    if has_theme_json {
        return block_content.to_vec();
    }
    let layout_type = array_get(block, &["attrs", "layout", "type"]);
    if matches!(layout_type, Some(Value::String(s)) if s == b"flex" || s == b"grid") {
        return block_content.to_vec();
    }
    let tag_name_bytes = match array_get(block, &["attrs", "tagName"]) {
        Some(v) if !matches!(v, Value::Null) => v.to_string_bytes(),
        _ => b"div".to_vec(),
    };
    let quoted = pcre::preg_quote(&tag_name_bytes, Some(b'/'));
    let mut check_pattern = Vec::new();
    check_pattern.extend_from_slice(br#"/(^\s*<"#);
    check_pattern.extend_from_slice(&quoted);
    check_pattern.extend_from_slice(
        br#"\b[^>]*wp-block-group(\s|")[^>]*>)(\s*<div\b[^>]*wp-block-group__inner-container(\s|")[^>]*>)((.|\S|\s)*)/U"#,
    );
    if matches!(pcre::preg_match(&check_pattern, block_content), Ok(Some(_))) {
        return block_content.to_vec();
    }

    let mut layout_classes: Vec<Vec<u8>> = Vec::new();
    let mut processor = TagProcessor::new(block_content);
    let q_group = class_query(b"wp-block-group");
    if processor.next_tag(Some(&q_group)) {
        let classes: Vec<Vec<u8>> = processor.class_list().into_iter().collect();
        for class_name in classes {
            if class_name.windows(10).any(|w| w == b"is-layout-") {
                processor.remove_class(&class_name);
                layout_classes.push(class_name);
            }
        }
    }
    let content_without_layout = processor.get_updated_html();

    let mut replace_pattern = Vec::new();
    replace_pattern.extend_from_slice(br#"/(^\s*<"#);
    replace_pattern.extend_from_slice(&quoted);
    replace_pattern.extend_from_slice(br#"\b[^>]*wp-block-group[^>]*>)(.*)(<\/"#);
    replace_pattern.extend_from_slice(&quoted);
    replace_pattern.extend_from_slice(br#">\s*$)/ms"#);

    let mut updated = pcre::preg_replace_callback(
        &replace_pattern,
        &content_without_layout,
        None,
        |subject, groups, out| {
            if let Some((s, e)) = groups.get(1).copied().flatten() {
                out.extend_from_slice(&subject[s..e]);
            }
            out.extend_from_slice(b"<div class=\"wp-block-group__inner-container\">");
            if let Some((s, e)) = groups.get(2).copied().flatten() {
                out.extend_from_slice(&subject[s..e]);
            }
            out.extend_from_slice(b"</div>");
            if let Some((s, e)) = groups.get(3).copied().flatten() {
                out.extend_from_slice(&subject[s..e]);
            }
        },
    )
    .map_or(content_without_layout, |(res, _)| res);

    if !layout_classes.is_empty() {
        let mut processor = TagProcessor::new(updated.as_slice());
        let q_inner = class_query(b"wp-block-group__inner-container");
        if processor.next_tag(Some(&q_inner)) {
            for class_name in &layout_classes {
                processor.add_class(class_name);
            }
        }
        updated = processor.get_updated_html();
    }
    updated
}

/// `block-supports/layout.php::wp_restore_image_outer_container`.
pub fn wp_restore_image_outer_container(
    block_content: &[u8],
    block: &Value,
    has_theme_json: bool,
) -> Vec<u8> {
    if has_theme_json {
        return block_content.to_vec();
    }
    let mut figure = TagProcessor::new(block_content);
    let q_fig = tag_query(b"FIGURE");
    if !figure.next_tag(Some(&q_fig))
        || figure.has_class(b"wp-block-image") != Some(true)
        || !(figure.has_class(b"alignleft") == Some(true)
            || figure.has_class(b"aligncenter") == Some(true)
            || figure.has_class(b"alignright") == Some(true))
    {
        return block_content.to_vec();
    }

    let mut wrapper = TagProcessor::new(b"<div>");
    wrapper.next_token();
    let class_val = match array_get(block, &["attrs", "className"]) {
        Some(Value::String(s)) => [b"wp-block-image ".as_slice(), s.as_slice()].concat(),
        _ => b"wp-block-image".to_vec(),
    };
    wrapper.set_attribute(b"class", AttributeValue::Text(class_val));

    figure.remove_class(b"wp-block-image");
    for class_name in wrapper.class_list() {
        figure.remove_class(&class_name);
    }

    let mut out = wrapper.get_updated_html();
    out.extend_from_slice(&figure.get_updated_html());
    out.extend_from_slice(b"</div>");
    out
}

/// `block-supports/position.php::wp_register_position_support`.
pub fn wp_register_position_support(bt: &mut BlockTypeState) {
    let has_pos = block_has_support(bt, &["position"], false);
    let attrs = ensure_attributes_truthy(bt);
    if has_pos && !has_attr_key(attrs, "style") {
        attrs.insert(key("style"), type_schema("object"));
    }
}

/// `block-supports/shadow.php::wp_register_shadow_support`.
///
/// Faithfully mirrors WordPress 7.1.4's `if ( array_key_exists( ... ) )` checks.
pub fn wp_register_shadow_support(bt: &mut BlockTypeState) {
    if !block_has_support(bt, &["shadow"], false) {
        return;
    }
    let attrs = ensure_attributes_truthy(bt);
    if has_attr_key(attrs, "style") {
        attrs.insert(key("style"), type_schema("object"));
    }
    if has_attr_key(attrs, "shadow") {
        attrs.insert(key("shadow"), type_schema("string"));
    }
}

/// `block-supports/shadow.php::wp_apply_shadow_support`.
pub fn wp_apply_shadow_support<C: ProtocolContext>(
    ctx: &mut C,
    bt: &BlockTypeState,
    block_attributes: &Value,
) -> PhpArray {
    if !block_has_support(bt, &["shadow"], false) || should_skip_serialization(bt, "shadow", None) {
        return PhpArray::new();
    }
    let custom_shadow = array_get(block_attributes, &["style", "shadow"]);
    let Some(Value::String(raw)) = custom_shadow else {
        return PhpArray::new();
    };
    if raw.is_empty() {
        return PhpArray::new();
    }
    // Style engine preset resolution for `var:preset|shadow|<slug>`.
    let resolved = if raw.starts_with(b"var:preset|") {
        let parts: Vec<&[u8]> = raw.split(|&b| b == b'|').collect();
        if parts.len() == 3 && parts[1] == b"shadow" && !parts[2].is_empty() {
            let slug = _wp_to_kebab_case(parts[2]).unwrap_or_default();
            if slug.is_empty() {
                return PhpArray::new();
            }
            [b"var(--wp--preset--shadow--".as_slice(), &slug, b")"].concat()
        } else {
            return PhpArray::new();
        }
    } else {
        raw.clone()
    };
    let stripped =
        strip_all_tags::<Infallible>(&Value::String(resolved), false).unwrap_or_default();
    let trimmed = trim_ascii_whitespace(&stripped);
    if trimmed.is_empty() {
        return PhpArray::new();
    }
    let decl = [b"box-shadow:".as_slice(), trimmed].concat();
    let safe = safecss_filter_attr(ctx, &decl).unwrap_or_default();
    if safe.is_empty() {
        return PhpArray::new();
    }
    let mut css = decl;
    css.push(b';');
    let mut out = PhpArray::new();
    out.insert(key("style"), Value::String(css));
    out
}

fn trim_ascii_whitespace(bytes: &[u8]) -> &[u8] {
    let is_ws = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x00 | 0x0b);
    let start = bytes.iter().position(|b| !is_ws(b)).unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !is_ws(b))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

/// `block-supports/spacing.php::wp_register_spacing_support`.
pub fn wp_register_spacing_support(bt: &mut BlockTypeState) {
    let has_spacing = block_has_support(bt, &["spacing"], false);
    let attrs = ensure_attributes_truthy(bt);
    if has_spacing && !has_attr_key(attrs, "style") {
        attrs.insert(key("style"), type_schema("object"));
    }
}

/// `block-supports/typography.php::wp_register_typography_support`.
pub fn wp_register_typography_support(bt: &mut BlockTypeState) {
    let typo = match &bt.supports {
        Value::Array(arr) => arr
            .get(&key("typography"))
            .filter(|v| !matches!(v, Value::Null))
            .cloned()
            .unwrap_or(Value::Bool(false)),
        _ => Value::Bool(false),
    };
    if !typo.to_bool() {
        return;
    }
    let flag = |name: &str| -> bool {
        match &typo {
            Value::Array(a) => a.get(&key(name)).is_some_and(Value::to_bool),
            _ => false,
        }
    };
    let has_font_family = flag("__experimentalFontFamily");
    let has_font_size = flag("fontSize");
    let has_text_shadow = flag("textShadow");
    let has_typo = has_font_family
        || has_font_size
        || flag("__experimentalFontStyle")
        || flag("__experimentalFontWeight")
        || flag("__experimentalLetterSpacing")
        || flag("lineHeight")
        || flag("textAlign")
        || flag("textColumns")
        || flag("__experimentalTextDecoration")
        || flag("__experimentalTextTransform")
        || flag("textIndent")
        || has_text_shadow
        || flag("__experimentalWritingMode");

    let attrs = ensure_attributes_truthy(bt);
    if has_typo && !has_attr_key(attrs, "style") {
        attrs.insert(key("style"), type_schema("object"));
    }
    if has_font_size && !has_attr_key(attrs, "fontSize") {
        attrs.insert(key("fontSize"), type_schema("string"));
    }
    if has_font_family && !has_attr_key(attrs, "fontFamily") {
        attrs.insert(key("fontFamily"), type_schema("string"));
    }
    if has_text_shadow && !has_attr_key(attrs, "textShadow") {
        attrs.insert(key("textShadow"), type_schema("string"));
    }
}
