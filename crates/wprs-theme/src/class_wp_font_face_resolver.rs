//! Server-side entry points for `WP_Font_Face_Resolver`
//! (`wp-includes/fonts/class-wp-font-face-resolver.php`).
//!
//! `parse_settings`, `maybe_parse_name_from_comma_separated_list`,
//! `convert_font_face_properties`, `to_theme_file_uri`, and `to_kebab_case`
//! also exist in `server/fonts.rs` for golden vector replay; this module
//! provides the live `ThemeContext` methods `get_fonts_from_theme_json` and
//! `get_fonts_from_style_variations`.

use serde_json::Value as Json;
use wprs_php::{Key, PhpArray, Value};

use crate::{ThemeContext, ThemeError};

fn json_to_php(v: &Json) -> Value {
    match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(f) = n.as_f64() {
                Value::Float(f)
            } else {
                Value::Null
            }
        }
        Json::String(s) => Value::String(s.as_bytes().to_vec()),
        Json::Array(items) => {
            let mut arr = PhpArray::new();
            for (idx, item) in items.iter().enumerate() {
                arr.insert(Key::Int(idx as i64), json_to_php(item));
            }
            Value::Array(arr)
        }
        Json::Object(map) => {
            let mut arr = PhpArray::new();
            for (k, val) in map {
                arr.insert(Key::from_bytes(k.as_bytes().to_vec()), json_to_php(val));
            }
            Value::Array(arr)
        }
    }
}

fn to_kebab_case(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 4);
    let mut prev_lower_or_digit = false;
    for ch in input.chars() {
        if ch.is_ascii_uppercase() {
            if prev_lower_or_digit {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower_or_digit = false;
        } else {
            prev_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
            out.push(ch);
        }
    }
    out
}

fn parse_family_name(font_family: &str) -> String {
    let first = font_family.split(',').next().unwrap_or("");
    first
        .trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '"' | '\''))
        .to_string()
}

fn parse_settings_from_families(families_by_origin: &PhpArray, theme_base_uri: &str) -> PhpArray {
    let mut fonts = PhpArray::new();
    let mut index = 0i64;
    for (_, origin_list) in families_by_origin.iter() {
        let Value::Array(origin_list) = origin_list else {
            continue;
        };
        for (_, def) in origin_list.iter() {
            let Value::Array(def) = def else {
                continue;
            };
            let Some(Value::Array(font_face)) = def.get(&Key::from_bytes(b"fontFace".to_vec()))
            else {
                continue;
            };
            if font_face.is_empty() {
                continue;
            }
            let Some(family_val) = def.get(&Key::from_bytes(b"fontFamily".to_vec())) else {
                continue;
            };
            let family_raw = String::from_utf8_lossy(&family_val.to_string_bytes()).into_owned();
            let family_name = parse_family_name(&family_raw);
            if family_name.is_empty() {
                continue;
            }
            let mut converted = PhpArray::new();
            let mut fidx = 0i64;
            for (_, face_val) in font_face.iter() {
                let Value::Array(face) = face_val else {
                    continue;
                };
                let mut out_face = PhpArray::new();
                out_face.insert(
                    Key::from_bytes(b"font-family".to_vec()),
                    Value::String(family_name.as_bytes().to_vec()),
                );
                for (k, v) in face.iter() {
                    let k_str = match k {
                        Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                        Key::Int(n) => n.to_string(),
                    };
                    let kebab = to_kebab_case(&k_str);
                    if kebab == "src" {
                        let mut src_arr = PhpArray::new();
                        let items: Vec<Value> = match v {
                            Value::Array(a) => a.iter().map(|(_, x)| x.clone()).collect(),
                            other => vec![other.clone()],
                        };
                        for (si, item) in items.into_iter().enumerate() {
                            let s = String::from_utf8_lossy(&item.to_string_bytes()).into_owned();
                            let resolved = if let Some(rest) = s.strip_prefix("file:./") {
                                format!("{theme_base_uri}/{}", rest.trim_start_matches('/'))
                            } else {
                                s
                            };
                            src_arr
                                .insert(Key::Int(si as i64), Value::String(resolved.into_bytes()));
                        }
                        out_face.insert(Key::from_bytes(b"src".to_vec()), Value::Array(src_arr));
                    } else if kebab != "font-family" {
                        out_face.insert(Key::from_bytes(kebab.into_bytes()), v.clone());
                    }
                }
                converted.insert(Key::Int(fidx), Value::Array(out_face));
                fidx += 1;
            }
            fonts.insert(Key::Int(index), Value::Array(converted));
            index += 1;
        }
    }
    fonts
}

/// `WP_Font_Face_Resolver::get_fonts_from_theme_json()`
pub fn get_fonts_from_theme_json<C: ThemeContext>(ctx: &mut C) -> Result<PhpArray, ThemeError> {
    let resolved = crate::global_styles::merged_resolved(ctx)?;
    let merged = resolved.data();
    let families_json = &merged["settings"]["typography"]["fontFamilies"];
    if families_json.is_null()
        || families_json.as_object().is_some_and(|o| o.is_empty())
        || families_json.as_array().is_some_and(|a| a.is_empty())
    {
        return Ok(PhpArray::new());
    }
    let Value::Array(families_php) = json_to_php(families_json) else {
        return Ok(PhpArray::new());
    };
    let theme_uri = crate::patterns::template_directory_uri(ctx)?;
    let base = theme_uri.trim_end_matches('/');
    Ok(parse_settings_from_families(&families_php, base))
}

/// `WP_Font_Face_Resolver::get_fonts_from_style_variations()`
pub fn get_fonts_from_style_variations<C: ThemeContext>(
    ctx: &mut C,
) -> Result<PhpArray, ThemeError> {
    use std::collections::HashMap;
    use std::sync::{Arc, OnceLock, RwLock};
    type VariationFontCache = RwLock<HashMap<&'static str, Arc<Vec<Json>>>>;
    static VARIATION_FONTS: OnceLock<VariationFontCache> = OnceLock::new();

    if crate::classic::loaded(ctx).is_some() || ctx.theme_state().dropin_stylesheet.is_some() {
        return Ok(PhpArray::new());
    }
    let active = crate::bundled::active(ctx)?;
    if active.style_variations.is_empty() {
        return Ok(PhpArray::new());
    }
    let cache = VARIATION_FONTS.get_or_init(Default::default);
    let families = if let Some(hit) = cache
        .read()
        .expect("variation font resolver cache")
        .get(active.stylesheet)
    {
        Arc::clone(hit)
    } else {
        let mut parsed = Vec::new();
        for (_, source) in active.style_variations.iter().copied() {
            let variation: Json = match serde_json::from_str(source) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if variation.get("blockTypes").is_some() {
                continue;
            }
            let list = &variation["settings"]["typography"]["fontFamilies"];
            if let Some(arr) = list.as_array() {
                parsed.extend(arr.iter().cloned());
            } else if let Some(arr) = list.get("theme").and_then(Json::as_array) {
                parsed.extend(arr.iter().cloned());
            }
        }
        let arc = Arc::new(parsed);
        let mut guard = cache.write().expect("variation font resolver cache");
        Arc::clone(guard.entry(active.stylesheet).or_insert_with(|| arc))
    };
    let mut fonts_list = PhpArray::new();
    for (idx, item) in families.iter().enumerate() {
        fonts_list.insert(Key::Int(idx as i64), json_to_php(item));
    }
    let mut ff_by_origin = PhpArray::new();
    ff_by_origin.insert(Key::from_bytes(b"theme".to_vec()), Value::Array(fonts_list));
    let theme_uri = crate::patterns::template_directory_uri(ctx)?;
    let base = theme_uri.trim_end_matches('/');
    Ok(parse_settings_from_families(&ff_by_origin, base))
}
