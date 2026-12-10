//! Ports of core block helpers, block-supports enqueue/rule helpers, theme-previews.php,
//! and theme-templates.php from WordPress 7.1.4.
//!
//! Covers 36 functions across:
//! - `wp-includes/block-supports/states.php` (1)
//! - `wp-includes/block-supports/block-style-variations.php` (1)
//! - `wp-includes/block-supports/custom-css.php` (1)
//! - `wp-includes/blocks/search.php` (2)
//! - `wp-includes/blocks/avatar.php` (1)
//! - `wp-includes/blocks/post-featured-image.php` (2)
//! - `wp-includes/blocks/home-link.php` (1)
//! - `wp-includes/blocks/navigation-link.php` (3)
//! - `wp-includes/blocks/post-terms.php` (1)
//! - `wp-includes/blocks/navigation.php` (1)
//! - `wp-includes/blocks/page-list.php` (1)
//! - `wp-includes/blocks/footnotes.php` (3)
//! - `wp-includes/blocks/site-logo.php` (8)
//! - `wp-includes/theme-previews.php` (4)
//! - `wp-includes/theme-templates.php` (2)
//! - `wp-includes/blocks/calendar.php` (4)

use crate::block_helpers::{
    SearchStyles, apply_block_core_search_border_styles, block_core_home_link_build_css_colors,
};
use crate::block_states_editor::wp_normalize_state_style_for_css_output;
use std::collections::BTreeMap;
use wprs_formatting::css::safecss_filter_attr;
use wprs_formatting::deep::wp_unslash;
use wprs_formatting::escaping::{EscapeContext, esc_attr};
use wprs_formatting::kses::{KsesContext, kses_post};
use wprs_formatting::protocols::ProtocolContext;
use wprs_formatting::text::{sanitize_text_field, strip_all_tags};
use wprs_formatting::url::{UrlContext, esc_url};
use wprs_php::{Key, PhpArray, Value};
use wprs_theme::style_engine::{GetStylesOptions, StyleEngineStores, wp_style_engine_get_styles};

fn arr_get<'a>(arr: &'a PhpArray, key: &[u8]) -> Option<&'a Value> {
    arr.get(&Key::from_bytes(key.to_vec()))
}

fn val_get<'a>(val: &'a Value, key: &[u8]) -> Option<&'a Value> {
    match val {
        Value::Array(a) => arr_get(a, key),
        _ => None,
    }
}

fn php_empty(val: Option<&Value>) -> bool {
    match val {
        None | Some(Value::Null) | Some(Value::Bool(false)) => true,
        Some(Value::Int(0)) => true,
        Some(Value::Float(f)) if *f == 0.0 => true,
        Some(Value::String(b)) if b.is_empty() || b.as_slice() == b"0" => true,
        Some(Value::Array(a)) if a.is_empty() => true,
        _ => false,
    }
}

fn php_push(arr: &mut PhpArray, v: Value) {
    let next = arr
        .iter()
        .filter_map(|(k, _)| match k {
            Key::Int(i) => Some(*i),
            _ => None,
        })
        .max()
        .map_or(0, |m| m + 1);
    arr.insert(Key::Int(next), v);
}

fn val_to_string(v: &Value) -> String {
    match v {
        Value::Null | Value::Bool(false) => String::new(),
        Value::Bool(true) => "1".to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => format!("{f}"),
        Value::String(b) => String::from_utf8_lossy(b).into_owned(),
        Value::Array(_) => "Array".to_string(),
        Value::Object { .. } => "Object".to_string(),
    }
}

fn val_to_bytes(v: &Value) -> Vec<u8> {
    match v {
        Value::String(b) => b.clone(),
        _ => val_to_string(v).into_bytes(),
    }
}

fn php_intval(s: &str) -> i64 {
    let trimmed = s.trim_start();
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    let mut neg = false;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        neg = bytes[i] == b'-';
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return 0;
    }
    let n: i64 = trimmed[start..i].parse().unwrap_or(0);
    if neg { -n } else { n }
}

fn php_is_numeric(v: &Value) -> bool {
    match v {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(b) => {
            let s = String::from_utf8_lossy(b);
            let t = s.trim();
            if t.is_empty() {
                return false;
            }
            t.parse::<f64>().is_ok()
        }
        _ => false,
    }
}

fn wp_to_kebab_case(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    let chars: Vec<char> = input.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' || c == ' ' {
            if !out.ends_with('-') && !out.is_empty() {
                out.push('-');
            }
            continue;
        }
        if c.is_ascii_uppercase() {
            let prev_is_lower_or_digit =
                i > 0 && (chars[i - 1].is_ascii_lowercase() || chars[i - 1].is_ascii_digit());
            let next_is_lower = i + 1 < chars.len() && chars[i + 1].is_ascii_lowercase();
            let prev_is_upper = i > 0 && chars[i - 1].is_ascii_uppercase();
            if i > 0
                && !out.ends_with('-')
                && (prev_is_lower_or_digit || (prev_is_upper && next_is_lower))
            {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn camel_to_kebab_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 4);
    for (i, ch) in key.chars().enumerate() {
        if i > 0 && ch.is_ascii_uppercase() {
            out.push('-');
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}

fn esc_attr_str<C: EscapeContext>(ctx: &mut C, s: &str) -> String {
    match esc_attr(ctx, s.as_bytes()) {
        Ok(v) => val_to_string(&v),
        Err(_) => String::new(),
    }
}

fn php_json_encode_hex_tag_unescaped_slashes(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003C"),
            '>' => out.push_str("\\u003E"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---------------------------------------------------------------------------
// 1. block-supports/states.php: wp_add_block_state_style_rule
// ---------------------------------------------------------------------------

pub fn wp_add_block_state_style_rule<C: ProtocolContext>(
    ctx: &mut C,
    css_rules: &mut PhpArray,
    state: &Value,
    selector: &Value,
    style: &Value,
    rules_group: Option<&Value>,
) {
    let style_arr = match style {
        Value::Array(a) if !a.is_empty() => a,
        _ => return,
    };

    let normalized = Value::Array(wp_normalize_state_style_for_css_output(style_arr.clone()));
    let mut stores = StyleEngineStores::default();
    let compiled =
        wp_style_engine_get_styles(ctx, &mut stores, &normalized, &GetStylesOptions::default())
            .ok();

    let mut declarations = PhpArray::new();
    if let Some(res) = compiled
        && let Some(decls) = res.declarations
    {
        for (k, v) in decls.0 {
            declarations.insert(Key::from_bytes(k), v);
        }
    }

    if let Some(Value::String(ta)) =
        val_get(style, b"typography").and_then(|t| val_get(t, b"textAlign"))
    {
        let ta_str = String::from_utf8_lossy(ta);
        if !ta_str.trim().is_empty() {
            declarations.insert(
                Key::from_bytes(b"text-align".to_vec()),
                Value::String(ta.clone()),
            );
        }
    }

    if declarations.is_empty() {
        return;
    }

    let mut rule = PhpArray::new();
    rule.insert(Key::from_bytes(b"state".to_vec()), state.clone());
    rule.insert(Key::from_bytes(b"selector".to_vec()), selector.clone());
    rule.insert(
        Key::from_bytes(b"declarations".to_vec()),
        Value::Array(declarations),
    );
    if let Some(rg) = rules_group
        && !php_empty(Some(rg))
    {
        rule.insert(Key::from_bytes(b"rules_group".to_vec()), rg.clone());
    }
    php_push(css_rules, Value::Array(rule));
}

// ---------------------------------------------------------------------------
// 2 & 3. block-supports/block-style-variations.php & custom-css.php
// ---------------------------------------------------------------------------

pub fn wp_enqueue_block_style_variation_styles(enqueued_styles: &mut Vec<String>) {
    let handle = "block-style-variation-styles".to_string();
    if !enqueued_styles.contains(&handle) {
        enqueued_styles.push(handle);
    }
}

pub fn wp_enqueue_block_custom_css(enqueued_styles: &mut Vec<String>) {
    let handle = "wp-block-custom-css".to_string();
    if !enqueued_styles.contains(&handle) {
        enqueued_styles.push(handle);
    }
}

// ---------------------------------------------------------------------------
// 4 & 5. blocks/search.php
// ---------------------------------------------------------------------------

pub fn get_typography_styles_for_block_core_search(
    attributes: &Value,
    global_settings: &serde_json::Value,
) -> String {
    let mut typography_styles = Vec::new();
    let typo = val_get(attributes, b"style").and_then(|s| val_get(s, b"typography"));

    if let Some(fs) = typo.and_then(|t| val_get(t, b"fontSize"))
        && !php_empty(Some(fs))
    {
        let fs_str = val_to_string(fs);
        let preset = serde_json::json!({ "size": fs_str });
        let computed =
            wprs_theme::typography::font_size(&preset, &serde_json::json!({}), global_settings)
                .unwrap_or(fs_str);
        typography_styles.push(format!("font-size: {computed};"));
    }

    for (key, prop) in [
        (&b"fontFamily"[..], "font-family"),
        (&b"letterSpacing"[..], "letter-spacing"),
        (&b"fontWeight"[..], "font-weight"),
        (&b"fontStyle"[..], "font-style"),
        (&b"lineHeight"[..], "line-height"),
        (&b"textTransform"[..], "text-transform"),
    ] {
        if let Some(v) = typo.and_then(|t| val_get(t, key))
            && !php_empty(Some(v))
        {
            typography_styles.push(format!("{prop}: {};", val_to_string(v)));
        }
    }

    typography_styles.concat()
}

pub fn styles_for_block_core_search<C: ProtocolContext + EscapeContext>(
    ctx: &mut C,
    attributes: &Value,
    global_settings: &serde_json::Value,
) -> PhpArray {
    let mut wrapper_styles: Vec<String> = Vec::new();
    let mut button_styles: Vec<String> = Vec::new();
    let mut input_styles: Vec<String> = Vec::new();
    let mut label_styles: Vec<String> = Vec::new();

    let button_pos = val_get(attributes, b"buttonPosition");
    let is_button_inside =
        !php_empty(button_pos) && button_pos == Some(&Value::String(b"button-inside".to_vec()));
    let show_label = match val_get(attributes, b"showLabel") {
        Some(Value::Bool(false)) | Some(Value::Null) | None => false,
        Some(_) => true,
    };

    // Width styles
    let width_val = val_get(attributes, b"width");
    let width_unit_val = val_get(attributes, b"widthUnit");
    if !php_empty(width_val) && !php_empty(width_unit_val) {
        let w_esc = esc_attr_str(ctx, &val_to_string(width_val.unwrap()));
        let u_esc = esc_attr_str(ctx, &val_to_string(width_unit_val.unwrap()));
        wrapper_styles.push(format!("width: {}{u_esc};", php_intval(&w_esc)));
    }

    // Border width, color, style
    let mut border_search_styles = SearchStyles {
        wrapper: wrapper_styles
            .iter()
            .map(|s| s.as_bytes().to_vec())
            .collect(),
        button: button_styles
            .iter()
            .map(|s| s.as_bytes().to_vec())
            .collect(),
        input: input_styles.iter().map(|s| s.as_bytes().to_vec()).collect(),
    };
    for prop in ["width", "color", "style"] {
        apply_block_core_search_border_styles(ctx, attributes, prop, &mut border_search_styles);
    }
    wrapper_styles = border_search_styles
        .wrapper
        .into_iter()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect();
    button_styles = border_search_styles
        .button
        .into_iter()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect();
    input_styles = border_search_styles
        .input
        .into_iter()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect();

    // Border radius
    let radius_val = val_get(attributes, b"style")
        .and_then(|s| val_get(s, b"border"))
        .and_then(|b| val_get(b, b"radius"));
    if !php_empty(radius_val) {
        let default_padding = "4px";
        match radius_val.unwrap() {
            Value::Array(radius_arr) => {
                for (k, v) in radius_arr.iter() {
                    if matches!(v, Value::Null) {
                        continue;
                    }
                    let mut val_str = val_to_string(v);
                    if matches!(v, Value::String(_))
                        && val_str.contains("var:preset|border-radius|")
                        && let Some(pos) = val_str.rfind('|')
                    {
                        let slug = wp_to_kebab_case(&val_str[pos + 1..]);
                        val_str = format!("var(--wp--preset--border-radius--{slug})");
                    }
                    let key_str = match k {
                        Key::Int(i) => i.to_string(),
                        Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    };
                    let name = camel_to_kebab_key(&key_str);
                    let esc_name = esc_attr_str(ctx, &name);
                    let esc_val = esc_attr_str(ctx, &val_str);
                    let border_style = format!("border-{esc_name}-radius: {esc_val};");
                    input_styles.push(border_style.clone());
                    button_styles.push(border_style);

                    if is_button_inside
                        && (php_intval(&val_str) != 0
                            || val_str.contains("var(--wp--preset--border-radius--"))
                    {
                        wrapper_styles.push(format!(
                            "border-{esc_name}-radius: calc({esc_val} + {default_padding});"
                        ));
                    }
                }
            }
            scalar => {
                let mut br = val_to_string(scalar);
                if php_is_numeric(scalar) {
                    br.push_str("px");
                }
                if br.contains("var:preset|border-radius|")
                    && let Some(pos) = br.rfind('|')
                {
                    let slug = wp_to_kebab_case(&br[pos + 1..]);
                    br = format!("var(--wp--preset--border-radius--{slug})");
                }
                let esc_br = esc_attr_str(ctx, &br);
                let border_style = format!("border-radius: {esc_br};");
                input_styles.push(border_style.clone());
                button_styles.push(border_style);

                if is_button_inside && php_intval(&br) != 0 {
                    wrapper_styles.push(format!(
                        "border-radius: calc({esc_br} + {default_padding});"
                    ));
                }
            }
        }
    }

    let use_input_for_colors =
        !php_empty(button_pos) && button_pos == Some(&Value::String(b"no-button".to_vec()));

    let color = val_get(attributes, b"style").and_then(|s| val_get(s, b"color"));
    if let Some(v) = color.and_then(|c| val_get(c, b"text"))
        && !php_empty(Some(v))
    {
        let s = format!("color: {};", val_to_string(v));
        if use_input_for_colors {
            input_styles.push(s);
        } else {
            button_styles.push(s);
        }
    }
    if let Some(v) = color.and_then(|c| val_get(c, b"background"))
        && !php_empty(Some(v))
    {
        let s = format!("background-color: {};", val_to_string(v));
        if use_input_for_colors {
            input_styles.push(s);
        } else {
            button_styles.push(s);
        }
    }
    if let Some(v) = color.and_then(|c| val_get(c, b"gradient"))
        && !php_empty(Some(v))
    {
        let s = format!("background: {};", val_to_string(v));
        if use_input_for_colors {
            input_styles.push(s);
        } else {
            button_styles.push(s);
        }
    }

    let typo_raw = get_typography_styles_for_block_core_search(attributes, global_settings);
    let typo_esc = esc_attr_str(ctx, &typo_raw);
    if !typo_esc.is_empty() {
        label_styles.push(typo_esc.clone());
        button_styles.push(typo_esc.clone());
        input_styles.push(typo_esc);
    }

    if let Some(td) = val_get(attributes, b"style")
        .and_then(|s| val_get(s, b"typography"))
        .and_then(|t| val_get(t, b"textDecoration"))
        && !php_empty(Some(td))
    {
        let td_esc = esc_attr_str(ctx, &val_to_string(td));
        let decl = format!("text-decoration: {td_esc};");
        button_styles.push(decl.clone());
        if show_label {
            label_styles.push(decl);
        }
    }

    let mut fmt_attr = |styles: &[String]| -> Value {
        if styles.is_empty() {
            return Value::String(Vec::new());
        }
        let joined = styles.join(" ");
        let safe = safecss_filter_attr(ctx, joined.as_bytes()).unwrap_or_default();
        let safe_str = String::from_utf8_lossy(&safe);
        let esc = esc_attr_str(ctx, &safe_str);
        Value::String(format!(" style=\"{esc}\"").into_bytes())
    };

    let mut out = PhpArray::new();
    out.insert(Key::from_bytes(b"input".to_vec()), fmt_attr(&input_styles));
    out.insert(
        Key::from_bytes(b"button".to_vec()),
        fmt_attr(&button_styles),
    );
    out.insert(
        Key::from_bytes(b"wrapper".to_vec()),
        fmt_attr(&wrapper_styles),
    );
    out.insert(Key::from_bytes(b"label".to_vec()), fmt_attr(&label_styles));
    out
}

// ---------------------------------------------------------------------------
// 6, 7, 8. blocks/avatar.php & blocks/post-featured-image.php
// ---------------------------------------------------------------------------

fn build_border_attributes<C: ProtocolContext>(ctx: &mut C, attributes: &Value) -> PhpArray {
    let mut border_styles = PhpArray::new();
    let border = val_get(attributes, b"style").and_then(|s| val_get(s, b"border"));

    for key in [&b"radius"[..], &b"style"[..], &b"width"[..]] {
        if let Some(v) = border.and_then(|b| val_get(b, key))
            && !matches!(v, Value::Null)
        {
            border_styles.insert(Key::from_bytes(key.to_vec()), v.clone());
        }
    }

    let preset_color = if let Value::Array(a) = attributes {
        a.get(&Key::from_bytes(b"borderColor".to_vec()))
            .map(|v| Value::String(format!("var:preset|color|{}", val_to_string(v)).into_bytes()))
    } else {
        None
    };
    let custom_color = border
        .and_then(|b| val_get(b, b"color"))
        .cloned()
        .unwrap_or(Value::Null);
    let chosen_color = match preset_color {
        Some(p) if !php_empty(Some(&p)) => p,
        _ => custom_color,
    };
    border_styles.insert(Key::from_bytes(b"color".to_vec()), chosen_color);

    for side in [&b"top"[..], &b"right"[..], &b"bottom"[..], &b"left"[..]] {
        let side_val = border.and_then(|b| val_get(b, side));
        let mut side_arr = PhpArray::new();
        for prop in [&b"color"[..], &b"style"[..], &b"width"[..]] {
            let v = side_val
                .and_then(|sv| val_get(sv, prop))
                .cloned()
                .unwrap_or(Value::Null);
            side_arr.insert(Key::from_bytes(prop.to_vec()), v);
        }
        border_styles.insert(Key::from_bytes(side.to_vec()), Value::Array(side_arr));
    }

    let mut block_styles = PhpArray::new();
    block_styles.insert(
        Key::from_bytes(b"border".to_vec()),
        Value::Array(border_styles),
    );

    let mut stores = StyleEngineStores::default();
    let compiled = wp_style_engine_get_styles(
        ctx,
        &mut stores,
        &Value::Array(block_styles),
        &GetStylesOptions::default(),
    )
    .ok();

    let mut out = PhpArray::new();
    if let Some(res) = compiled {
        if let Some(classnames) = res.classnames
            && !classnames.is_empty()
        {
            out.insert(
                Key::from_bytes(b"class".to_vec()),
                Value::String(classnames),
            );
        }
        if let Some(css) = res.css
            && !css.is_empty()
        {
            out.insert(Key::from_bytes(b"style".to_vec()), Value::String(css));
        }
    }
    out
}

pub fn get_block_core_avatar_border_attributes<C: ProtocolContext>(
    ctx: &mut C,
    attributes: &Value,
) -> PhpArray {
    build_border_attributes(ctx, attributes)
}

pub fn get_block_core_post_featured_image_border_attributes<C: ProtocolContext>(
    ctx: &mut C,
    attributes: &Value,
) -> PhpArray {
    build_border_attributes(ctx, attributes)
}

pub fn get_block_core_post_featured_image_overlay_element_markup<
    C: ProtocolContext + EscapeContext,
>(
    ctx: &mut C,
    attributes: &Value,
) -> String {
    let dim_ratio = val_get(attributes, b"dimRatio");
    if php_empty(dim_ratio) {
        return String::new();
    }
    let gradient = val_get(attributes, b"gradient");
    let custom_gradient = val_get(attributes, b"customGradient");
    let overlay_color = val_get(attributes, b"overlayColor");
    let custom_overlay = val_get(attributes, b"customOverlayColor");

    let has_gradient = !php_empty(gradient);
    let has_custom_gradient = !php_empty(custom_gradient);
    let has_solid_overlay = !php_empty(overlay_color);
    let has_custom_overlay = !php_empty(custom_overlay);

    let mut class_names = vec!["wp-block-post-featured-image__overlay".to_string()];
    let mut styles: Vec<String> = Vec::new();

    let border_attrs = get_block_core_post_featured_image_border_attributes(ctx, attributes);
    if let Some(v) = arr_get(&border_attrs, b"class")
        && !php_empty(Some(v))
    {
        class_names.push(val_to_string(v));
    }
    if let Some(v) = arr_get(&border_attrs, b"style")
        && !php_empty(Some(v))
    {
        styles.push(val_to_string(v));
    }

    class_names.push("has-background-dim".to_string());
    class_names.push(format!(
        "has-background-dim-{}",
        val_to_string(dim_ratio.unwrap())
    ));

    if has_solid_overlay {
        class_names.push(format!(
            "has-{}-background-color",
            val_to_string(overlay_color.unwrap())
        ));
    }
    if has_gradient || has_custom_gradient {
        class_names.push("has-background-gradient".to_string());
    }
    if has_gradient {
        class_names.push(format!(
            "has-{}-gradient-background",
            val_to_string(gradient.unwrap())
        ));
    }
    if has_custom_gradient {
        styles.push(format!(
            "background-image: {};",
            val_to_string(custom_gradient.unwrap())
        ));
    }
    if has_custom_overlay {
        styles.push(format!(
            "background-color: {};",
            val_to_string(custom_overlay.unwrap())
        ));
    }

    let cls = esc_attr_str(ctx, &class_names.join(" "));
    let safe = safecss_filter_attr(ctx, styles.join(" ").as_bytes()).unwrap_or_default();
    let sty = esc_attr_str(ctx, &String::from_utf8_lossy(&safe));
    format!("<span class=\"{cls}\" style=\"{sty}\" aria-hidden=\"true\"></span>")
}

// ---------------------------------------------------------------------------
// 9. blocks/home-link.php: block_core_home_link_build_li_wrapper_attributes
// ---------------------------------------------------------------------------

pub fn block_core_home_link_build_li_wrapper_attributes<C: ProtocolContext + EscapeContext>(
    ctx: &mut C,
    context: &Value,
    is_front_page: bool,
    is_home: bool,
    page_for_posts: i64,
    queried_object_id: i64,
) -> String {
    let colors = block_core_home_link_build_css_colors(context);
    let mut classes: Vec<String> = colors
        .css_classes
        .into_iter()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect();
    let style_attribute = String::from_utf8_lossy(&colors.inline_styles).into_owned();
    classes.push("wp-block-navigation-item".to_string());

    if is_front_page || (is_home && page_for_posts != queried_object_id) {
        classes.push("current-menu-item".to_string());
    }

    let mut parts = Vec::new();
    let trimmed_style = style_attribute.trim().trim_end_matches(';');
    if !trimmed_style.is_empty() {
        let safe = safecss_filter_attr(ctx, trimmed_style.as_bytes()).unwrap_or_default();
        let safe_str = String::from_utf8_lossy(&safe);
        if !safe_str.is_empty() {
            parts.push(format!("style=\"{}\"", esc_attr_str(ctx, &safe_str)));
        }
    }
    let mut unique_classes = Vec::new();
    let joined_classes = classes.join(" ");
    for cls in joined_classes.split_whitespace() {
        if !unique_classes.contains(&cls) {
            unique_classes.push(cls);
        }
    }
    let class_str = unique_classes.join(" ");
    if !class_str.is_empty() {
        parts.push(format!("class=\"{}\"", esc_attr_str(ctx, &class_str)));
    }
    parts.join(" ")
}

// ---------------------------------------------------------------------------
// 10, 11, 12. blocks/navigation-link.php
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct NavEntity {
    pub entity_type: String, // "post_type" | "taxonomy" | "other"
    pub name: String,
    pub label: String,
    pub builtin: bool,
    pub singular_name: Option<String>,
    pub item_link: Option<String>,
    pub item_link_description: Option<String>,
}

fn ucfirst(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => {
            let mut out = String::with_capacity(s.len());
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
            out
        }
    }
}

pub fn build_variation_for_navigation_link(entity: &NavEntity, kind: &str) -> PhpArray {
    let (default_links, default_descs): (&[&str], &[&str]) = match entity.entity_type.as_str() {
        "post_type" => (
            &["Post Link", "Page Link"],
            &["A link to a post.", "A link to a page."],
        ),
        "taxonomy" => (
            &["Tag Link", "Category Link"],
            &["A link to a tag.", "A link to a category."],
        ),
        _ => (&[], &[]),
    };

    let mut title = String::new();
    let mut is_default_title = false;
    if let Some(ref il) = entity.item_link {
        title = il.clone();
        is_default_title = default_links.contains(&title.as_str());
    }

    let mut description = String::new();
    let mut is_default_description = false;
    if let Some(ref ild) = entity.item_link_description {
        description = ild.clone();
        is_default_description = default_descs.contains(&description.as_str());
    }

    let singular = entity
        .singular_name
        .clone()
        .unwrap_or_else(|| ucfirst(&entity.name));

    if is_default_title || title.is_empty() {
        title = format!("{singular} link");
    }
    if is_default_description || description.is_empty() {
        description = " ".to_string();
    }

    let mut var_name = entity.name.clone();
    let mut attr_type = entity.name.clone();

    if entity.name == "post_tag" {
        var_name = "tag".to_string();
        attr_type = "tag".to_string();
    } else if entity.name == "post_format" {
        title = "Post Format Link".to_string();
        description = "A link to a post format".to_string();
        attr_type = "post_format".to_string();
    }

    let mut attrs = PhpArray::new();
    attrs.insert(
        Key::from_bytes(b"type".to_vec()),
        Value::String(attr_type.into_bytes()),
    );
    attrs.insert(
        Key::from_bytes(b"kind".to_vec()),
        Value::String(kind.as_bytes().to_vec()),
    );

    let mut variation = PhpArray::new();
    variation.insert(
        Key::from_bytes(b"name".to_vec()),
        Value::String(var_name.into_bytes()),
    );
    variation.insert(
        Key::from_bytes(b"title".to_vec()),
        Value::String(title.into_bytes()),
    );
    variation.insert(
        Key::from_bytes(b"description".to_vec()),
        Value::String(description.into_bytes()),
    );
    variation.insert(Key::from_bytes(b"attributes".to_vec()), Value::Array(attrs));
    variation
}

pub fn block_core_navigation_link_build_variations(
    post_types: &[NavEntity],
    taxonomies: &[NavEntity],
) -> PhpArray {
    let mut built_ins = Vec::new();
    let mut variations = Vec::new();

    for pt in post_types {
        let v = build_variation_for_navigation_link(pt, "post-type");
        if pt.builtin {
            built_ins.push(Value::Array(v));
        } else {
            variations.push(Value::Array(v));
        }
    }
    for tax in taxonomies {
        let v = build_variation_for_navigation_link(tax, "taxonomy");
        if tax.builtin {
            built_ins.push(Value::Array(v));
        } else {
            variations.push(Value::Array(v));
        }
    }

    let mut out = PhpArray::new();
    for v in built_ins.into_iter().chain(variations) {
        php_push(&mut out, v);
    }
    out
}

pub fn block_core_navigation_link_filter_variations(
    variations: &PhpArray,
    block_type_name: &str,
    post_types: &[NavEntity],
    taxonomies: &[NavEntity],
) -> PhpArray {
    if block_type_name != "core/navigation-link" {
        return variations.clone();
    }
    let generated = block_core_navigation_link_build_variations(post_types, taxonomies);
    let mut out = PhpArray::new();
    for (_, v) in generated.iter() {
        php_push(&mut out, v.clone());
    }
    for (_, v) in variations.iter() {
        php_push(&mut out, v.clone());
    }
    out
}

// ---------------------------------------------------------------------------
// 13. blocks/post-terms.php: block_core_post_terms_build_variations
// ---------------------------------------------------------------------------

pub fn block_core_post_terms_build_variations(taxonomies: &[NavEntity]) -> PhpArray {
    let mut built_ins = Vec::new();
    let mut custom = Vec::new();

    for tax in taxonomies {
        let mut attrs = PhpArray::new();
        attrs.insert(
            Key::from_bytes(b"term".to_vec()),
            Value::String(tax.name.as_bytes().to_vec()),
        );
        let mut is_active = PhpArray::new();
        php_push(&mut is_active, Value::String(b"term".to_vec()));
        let mut scope = PhpArray::new();
        php_push(&mut scope, Value::String(b"inserter".to_vec()));
        php_push(&mut scope, Value::String(b"transform".to_vec()));

        let mut variation = PhpArray::new();
        variation.insert(
            Key::from_bytes(b"name".to_vec()),
            Value::String(tax.name.as_bytes().to_vec()),
        );
        variation.insert(
            Key::from_bytes(b"title".to_vec()),
            Value::String(tax.label.as_bytes().to_vec()),
        );
        variation.insert(
            Key::from_bytes(b"description".to_vec()),
            Value::String(
                format!(
                    "Display a list of assigned terms from the taxonomy: {}",
                    tax.label
                )
                .into_bytes(),
            ),
        );
        variation.insert(Key::from_bytes(b"attributes".to_vec()), Value::Array(attrs));
        variation.insert(
            Key::from_bytes(b"isActive".to_vec()),
            Value::Array(is_active),
        );
        variation.insert(Key::from_bytes(b"scope".to_vec()), Value::Array(scope));
        if tax.name == "category" {
            variation.insert(Key::from_bytes(b"isDefault".to_vec()), Value::Bool(true));
        }

        if tax.builtin {
            built_ins.push(Value::Array(variation));
        } else {
            custom.push(Value::Array(variation));
        }
    }

    let mut out = PhpArray::new();
    for v in built_ins.into_iter().chain(custom) {
        php_push(&mut out, v);
    }
    out
}

// ---------------------------------------------------------------------------
// 14. blocks/navigation.php: block_core_navigation_sort_menu_items_by_parent_id
// ---------------------------------------------------------------------------

pub fn block_core_navigation_sort_menu_items_by_parent_id(menu_items: &PhpArray) -> PhpArray {
    let mut sorted = PhpArray::new();
    for (_, item) in menu_items.iter() {
        let order = val_get(item, b"menu_order")
            .map(|v| match v {
                Value::Int(i) => Key::Int(*i),
                _ => Key::from_bytes(val_to_bytes(v)),
            })
            .unwrap_or(Key::Int(0));
        sorted.insert(order, item.clone());
    }

    let mut by_parent = PhpArray::new();
    for (_, item) in sorted.iter() {
        let parent_key = val_get(item, b"menu_item_parent")
            .map(|v| match v {
                Value::Int(i) => Key::Int(*i),
                _ => Key::from_bytes(val_to_bytes(v)),
            })
            .unwrap_or(Key::Int(0));

        let mut group = match by_parent.get(&parent_key) {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        php_push(&mut group, item.clone());
        by_parent.insert(parent_key, Value::Array(group));
    }

    by_parent
}

// ---------------------------------------------------------------------------
// 15. blocks/page-list.php: block_core_page_list_render_nested_page_list
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn block_core_page_list_render_nested_page_list<C: EscapeContext + UrlContext + KsesContext>(
    ctx: &mut C,
    submenu_visibility: &str,
    show_submenu_icons: bool,
    is_navigation_child: bool,
    nested_pages: &Value,
    is_nested: bool,
    active_page_ancestor_ids: &[i64],
    colors: &Value,
    depth: i64,
    front_page_id: i64,
) -> Option<String> {
    if php_empty(Some(nested_pages)) {
        return None;
    }
    let pages = match nested_pages {
        Value::Array(a) => a,
        _ => return Some(String::new()),
    };

    let open_on_click = submenu_visibility == "click";
    let open_on_hover = submenu_visibility == "hover";
    let open_always = submenu_visibility == "always";
    let mut markup = String::new();

    for (_, page) in pages.iter() {
        let is_active = !php_empty(val_get(page, b"is_active"));
        let mut css_class = if is_active {
            " current-menu-item".to_string()
        } else {
            String::new()
        };
        let aria_current = if is_active {
            " aria-current=\"page\""
        } else {
            ""
        };
        let mut style_attribute = String::new();

        let page_id_val = val_get(page, b"page_id");
        let page_id_int = match page_id_val {
            Some(Value::Int(i)) => *i,
            Some(v) => php_intval(&val_to_string(v)),
            None => 0,
        };
        let is_ancestor = match page_id_val {
            Some(Value::Int(i)) => active_page_ancestor_ids.contains(i),
            _ => false,
        };
        if is_ancestor {
            css_class.push_str(" current-menu-ancestor");
        }

        let children = val_get(page, b"children").filter(|v| !matches!(v, Value::Null));
        let has_children = children.is_some();
        if has_children {
            css_class.push_str(" has-child");
        }

        if is_navigation_child {
            css_class.push_str(" wp-block-navigation-item");
            if open_on_click {
                css_class.push_str(" open-on-click");
            } else if open_on_hover && show_submenu_icons {
                css_class.push_str(" open-on-hover-click");
            } else if open_always {
                css_class.push_str(" open-always");
            }
        }

        let nav_child_content_class = if is_navigation_child {
            " wp-block-navigation-item__content"
        } else {
            ""
        };

        if ((0 < depth && !is_nested) || is_nested)
            && let (Some(Value::Array(overlay_cls)), Some(overlay_sty)) = (
                val_get(colors, b"overlay_css_classes"),
                val_get(colors, b"overlay_inline_styles"),
            )
            && !matches!(overlay_sty, Value::Null)
        {
            let joined: Vec<String> = overlay_cls.iter().map(|(_, v)| val_to_string(v)).collect();
            css_class.push(' ');
            css_class.push_str(joined.join(" ").trim());
            let sty_str = val_to_string(overlay_sty);
            if !sty_str.is_empty() {
                style_attribute = format!(" style=\"{}\"", esc_attr_str(ctx, &sty_str));
            }
        }

        if page_id_int == front_page_id {
            css_class.push_str(" menu-item-home");
        }

        let raw_title = val_get(page, b"title");
        let title_str = if !php_empty(raw_title) {
            val_to_string(raw_title.unwrap())
        } else {
            "(no title)".to_string()
        };

        let stripped = strip_all_tags::<()>(&Value::String(title_str.as_bytes().to_vec()), false)
            .unwrap_or_default();
        let aria_label = format!("{} submenu", String::from_utf8_lossy(&stripped));

        let kses_title_bytes = match kses_post(ctx, title_str.as_bytes()) {
            Ok(cleaned) => cleaned,
            Err(_) => wprs_formatting::escaping::esc_html(ctx, title_str.as_bytes())
                .map(|v| v.to_string_bytes())
                .unwrap_or_default(),
        };
        let kses_title = String::from_utf8_lossy(&kses_title_bytes);

        markup.push_str("<li class=\"wp-block-pages-list__item");
        markup.push_str(&esc_attr_str(ctx, &css_class));
        markup.push('"');
        markup.push_str(&style_attribute);
        markup.push('>');

        if has_children && is_navigation_child && open_on_click {
            markup.push_str("<button aria-label=\"");
            markup.push_str(&esc_attr_str(ctx, &aria_label));
            markup.push_str("\" class=\"");
            markup.push_str(&esc_attr_str(ctx, nav_child_content_class));
            markup.push_str(" wp-block-navigation-submenu__toggle\" aria-expanded=\"false\">");
            markup.push_str(&kses_title);
            markup.push_str("</button><span class=\"wp-block-page-list__submenu-icon wp-block-navigation__submenu-icon\"><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"12\" height=\"12\" viewBox=\"0 0 12 12\" fill=\"none\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M1.50002 4L6.00002 8L10.5 4\" stroke-width=\"1.5\"></path></svg></span>");
        } else {
            let link_raw = val_get(page, b"link").map(val_to_bytes).unwrap_or_default();
            let link_esc = esc_url(
                ctx,
                Value::String(link_raw),
                Value::Null,
                Value::String(b"display".to_vec()),
            )
            .map(|v| val_to_string(&v))
            .unwrap_or_default();
            markup.push_str("<a class=\"wp-block-pages-list__item__link");
            markup.push_str(&esc_attr_str(ctx, nav_child_content_class));
            markup.push_str("\" href=\"");
            markup.push_str(&link_esc);
            markup.push('"');
            markup.push_str(aria_current);
            markup.push('>');
            markup.push_str(&kses_title);
            markup.push_str("</a>");
        }

        if let Some(kids) = children {
            if is_navigation_child && show_submenu_icons && !open_on_click {
                markup.push_str("<button aria-label=\"");
                markup.push_str(&esc_attr_str(ctx, &aria_label));
                markup.push_str("\" class=\"wp-block-navigation__submenu-icon wp-block-navigation-submenu__toggle\" aria-expanded=\"false\">");
                markup.push_str("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"12\" height=\"12\" viewBox=\"0 0 12 12\" fill=\"none\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M1.50002 4L6.00002 8L10.5 4\" stroke-width=\"1.5\"></path></svg>");
                markup.push_str("</button>");
            }
            markup.push_str("<ul class=\"wp-block-navigation__submenu-container\">");
            if let Some(sub) = block_core_page_list_render_nested_page_list(
                ctx,
                submenu_visibility,
                show_submenu_icons,
                is_navigation_child,
                kids,
                is_nested,
                active_page_ancestor_ids,
                colors,
                depth + 1,
                front_page_id,
            ) {
                markup.push_str(&sub);
            }
            markup.push_str("</ul>");
        }
        markup.push_str("</li>");
    }

    Some(markup)
}

// ---------------------------------------------------------------------------
// 16, 17, 18. blocks/footnotes.php
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct PostTypeSupportInfo {
    pub name: String,
    pub show_in_rest: bool,
    pub editor: bool,
    pub custom_fields: bool,
    pub revisions: bool,
}

pub fn register_block_core_footnotes_post_meta(post_types: &[PostTypeSupportInfo]) -> Vec<String> {
    let mut registered = Vec::new();
    for pt in post_types {
        if pt.show_in_rest && pt.editor && pt.custom_fields && pt.revisions {
            registered.push(pt.name.clone());
        }
    }
    registered
}

pub fn wp_add_footnotes_to_revision(mut fields: PhpArray) -> PhpArray {
    fields.insert(
        Key::from_bytes(b"footnotes".to_vec()),
        Value::String(b"Footnotes".to_vec()),
    );
    fields
}

pub fn wp_get_footnotes_from_revision(
    meta: &BTreeMap<(i64, String), Value>,
    revision_id: i64,
    field: &str,
) -> Value {
    meta.get(&(revision_id, field.to_string()))
        .cloned()
        .unwrap_or_else(|| Value::String(Vec::new()))
}

// ---------------------------------------------------------------------------
// 19..26. blocks/site-logo.php
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
pub struct SiteLogoEnv {
    pub options: BTreeMap<String, Value>,
    pub theme_mods: BTreeMap<String, Value>,
    pub ignore_site_logo_changes: bool,
    pub supports_custom_logo: bool,
    pub stylesheet: String,
    pub actions: Vec<(String, String, i64, i64)>,
    pub registered_settings: BTreeMap<String, PhpArray>,
}

pub fn register_block_core_site_logo_setting(env: &mut SiteLogoEnv) {
    let mut rest = PhpArray::new();
    rest.insert(
        Key::from_bytes(b"name".to_vec()),
        Value::String(b"site_logo".to_vec()),
    );
    let mut args = PhpArray::new();
    args.insert(
        Key::from_bytes(b"group".to_vec()),
        Value::String(b"general".to_vec()),
    );
    args.insert(
        Key::from_bytes(b"show_in_rest".to_vec()),
        Value::Array(rest),
    );
    args.insert(
        Key::from_bytes(b"type".to_vec()),
        Value::String(b"integer".to_vec()),
    );
    args.insert(
        Key::from_bytes(b"label".to_vec()),
        Value::String(b"Logo".to_vec()),
    );
    args.insert(
        Key::from_bytes(b"description".to_vec()),
        Value::String(b"Site logo.".to_vec()),
    );
    env.registered_settings
        .insert("site_logo".to_string(), args);
}

pub fn register_block_core_site_icon_setting(env: &mut SiteLogoEnv) {
    let mut args = PhpArray::new();
    args.insert(
        Key::from_bytes(b"group".to_vec()),
        Value::String(b"general".to_vec()),
    );
    args.insert(Key::from_bytes(b"show_in_rest".to_vec()), Value::Bool(true));
    args.insert(
        Key::from_bytes(b"type".to_vec()),
        Value::String(b"integer".to_vec()),
    );
    args.insert(
        Key::from_bytes(b"label".to_vec()),
        Value::String(b"Icon".to_vec()),
    );
    args.insert(
        Key::from_bytes(b"description".to_vec()),
        Value::String(b"Site icon.".to_vec()),
    );
    env.registered_settings
        .insert("site_icon".to_string(), args);
}

pub fn _override_custom_logo_theme_mod(env: &SiteLogoEnv, custom_logo: Value) -> Value {
    match env.options.get("site_logo") {
        Some(v) if !matches!(v, Value::Bool(false)) => v.clone(),
        _ => custom_logo,
    }
}

pub fn _sync_custom_logo_to_site_logo(env: &mut SiteLogoEnv, value: Value) -> Value {
    if php_empty(Some(&value)) {
        env.options.remove("site_logo");
    } else {
        env.options.insert("site_logo".to_string(), value.clone());
    }
    value
}

pub fn _delete_site_logo_on_remove_custom_logo(
    env: &mut SiteLogoEnv,
    old_value: &Value,
    value: &Value,
) {
    if env.ignore_site_logo_changes {
        return;
    }
    let had_old = val_get(old_value, b"custom_logo").is_some_and(|v| !matches!(v, Value::Null));
    let has_new = val_get(value, b"custom_logo").is_some_and(|v| !matches!(v, Value::Null));
    if had_old && !has_new {
        env.options.remove("site_logo");
    }
}

pub fn _delete_site_logo_on_remove_theme_mods(env: &mut SiteLogoEnv) {
    if env.ignore_site_logo_changes {
        return;
    }
    if env.supports_custom_logo {
        env.options.remove("site_logo");
    }
}

pub fn _delete_site_logo_on_remove_custom_logo_on_setup_theme(env: &mut SiteLogoEnv) {
    let theme = env.stylesheet.clone();
    env.actions.push((
        format!("update_option_theme_mods_{theme}"),
        "_delete_site_logo_on_remove_custom_logo".to_string(),
        10,
        2,
    ));
    env.actions.push((
        format!("delete_option_theme_mods_{theme}"),
        "_delete_site_logo_on_remove_theme_mods".to_string(),
        10,
        1,
    ));
}

pub fn _delete_custom_logo_on_remove_site_logo(env: &mut SiteLogoEnv) {
    env.ignore_site_logo_changes = true;
    env.theme_mods.remove("custom_logo");
    env.ignore_site_logo_changes = false;
}

// ---------------------------------------------------------------------------
// 27..30. theme-previews.php
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ThemePreviewInfo {
    pub stylesheet: String,
    pub template: String,
    pub has_error: bool,
}

pub fn wp_get_theme_preview_path<C: EscapeContext>(
    ctx: &mut C,
    current_stylesheet: Option<Value>,
    can_switch_themes: bool,
    get_param: Option<&str>,
    current_filter: &str,
    themes: &BTreeMap<String, ThemePreviewInfo>,
) -> Value {
    let fallback = current_stylesheet.unwrap_or(Value::Null);
    if !can_switch_themes {
        return fallback;
    }
    let preview_stylesheet = match get_param {
        Some(raw) if !raw.is_empty() && raw != "0" => {
            let unslashed = wp_unslash(Value::String(raw.as_bytes().to_vec()));
            let sanitized = sanitize_text_field(ctx, unslashed.clone())
                .map(|v| val_to_string(&v))
                .unwrap_or_else(|_| val_to_string(&unslashed));
            Some(sanitized)
        }
        _ => None,
    };
    let lookup_key = preview_stylesheet.unwrap_or_default();
    if let Some(theme) = themes.get(&lookup_key)
        && !theme.has_error
    {
        let path = if current_filter == "template" {
            &theme.template
        } else {
            &theme.stylesheet
        };
        let sanitized = sanitize_text_field(ctx, Value::String(path.as_bytes().to_vec()))
            .map(|v| val_to_bytes(&v))
            .unwrap_or_else(|_| path.as_bytes().to_vec());
        return Value::String(sanitized);
    }
    fallback
}

pub fn wp_attach_theme_preview_middleware<C: EscapeContext>(
    ctx: &mut C,
    can_switch_themes: bool,
    get_param: &str,
) -> Option<String> {
    if !can_switch_themes {
        return None;
    }
    let unslashed = wp_unslash(Value::String(get_param.as_bytes().to_vec()));
    let clean = sanitize_text_field(ctx, unslashed.clone())
        .map(|v| val_to_string(&v))
        .unwrap_or_else(|_| val_to_string(&unslashed));
    Some(format!(
        "wp.apiFetch.use( wp.apiFetch.createThemePreviewMiddleware( {} ) );",
        php_json_encode_hex_tag_unescaped_slashes(&clean)
    ))
}

pub fn wp_block_theme_activate_nonce(nonce_value: &str) -> String {
    format!(
        "\t<script>\n\t\twindow.WP_BLOCK_THEME_ACTIVATE_NONCE = {};\n\t</script>\n\t",
        php_json_encode_hex_tag_unescaped_slashes(nonce_value)
    )
}

pub fn wp_initialize_theme_preview_hooks(
    get_param: Option<&str>,
) -> Vec<(&'static str, &'static str)> {
    match get_param {
        Some(s) if !s.is_empty() && s != "0" => vec![
            ("stylesheet", "wp_get_theme_preview_path"),
            ("template", "wp_get_theme_preview_path"),
            ("init", "wp_attach_theme_preview_middleware"),
            ("admin_head", "wp_block_theme_activate_nonce"),
        ],
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// 31 & 32. theme-templates.php
// ---------------------------------------------------------------------------

pub fn wp_enqueue_block_template_skip_link(
    has_footer_action: &mut bool,
    supports_block_templates: bool,
    current_template_content: &str,
    enqueued_styles: &mut Vec<String>,
) {
    if !*has_footer_action {
        return;
    }
    *has_footer_action = false;
    if !supports_block_templates {
        return;
    }
    if current_template_content.is_empty() || current_template_content == "0" {
        return;
    }
    let handle = "wp-block-template-skip-link".to_string();
    if !enqueued_styles.contains(&handle) {
        enqueued_styles.push(handle);
    }
}

pub fn wp_enable_block_templates(
    is_block_theme: bool,
    has_theme_json: bool,
    supports_block_templates: &mut bool,
) {
    if is_block_theme || has_theme_json {
        *supports_block_templates = true;
    }
}

// ---------------------------------------------------------------------------
// 33..36. blocks/calendar.php
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
pub struct CalendarEnv {
    pub is_multisite: bool,
    pub post_count: i64,
    pub cached_option: Option<Value>,
    pub db_has_published_post: bool,
    pub update_calls: usize,
}

pub fn block_core_calendar_update_has_published_posts(env: &mut CalendarEnv) -> bool {
    env.update_calls += 1;
    let has = env.db_has_published_post;
    env.cached_option = Some(Value::Bool(has));
    has
}

pub fn block_core_calendar_has_published_posts(env: &mut CalendarEnv) -> bool {
    if env.is_multisite {
        return 0 < env.post_count;
    }
    if let Some(ref v) = env.cached_option
        && !matches!(v, Value::Null)
    {
        return !php_empty(Some(v));
    }
    block_core_calendar_update_has_published_posts(env)
}

pub fn block_core_calendar_update_has_published_post_on_delete(
    env: &mut CalendarEnv,
    post: Option<(&str, &str)>,
) {
    let Some((post_status, post_type)) = post else {
        return;
    };
    if post_status != "publish" || post_type != "post" {
        return;
    }
    block_core_calendar_update_has_published_posts(env);
}

pub fn block_core_calendar_update_has_published_post_on_transition_post_status(
    env: &mut CalendarEnv,
    new_status: &str,
    old_status: &str,
    post_type: &str,
) {
    if new_status == old_status {
        return;
    }
    if post_type != "post" {
        return;
    }
    if new_status != "publish" && old_status != "publish" {
        return;
    }
    block_core_calendar_update_has_published_posts(env);
}
