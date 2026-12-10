//! class-wp-duotone.php: `WP_Duotone` color parsing (`colord_*`), preset and
//! custom duotone filter rendering, CSS/SVG generation, block support
//! registration/migration, and classic-theme image outer container restoration.
use crate::{ThemeContext, ThemeError};
use wprs_html::tag_processor::{Query, TagProcessor};
use wprs_php::{Key, Value};

/// RGBA color value produced by `WP_Duotone::colord_*`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

/// HSLA color value used by `WP_Duotone::colord_*`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hsla {
    pub h: f64,
    pub s: f64,
    pub l: f64,
    pub a: f64,
}

/// HSVA color value used by `WP_Duotone::colord_*`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hsva {
    pub h: f64,
    pub s: f64,
    pub v: f64,
    pub a: f64,
}

/// `WP_Duotone::colord_clamp( $number, $min = 0, $max = 1 )`.
pub fn colord_clamp(number: f64, min: f64, max: f64) -> f64 {
    if number > max {
        max
    } else if number > min {
        number
    } else {
        min
    }
}

/// `WP_Duotone::colord_clamp_hue( $degrees )`.
///
/// Mirrors PHP's `$degrees % 360` integer truncation before modulo, and the
/// `$degrees > 0 ? $degrees : $degrees + 360` range adjustment (so `0` yields `360`).
pub fn colord_clamp_hue(degrees: f64) -> f64 {
    let degrees = if degrees.is_finite() {
        (degrees as i64) % 360
    } else {
        0
    };
    if degrees > 0 {
        degrees as f64
    } else {
        (degrees + 360) as f64
    }
}

/// `WP_Duotone::colord_parse_hue( $value, $unit = 'deg' )`.
pub fn colord_parse_hue(value: f64, unit: &str) -> f64 {
    let factor = match unit {
        "grad" => 360.0 / 400.0,
        "turn" => 360.0,
        "rad" => 360.0 / (std::f64::consts::PI * 2.0),
        _ => 1.0,
    };
    value * factor
}

/// `WP_Duotone::colord_parse_hex( $hex )`.
pub fn colord_parse_hex(hex: &str) -> Option<Rgba> {
    let groups = wprs_php::pcre::preg_match(b"/^#([0-9a-f]{3,8})$/i", hex.as_bytes()).ok()??;
    let (start, end) = groups.get(1).copied().flatten()?;
    let hex = &hex.as_bytes()[start..end];
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
    let (r, g, b, a) = if hex.len() <= 4 {
        let double = |c: u8| byte(&[c, c]);
        (
            double(hex[0])?,
            double(hex[1])?,
            double(hex[2])?,
            if hex.len() == 4 {
                Some(double(hex[3])?)
            } else {
                None
            },
        )
    } else if hex.len() == 6 || hex.len() == 8 {
        (
            byte(&hex[0..2])?,
            byte(&hex[2..4])?,
            byte(&hex[4..6])?,
            if hex.len() == 8 {
                Some(byte(&hex[6..8])?)
            } else {
                None
            },
        )
    } else {
        return None;
    };
    Some(Rgba {
        r: f64::from(r),
        g: f64::from(g),
        b: f64::from(b),
        a: match a {
            None => 1.0,
            Some(a) => php_round2(f64::from(a) / 255.0),
        },
    })
}

/// `WP_Duotone::colord_clamp_rgba( $rgba )`.
pub fn colord_clamp_rgba(rgba: Rgba) -> Rgba {
    Rgba {
        r: colord_clamp(rgba.r, 0.0, 255.0),
        g: colord_clamp(rgba.g, 0.0, 255.0),
        b: colord_clamp(rgba.b, 0.0, 255.0),
        a: colord_clamp(rgba.a, 0.0, 1.0),
    }
}

/// `WP_Duotone::colord_parse_rgba_string( $input )`.
pub fn colord_parse_rgba_string(input: &str) -> Option<Rgba> {
    let bytes = input.as_bytes();
    let groups = wprs_php::pcre::preg_match(
        br"/^rgba?\(\s*([+-]?\d*\.?\d+)(%)?\s*,\s*([+-]?\d*\.?\d+)(%)?\s*,\s*([+-]?\d*\.?\d+)(%)?\s*(?:,\s*([+-]?\d*\.?\d+)(%)?\s*)?\)$/i",
        bytes,
    )
    .ok()
    .flatten()
    .or_else(|| {
        wprs_php::pcre::preg_match(
            br"/^rgba?\(\s*([+-]?\d*\.?\d+)(%)?\s+([+-]?\d*\.?\d+)(%)?\s+([+-]?\d*\.?\d+)(%)?\s*(?:\/\s*([+-]?\d*\.?\d+)(%)?\s*)?\)$/i",
            bytes,
        )
        .ok()
        .flatten()
    })?;

    let part = |idx: usize| -> &str {
        groups
            .get(idx)
            .copied()
            .flatten()
            .and_then(|(s, e)| std::str::from_utf8(&bytes[s..e]).ok())
            .unwrap_or("")
    };
    let m1 = part(1);
    let m2 = part(2);
    let m3 = part(3);
    let m4 = part(4);
    let m5 = part(5);
    let m6 = part(6);
    let m7 = part(7);
    let m8 = part(8);

    if m2 != m4 || m4 != m6 {
        return None;
    }

    let parse_f = |s: &str| s.parse::<f64>().unwrap_or(0.0);
    Some(colord_clamp_rgba(Rgba {
        r: parse_f(m1) / if !m2.is_empty() { 100.0 / 255.0 } else { 1.0 },
        g: parse_f(m3) / if !m4.is_empty() { 100.0 / 255.0 } else { 1.0 },
        b: parse_f(m5) / if !m6.is_empty() { 100.0 / 255.0 } else { 1.0 },
        a: if m7.is_empty() {
            1.0
        } else {
            parse_f(m7) / if !m8.is_empty() { 100.0 } else { 1.0 }
        },
    }))
}

/// `WP_Duotone::colord_clamp_hsla( $hsla )`.
pub fn colord_clamp_hsla(hsla: Hsla) -> Hsla {
    Hsla {
        h: colord_clamp_hue(hsla.h),
        s: colord_clamp(hsla.s, 0.0, 100.0),
        l: colord_clamp(hsla.l, 0.0, 100.0),
        a: colord_clamp(hsla.a, 0.0, 1.0),
    }
}

/// `WP_Duotone::colord_hsva_to_rgba( $hsva )`.
pub fn colord_hsva_to_rgba(hsva: Hsva) -> Rgba {
    let h = (hsva.h / 360.0) * 6.0;
    let s = hsva.s / 100.0;
    let v = hsva.v / 100.0;
    let a = hsva.a;

    let hh = h.floor();
    let b = v * (1.0 - s);
    let c = v * (1.0 - (h - hh) * s);
    let d = v * (1.0 - (1.0 - h + hh) * s);
    let module = ((hh as i64).rem_euclid(6)) as usize;

    let r = [v, c, b, b, d, v][module] * 255.0;
    let g = [d, v, v, c, b, b][module] * 255.0;
    let bl = [b, b, d, v, v, c][module] * 255.0;
    Rgba { r, g, b: bl, a }
}

/// `WP_Duotone::colord_hsla_to_hsva( $hsla )`.
pub fn colord_hsla_to_hsva(hsla: Hsla) -> Hsva {
    let h = hsla.h;
    let mut s = hsla.s;
    let l = hsla.l;
    let a = hsla.a;

    s *= (if l < 50.0 { l } else { 100.0 - l }) / 100.0;

    Hsva {
        h,
        s: if s > 0.0 {
            ((2.0 * s) / (l + s)) * 100.0
        } else {
            0.0
        },
        v: l + s,
        a,
    }
}

/// `WP_Duotone::colord_hsla_to_rgba( $hsla )`.
pub fn colord_hsla_to_rgba(hsla: Hsla) -> Rgba {
    colord_hsva_to_rgba(colord_hsla_to_hsva(hsla))
}

/// `WP_Duotone::colord_parse_hsla_string( $input )`.
pub fn colord_parse_hsla_string(input: &str) -> Option<Rgba> {
    let bytes = input.as_bytes();
    let groups = wprs_php::pcre::preg_match(
        br"/^hsla?\(\s*([+-]?\d*\.?\d+)(deg|rad|grad|turn)?\s*,\s*([+-]?\d*\.?\d+)%\s*,\s*([+-]?\d*\.?\d+)%\s*(?:,\s*([+-]?\d*\.?\d+)(%)?\s*)?\)$/i",
        bytes,
    )
    .ok()
    .flatten()
    .or_else(|| {
        wprs_php::pcre::preg_match(
            br"/^hsla?\(\s*([+-]?\d*\.?\d+)(deg|rad|grad|turn)?\s+([+-]?\d*\.?\d+)%\s+([+-]?\d*\.?\d+)%\s*(?:\/\s*([+-]?\d*\.?\d+)(%)?\s*)?\)$/i",
            bytes,
        )
        .ok()
        .flatten()
    })?;

    let part = |idx: usize| -> &str {
        groups
            .get(idx)
            .copied()
            .flatten()
            .and_then(|(s, e)| std::str::from_utf8(&bytes[s..e]).ok())
            .unwrap_or("")
    };
    let m1 = part(1);
    let m2 = part(2);
    let m3 = part(3);
    let m4 = part(4);
    let m5 = part(5);
    let m6 = part(6);

    let parse_f = |s: &str| s.parse::<f64>().unwrap_or(0.0);
    let hsla = colord_clamp_hsla(Hsla {
        h: colord_parse_hue(parse_f(m1), m2),
        s: parse_f(m3),
        l: parse_f(m4),
        a: if m5.is_empty() {
            1.0
        } else {
            parse_f(m5) / if !m6.is_empty() { 100.0 } else { 1.0 }
        },
    });
    Some(colord_hsla_to_rgba(hsla))
}

/// `WP_Duotone::colord_parse( $input )`.
pub fn colord_parse(input: &str) -> Option<Rgba> {
    colord_parse_hex(input)
        .or_else(|| colord_parse_rgba_string(input))
        .or_else(|| colord_parse_hsla_string(input))
}

/// `WP_Duotone::get_slug_from_attribute( $duotone_attr )`.
pub fn get_slug_from_attribute(duotone_attr: &serde_json::Value) -> Result<String, ThemeError> {
    let Some(s) = duotone_attr.as_str() else {
        return Ok(String::new());
    };
    let slug = slug_from_attribute(s.as_bytes())?;
    Ok(String::from_utf8_lossy(&slug).into_owned())
}

/// `WP_Duotone::get_css_custom_property_name( $slug )`.
pub fn get_css_custom_property_name(slug: &str) -> String {
    format!("--wp--preset--duotone--{slug}")
}

/// `WP_Duotone::get_filter_id( $slug )`.
pub fn get_filter_id(slug: &str) -> String {
    format!("wp-duotone-{slug}")
}

/// `WP_Duotone::get_css_var( $slug )`.
pub fn get_css_var(slug: &str) -> String {
    let name = get_css_custom_property_name(slug);
    format!("var({name})")
}

/// `WP_Duotone::get_filter_url( $filter_id )`.
pub fn get_filter_url(filter_id: &str) -> String {
    format!("url(#{filter_id})")
}

/// `WP_Duotone::is_preset( $duotone_attr )` against a map of global styles presets.
pub fn is_preset_in(
    duotone_attr: &serde_json::Value,
    presets: &serde_json::Map<String, serde_json::Value>,
) -> Result<bool, ThemeError> {
    if !duotone_attr.is_string() {
        return Ok(false);
    }
    let slug = get_slug_from_attribute(duotone_attr)?;
    let filter_id = get_filter_id(&slug);
    Ok(presets.contains_key(&filter_id))
}

/// `WP_Duotone::get_all_global_styles_presets()` from resolved global settings data.
pub fn get_all_global_styles_presets_from_data(
    data: &serde_json::Value,
) -> Result<serde_json::Map<String, serde_json::Value>, ThemeError> {
    let mut presets = serde_json::Map::new();
    if let Some(origins) = data["settings"]["color"]["duotone"].as_object() {
        for list in origins.values() {
            for preset in list.as_array().into_iter().flatten() {
                if let Some(slug) = preset["slug"].as_str() {
                    let filter_id = get_filter_id(&crate::stylesheet::kebab_case(slug)?);
                    presets.insert(filter_id, preset.clone());
                }
            }
        }
    }
    Ok(presets)
}

/// `WP_Duotone::get_all_global_style_block_names()` for a bundled theme without user overrides.
pub fn get_all_global_style_block_names_for_theme(
    theme: &'static crate::bundled::Bundled,
) -> Result<serde_json::Map<String, serde_json::Value>, ThemeError> {
    let resolved = crate::theme_json::resolve_merged_data(theme, serde_json::Value::Null)?;
    let mut map = serde_json::Map::new();
    for (k, v) in resolved.duotone_block_names()?.iter() {
        map.insert(k.clone(), serde_json::Value::String(v.clone()));
    }
    Ok(map)
}

/// `WP_Duotone::get_filter_css_property_value_from_preset( $preset )`.
pub fn get_filter_css_property_value_from_preset(preset: &serde_json::Value) -> String {
    if let Some(colors) = preset.get("colors").and_then(serde_json::Value::as_str) {
        return colors.to_owned();
    }
    let filter_id = get_filter_id_from_preset(preset);
    format!("url(#{filter_id})")
}

/// `WP_Duotone::get_svg_definitions( $sources )` (pure, SCRIPT_DEBUG off).
pub fn get_svg_definitions(sources: &serde_json::Map<String, serde_json::Value>) -> String {
    let mut svgs = String::new();
    for (filter_id, filter_data) in sources {
        let colors: Vec<String> = filter_data
            .get("colors")
            .and_then(serde_json::Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        svgs.push_str(&get_filter_svg(filter_id, &colors));
    }
    svgs
}

/// `WP_Duotone::get_global_styles_presets( $sources )`.
pub fn get_global_styles_presets(sources: &serde_json::Map<String, serde_json::Value>) -> String {
    let mut css = String::from(":root{");
    for (filter_id, filter_data) in sources {
        let slug = filter_data
            .get("slug")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let css_property_name = get_css_custom_property_name(slug);
        let declaration_value = match filter_data
            .get("colors")
            .and_then(serde_json::Value::as_str)
        {
            Some(s) => s.to_owned(),
            None => get_filter_url(filter_id),
        };
        css.push_str(&format!("{css_property_name}:{declaration_value};"));
    }
    css.push('}');
    css
}

/// `WP_Duotone::register_duotone_support( $block_type )`.
pub fn register_duotone_support(block_type: &mut serde_json::Value) {
    let has_support = block_type
        .get("supports")
        .and_then(|s| s.get("filter"))
        .and_then(|f| f.get("duotone"))
        .is_some_and(json_truthy);
    if !has_support {
        return;
    }
    let Some(obj) = block_type.as_object_mut() else {
        return;
    };
    let needs_init = !obj
        .get("attributes")
        .is_some_and(serde_json::Value::is_object);
    if needs_init {
        obj.insert("attributes".into(), serde_json::json!({}));
    }
    if let Some(attrs) = obj
        .get_mut("attributes")
        .and_then(serde_json::Value::as_object_mut)
        && !attrs.contains_key("style")
    {
        attrs.insert("style".into(), serde_json::json!({"type": "object"}));
    }
}

/// `WP_Duotone::migrate_experimental_duotone_support_flag( $settings, $metadata )`.
pub fn migrate_experimental_duotone_support_flag(
    mut settings: serde_json::Value,
    metadata: &serde_json::Value,
) -> serde_json::Value {
    let duotone_support = metadata
        .get("supports")
        .and_then(|s| s.get("color"))
        .and_then(|c| c.get("__experimentalDuotone"));
    let already_set = settings
        .get("supports")
        .and_then(|s| s.get("filter"))
        .and_then(|f| f.get("duotone"))
        .is_some_and(|v| !v.is_null());
    if !already_set
        && let Some(val) = duotone_support
        && !val.is_null()
    {
        let flag = serde_json::Value::Bool(json_truthy(val));
        set_nested_json(&mut settings, &["supports", "filter", "duotone"], flag);
    }
    settings
}

/// `WP_Duotone::get_selector( $block_type )`.
pub fn get_selector(block_type: &serde_json::Value) -> Option<String> {
    if !block_type.is_object() {
        return None;
    }
    let duotone_support = block_type
        .get("supports")
        .and_then(|s| s.get("filter"))
        .and_then(|f| f.get("duotone"))
        .is_some_and(json_truthy);
    if !duotone_support {
        return None;
    }
    let root_selector = block_css_selector(block_type, None, false)?;
    if let Some(exp) = block_type
        .get("supports")
        .and_then(|s| s.get("color"))
        .and_then(|c| c.get("__experimentalDuotone"))
        && json_truthy(exp)
    {
        return Some(match exp.as_str() {
            Some(sel) => crate::stylesheet::scope_selector(&root_selector, sel),
            None => root_selector,
        });
    }
    block_css_selector(block_type, Some(&["filter", "duotone"]), true)
}

/// `WP_Duotone::restore_image_outer_container( $block_content )`.
pub fn restore_image_outer_container(block_content: &[u8], has_theme_json: bool) -> Vec<u8> {
    if has_theme_json {
        return block_content.to_vec();
    }
    let mut tags = TagProcessor::new(block_content);
    let wrapper_query = Query {
        tag_name: Some(b"div".to_vec()),
        class_name: Some(b"wp-block-image".to_vec()),
        match_offset: 1,
        visit_closers: false,
    };
    if !tags.next_tag(Some(&wrapper_query)) {
        return block_content.to_vec();
    }
    tags.set_bookmark(b"wrapper-div");
    tags.next_tag(None);
    for classname in tags.class_list() {
        if classname.starts_with(b"wp-duotone") {
            tags.remove_class(&classname);
            tags.seek(b"wrapper-div");
            tags.add_class(&classname);
            break;
        }
    }
    tags.get_updated_html()
}

/// `WP_Duotone::add_editor_settings( $settings )` given the resolved global styles presets.
pub fn add_editor_settings(
    mut settings: serde_json::Value,
    global_styles_presets: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    if global_styles_presets.is_empty() {
        return settings;
    }
    let Some(obj) = settings.as_object_mut() else {
        return settings;
    };
    if !obj.get("styles").is_some_and(serde_json::Value::is_array) {
        obj.insert("styles".into(), serde_json::json!([]));
    }
    if let Some(styles) = obj
        .get_mut("styles")
        .and_then(serde_json::Value::as_array_mut)
    {
        styles.push(serde_json::json!({
            "assets": get_svg_definitions(global_styles_presets),
            "__unstableType": "svgs",
            "isGlobalStyles": false,
        }));
        styles.push(serde_json::json!({
            "css": get_global_styles_presets(global_styles_presets),
            "__unstableType": "presets",
            "isGlobalStyles": false,
        }));
    }
    settings
}

fn json_truthy(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        serde_json::Value::String(s) => !s.is_empty() && s != "0",
        serde_json::Value::Array(a) => !a.is_empty(),
        serde_json::Value::Object(m) => !m.is_empty(),
    }
}

fn set_nested_json(root: &mut serde_json::Value, path: &[&str], value: serde_json::Value) {
    let Some((&first, rest)) = path.split_first() else {
        return;
    };
    if !root.is_object() {
        *root = serde_json::json!({});
    }
    let obj = root.as_object_mut().expect("object");
    if rest.is_empty() {
        obj.insert(first.to_owned(), value);
    } else {
        let entry = obj
            .entry(first.to_owned())
            .or_insert_with(|| serde_json::json!({}));
        set_nested_json(entry, rest, value);
    }
}

fn block_default_classname(name: &str) -> String {
    let mut class = format!("wp-block-{}", name.replace('/', "-"));
    if let Some(stripped) = class.strip_prefix("wp-block-core-") {
        class = format!("wp-block-{stripped}");
    }
    class
}

fn block_css_selector(
    block_type: &serde_json::Value,
    target: Option<&[&str]>,
    fallback: bool,
) -> Option<String> {
    let root_selector = block_type
        .get("selectors")
        .and_then(|s| s.get("root"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            block_type
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(|n| format!(".{}", block_default_classname(n)))
        });
    let Some(path) = target else {
        return root_selector;
    };
    if let Some(selectors) = block_type.get("selectors") {
        // Check exact path first.
        let mut cur = selectors;
        let mut found = true;
        for seg in path {
            if let Some(next) = cur.get(*seg) {
                cur = next;
            } else {
                found = false;
                break;
            }
        }
        if found {
            if let Some(s) = cur.as_str() {
                return Some(s.to_owned());
            }
            if let Some(s) = cur.get("root").and_then(serde_json::Value::as_str) {
                return Some(s.to_owned());
            }
        }
        // Fallback to parent feature selector if requested.
        if fallback
            && path.len() > 1
            && let Some(parent) = selectors.get(path[0])
        {
            if let Some(s) = parent.as_str() {
                return Some(s.to_owned());
            }
            if let Some(s) = parent.get("root").and_then(serde_json::Value::as_str) {
                return Some(s.to_owned());
            }
        }
    }
    if fallback { root_selector } else { None }
}

/// Format a duotone channel float (`0.0..=1.0`) matching PHP's scalar string cast.
fn format_channel(value: f64) -> String {
    if value == 0.0 {
        "0".to_owned()
    } else if value == 1.0 {
        "1".to_owned()
    } else {
        wprs_php::storage::php_float_string(value)
    }
}

/// `WP_Duotone::get_filter_svg( $filter_id, $colors )` (pure, SCRIPT_DEBUG off).
pub fn get_filter_svg(filter_id: &str, colors: &[String]) -> String {
    let mut channels: [Vec<String>; 4] = Default::default();
    for color in colors {
        if let Some(rgba) = colord_parse(color) {
            channels[0].push(format_channel(rgba.r / 255.0));
            channels[1].push(format_channel(rgba.g / 255.0));
            channels[2].push(format_channel(rgba.b / 255.0));
            channels[3].push(format_channel(rgba.a));
        }
    }
    let id = esc_attr_simple(filter_id);
    let t0 = esc_attr_simple(&channels[0].join(" "));
    let t1 = esc_attr_simple(&channels[1].join(" "));
    let t2 = esc_attr_simple(&channels[2].join(" "));
    let t3 = esc_attr_simple(&channels[3].join(" "));
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 0 0\" width=\"0\" height=\"0\" focusable=\"false\" role=\"none\" style=\"visibility: hidden; position: absolute; left: -9999px; overflow: hidden;\" ><defs><filter id=\"{id}\"><feColorMatrix color-interpolation-filters=\"sRGB\" type=\"matrix\" values=\" .299 .587 .114 0 0 .299 .587 .114 0 0 .299 .587 .114 0 0 .299 .587 .114 0 0 \" /><feComponentTransfer color-interpolation-filters=\"sRGB\" ><feFuncR type=\"table\" tableValues=\"{t0}\" /><feFuncG type=\"table\" tableValues=\"{t1}\" /><feFuncB type=\"table\" tableValues=\"{t2}\" /><feFuncA type=\"table\" tableValues=\"{t3}\" /></feComponentTransfer><feComposite in2=\"SourceGraphic\" operator=\"in\" /></filter></defs></svg>"
    )
}

/// Format a scoped duotone block CSS declaration (shared by `enqueue_block_css`).
pub fn scope_block_css_selector(filter_id: &str, duotone_selector: &str) -> String {
    duotone_selector
        .split(',')
        .map(|part| {
            format!(
                ".{filter_id}{}",
                part.trim_matches(|c| " \t\n\r\0\x0b".contains(c))
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// WP_Duotone's static request state.
#[derive(Debug, Default)]
pub struct DuotoneState {
    /// self::$block_css_declarations: (selector, filter value).
    block_css: Vec<(String, Vec<u8>)>,
    /// self::$used_svg_filter_data: filter id => colors, in insertion order.
    /// self::$used_svg_filter_data: the filter id and its colors (None for
    /// a CSS string, which get_filter_svg() cannot iterate).
    svg_filters: Vec<(String, Option<Vec<Vec<u8>>>)>,
    /// self::$used_global_styles_presets: filter id => (slug, colors).
    used_presets: Vec<(String, Preset)>,
    /// self::$global_styles_presets: filter id => preset, once computed.
    presets: Option<std::sync::Arc<Vec<(String, Preset)>>>,
}

/// A settings.color.duotone preset: its slug and colors (a CSS string or
/// a list of colors).
#[derive(Debug, Clone)]
struct Preset {
    slug: String,
    colors: PresetColors,
}

#[derive(Debug, Clone)]
enum PresetColors {
    Css(String),
    List(Vec<Vec<u8>>),
}

/// WP_Duotone::get_all_global_styles_presets: every settings.color.duotone
/// preset by origin, keyed by 'wp-duotone-' . _wp_to_kebab_case( slug ).
fn all_presets<C: ThemeContext>(
    ctx: &mut C,
) -> Result<std::sync::Arc<Vec<(String, Preset)>>, ThemeError> {
    if let Some(presets) = &ctx.theme_state().duotone.presets {
        return Ok(presets.clone());
    }
    let data = crate::global_styles::data(ctx)?;
    let mut presets: Vec<(String, Preset)> = Vec::new();
    if let Some(origins) = data["settings"]["color"]["duotone"].as_object() {
        for list in origins.values() {
            for preset in list.as_array().into_iter().flatten() {
                let Some(slug) = preset["slug"].as_str() else {
                    return unsupported("duotone presets without a string slug");
                };
                let colors = match &preset["colors"] {
                    serde_json::Value::String(css) => PresetColors::Css(css.clone()),
                    serde_json::Value::Array(list) => {
                        let mut colors = Vec::new();
                        for color in list {
                            match color.as_str() {
                                Some(color) => colors.push(color.as_bytes().to_vec()),
                                None => return unsupported("non-string duotone preset colors"),
                            }
                        }
                        PresetColors::List(colors)
                    }
                    _ => return unsupported("duotone presets without colors"),
                };
                let id = format!("wp-duotone-{}", crate::stylesheet::kebab_case(slug)?);
                let preset = Preset {
                    slug: slug.to_owned(),
                    colors,
                };
                match presets.iter_mut().find(|(key, _)| *key == id) {
                    Some(existing) => existing.1 = preset,
                    None => presets.push((id, preset)),
                }
            }
        }
    }
    let presets = std::sync::Arc::new(presets);
    ctx.theme_state().duotone.presets = Some(presets.clone());
    Ok(presets)
}

/// WP_Duotone::get_slug_from_attribute.
fn slug_from_attribute(attr: &[u8]) -> Result<Vec<u8>, ThemeError> {
    let groups = wprs_php::pcre::preg_match(
        br"/(?|var:preset\|duotone\|(\S+)|var\(--wp--preset--duotone--(\S+)\))/",
        attr,
    )
    .map_err(|e| ThemeError::Unsupported(format!("{e:?}")))?;
    Ok(groups
        .and_then(|groups| groups.get(1).copied().flatten())
        .map(|(start, end)| attr[start..end].to_vec())
        .unwrap_or_default())
}

/// WP_Duotone::enqueue_global_styles_preset. A filter id that is not a
/// registered preset is _doing_it_wrong() and enqueues nothing.
fn enqueue_global_styles_preset<C: ThemeContext>(
    ctx: &mut C,
    filter_id: &str,
    duotone_selector: &str,
    filter_value: Vec<u8>,
) -> Result<(), ThemeError> {
    let presets = all_presets(ctx)?;
    let Some((_, preset)) = presets.iter().find(|(id, _)| id == filter_id) else {
        let message =
            format!("The duotone id \"{filter_id}\" is not registered in theme.json settings");
        doing_it_wrong(ctx, message.into_bytes());
        return crate::classic::take_hook_error(ctx);
    };
    // A CSS string preset (`"colors": "unset"`) reaches get_filter_svg()
    // as a string: its foreach warns and yields no colors.
    let colors = match &preset.colors {
        PresetColors::List(colors) => Some(colors.clone()),
        PresetColors::Css(_) => None,
    };
    let state = &mut ctx.theme_state().duotone;
    match state
        .used_presets
        .iter_mut()
        .find(|(id, _)| id == filter_id)
    {
        Some(existing) => existing.1 = preset.clone(),
        None => state
            .used_presets
            .push((filter_id.to_owned(), preset.clone())),
    }
    enqueue_custom_filter(ctx, filter_id, duotone_selector, filter_value, colors);
    Ok(())
}

/// WP_Duotone::enqueue_custom_filter.
fn enqueue_custom_filter<C: ThemeContext>(
    ctx: &mut C,
    filter_id: &str,
    duotone_selector: &str,
    filter_value: Vec<u8>,
    colors: Option<Vec<Vec<u8>>>,
) {
    let state = &mut ctx.theme_state().duotone.svg_filters;
    match state.iter_mut().find(|(id, _)| id == filter_id) {
        Some(existing) => existing.1 = colors,
        None => state.push((filter_id.to_owned(), colors)),
    }
    enqueue_block_css(ctx, filter_id, duotone_selector, filter_value);
}

/// WP_Duotone::enqueue_block_css.
fn enqueue_block_css<C: ThemeContext>(
    ctx: &mut C,
    filter_id: &str,
    duotone_selector: &str,
    filter_value: Vec<u8>,
) {
    let scoped: Vec<String> = duotone_selector
        .split(',')
        .map(|part| {
            format!(
                ".{filter_id}{}",
                part.trim_matches(|c| " \t\n\r\0\x0b".contains(c))
            )
        })
        .collect();
    ctx.theme_state()
        .duotone
        .block_css
        .push((scoped.join(", "), filter_value));
}

/// functions.php::_doing_it_wrong with WP_DEBUG off (the served
/// configuration defines no WP_DEBUG): only the action runs.
fn doing_it_wrong<C: ThemeContext>(ctx: &mut C, message: Vec<u8>) {
    wprs_hooks::do_action(
        ctx,
        "doing_it_wrong_run",
        &[
            Value::String(b"WP_Duotone::enqueue_global_styles_preset".to_vec()),
            Value::String(message),
            Value::String(b"6.3.0".to_vec()),
        ],
    );
}

fn unsupported<T>(part: &str) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

fn get<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for name in path {
        match current {
            Value::Array(array) => {
                current = array.get(&Key::from_bytes(name.as_bytes().to_vec()))?
            }
            _ => return None,
        }
    }
    Some(current)
}

/// WP_Duotone::get_selector: delegates to `get_selector` on block metadata.
fn selector(name: &str) -> Result<Option<String>, ThemeError> {
    let Some(metadata) = wprs_blocks::registry::metadata(name) else {
        return Ok(None);
    };
    Ok(get_selector(metadata))
}

/// PHP round( $value, 2 ) (pre-rounding to 15 significant digits).
fn php_round2(value: f64) -> f64 {
    let scaled = format!("{:.15e}", value * 100.0)
        .parse::<f64>()
        .unwrap_or(value * 100.0);
    scaled.round() / 100.0
}

/// WP_Duotone::get_filter_svg with SCRIPT_DEBUG off.
fn filter_svg<C: ThemeContext>(
    ctx: &mut C,
    filter_id: &str,
    colors: &[Vec<u8>],
) -> Result<Vec<u8>, ThemeError> {
    let mut channels: [Vec<String>; 4] = Default::default();
    for color in colors {
        let color_str = String::from_utf8_lossy(color);
        if let Some(rgba) = colord_parse(&color_str) {
            channels[0].push(format_channel(rgba.r / 255.0));
            channels[1].push(format_channel(rgba.g / 255.0));
            channels[2].push(format_channel(rgba.b / 255.0));
            channels[3].push(format_channel(rgba.a));
        } else {
            let message = format!(
                "\"{color_str}\" in theme.json settings.color.duotone is not a hex or rgb string."
            );
            wprs_hooks::do_action(
                ctx,
                "doing_it_wrong_run",
                &[
                    Value::String(b"WP_Duotone::get_filter_svg".to_vec()),
                    Value::String(message.into_bytes()),
                    Value::String(b"6.3.0".to_vec()),
                ],
            );
            crate::classic::take_hook_error(ctx)?;
        }
    }
    let esc = |ctx: &mut C, value: &str| crate::blocks::escaped(ctx, value.as_bytes());
    let id = esc(ctx, filter_id)?;
    let mut tables = Vec::new();
    for list in &channels {
        tables.push(esc(ctx, &list.join(" "))?);
    }
    Ok([
        b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 0 0\" width=\"0\" height=\"0\" focusable=\"false\" role=\"none\" style=\"visibility: hidden; position: absolute; left: -9999px; overflow: hidden;\" ><defs><filter id=\"".as_slice(),
        &id,
        b"\"><feColorMatrix color-interpolation-filters=\"sRGB\" type=\"matrix\" values=\" .299 .587 .114 0 0 .299 .587 .114 0 0 .299 .587 .114 0 0 .299 .587 .114 0 0 \" /><feComponentTransfer color-interpolation-filters=\"sRGB\" ><feFuncR type=\"table\" tableValues=\"",
        &tables[0],
        b"\" /><feFuncG type=\"table\" tableValues=\"",
        &tables[1],
        b"\" /><feFuncB type=\"table\" tableValues=\"",
        &tables[2],
        b"\" /><feFuncA type=\"table\" tableValues=\"",
        &tables[3],
        b"\" /></feComponentTransfer><feComposite in2=\"SourceGraphic\" operator=\"in\" /></filter></defs></svg>",
    ]
    .concat())
}

/// WP_Duotone::render_duotone_support for a block with a duotone attribute.
/// Returns `Ok(None)` when the block HTML is unchanged (zero-copy no-op).
pub fn render<C: ThemeContext>(
    ctx: &mut C,
    block: &Value,
    content: &[u8],
) -> Result<Option<Vec<u8>>, ThemeError> {
    let Some(Value::String(name)) = get(block, &["blockName"]) else {
        return Ok(None);
    };
    let name = String::from_utf8_lossy(name).into_owned();
    let Some(duotone_selector) = selector(&name)? else {
        return Ok(None);
    };
    let attr = match get(block, &["attrs", "style", "color", "duotone"]) {
        None | Some(Value::Null) => None,
        Some(attr) => Some(attr.clone()),
    };
    // get_all_global_style_block_names() (cached, read only when the block
    // has no duotone attribute, the one case that uses it).
    let global_slug = match attr {
        Some(_) => None,
        None => crate::global_styles::duotone_block_names(ctx)?
            .iter()
            .find(|(block_name, _)| *block_name == name)
            .map(|(_, slug)| slug.clone()),
    };
    let filter_id = match (&attr, global_slug) {
        (None, None) => return Ok(None),
        (Some(Value::String(css)), _) => {
            // is_preset(): the slug's filter id names a registered preset.
            let slug = slug_from_attribute(css)?;
            let preset_id = format!("wp-duotone-{}", String::from_utf8_lossy(&slug));
            let is_preset = all_presets(ctx)?.iter().any(|(id, _)| *id == preset_id);
            if is_preset {
                let value = format!(
                    "var(--wp--preset--duotone--{})",
                    String::from_utf8_lossy(&slug)
                );
                enqueue_global_styles_preset(
                    ctx,
                    &preset_id,
                    &duotone_selector,
                    value.into_bytes(),
                )?;
                preset_id
            } else {
                // $is_css: wp_unique_id( sanitize_key( $duotone_attr . '-' ) ).
                let key = crate::style_engine::sanitize_key(ctx, &[css.as_slice(), b"-"].concat())?;
                ctx.theme_state().unique_id += 1;
                let filter_id = format!(
                    "wp-duotone-{}{}",
                    String::from_utf8_lossy(&key),
                    ctx.theme_state().unique_id
                );
                enqueue_block_css(ctx, &filter_id, &duotone_selector, css.clone());
                filter_id
            }
        }
        (Some(Value::Array(colors)), _) => {
            let mut list = Vec::new();
            for (_, color) in colors.iter() {
                match color {
                    Value::String(s) => list.push(s.clone()),
                    _ => return unsupported("non-string duotone colors"),
                }
            }
            let joined = [list.join(&b'-').as_slice(), b"-"].concat();
            let key = crate::style_engine::sanitize_key(ctx, &joined)?;
            ctx.theme_state().unique_id += 1;
            let filter_id = format!(
                "wp-duotone-{}{}",
                String::from_utf8_lossy(&key),
                ctx.theme_state().unique_id
            );
            let url = format!("url(#{filter_id})").into_bytes();
            enqueue_custom_filter(ctx, &filter_id, &duotone_selector, url, Some(list));
            filter_id
        }
        (Some(_), _) => return unsupported("non-string, non-array duotone attributes"),
        (None, Some(slug)) => {
            let filter_id = format!("wp-duotone-{slug}");
            let value = format!("var(--wp--preset--duotone--{slug})").into_bytes();
            enqueue_global_styles_preset(ctx, &filter_id, &duotone_selector, value)?;
            filter_id
        }
    };
    let mut tags = TagProcessor::new(content);
    if tags.next_tag(None) {
        tags.add_class(filter_id.as_bytes());
    }
    Ok(Some(tags.get_updated_html()))
}

/// WP_Duotone::output_block_styles (wp_enqueue_scripts, priority 9): the
/// block CSS joins the block-supports store.
pub fn output_block_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let rules = std::mem::take(&mut ctx.theme_state().duotone.block_css);
    for (selector, value) in rules {
        crate::style_engine::store_rule(ctx, &selector, &[(b"filter".to_vec(), value)])?;
    }
    Ok(())
}

/// WP_Duotone::output_footer_assets (wp_footer, priority 10) for a block
/// theme: the SVG filter definitions.
pub fn output_footer_assets<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let filters = std::mem::take(&mut ctx.theme_state().duotone.svg_filters);
    // get_svg_definitions() builds every SVG before the echo, so the
    // warnings print first.
    let mut out = Vec::new();
    let mut svgs = Vec::new();
    for (id, colors) in &filters {
        let colors = match colors {
            Some(colors) => colors.as_slice(),
            None => {
                // class-wp-duotone.php line 676, display_errors on.
                let Some(root) = ctx.install_root() else {
                    return unsupported("the duotone foreach warning without ABSPATH");
                };
                out.extend_from_slice(b"<br />\n<b>Warning</b>:  foreach() argument must be of type array|object, string given in <b>");
                out.extend_from_slice(&root);
                out.extend_from_slice(
                    b"wp-includes/class-wp-duotone.php</b> on line <b>676</b><br />\n",
                );
                &[]
            }
        };
        svgs.extend(filter_svg(ctx, id, colors)?);
    }
    out.extend(svgs);
    Ok(out)
}

/// WP_Duotone::get_global_styles_presets( self::$used_global_styles_presets ):
/// the used presets' custom properties, or None when no preset was used
/// (output_global_styles adds it to `global-styles` at wp_enqueue_scripts
/// priority 11; a classic theme's output_footer_assets to its own style).
pub fn used_presets_css<C: ThemeContext>(ctx: &mut C) -> Option<String> {
    let used = &ctx.theme_state().duotone.used_presets;
    if used.is_empty() {
        return None;
    }
    let mut css = String::from(":root{");
    for (filter_id, preset) in used {
        let value = match &preset.colors {
            PresetColors::Css(css) => css.clone(),
            PresetColors::List(_) => format!("url(#{filter_id})"),
        };
        css.push_str(&format!("--wp--preset--duotone--{}:{value};", preset.slug));
    }
    css.push('}');
    Some(css)
}

/// The classic-theme stylesheet WP_Duotone::output_footer_assets builds with
/// wp_style_engine_get_stylesheet_from_css_rules( $block_css_declarations ).
pub fn block_stylesheet<C: ThemeContext>(ctx: &mut C) -> String {
    ctx.theme_state()
        .duotone
        .block_css
        .iter()
        .map(|(selector, value)| {
            format!("{selector}{{filter:{};}}", String::from_utf8_lossy(value))
        })
        .collect()
}

/// `WP_Duotone::get_filter_id_from_preset( $preset )`.
pub fn get_filter_id_from_preset(preset: &serde_json::Value) -> String {
    match preset.get("slug").and_then(serde_json::Value::as_str) {
        Some(slug) => format!("wp-duotone-{slug}"),
        None => String::new(),
    }
}

fn esc_attr_simple(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

/// `WP_Duotone::get_filter_svg_from_preset( $preset )` (pure, with SCRIPT_DEBUG off).
pub fn get_filter_svg_from_preset(preset: &serde_json::Value) -> Result<String, ThemeError> {
    let filter_id = get_filter_id_from_preset(preset);
    let colors: Vec<String> = preset
        .get("colors")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(get_filter_svg(&filter_id, &colors))
}
