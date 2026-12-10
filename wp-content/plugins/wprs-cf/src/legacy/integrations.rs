//! Block Bindings (`wprs-cf/field`, `acf/field`), Shortcodes (`[wprs_cf]`, `[acf]`),
//! and REST API (`wprs_cf`, `acf`) integrations for `WprsCfPlugin`.

use crate::legacy::model::{FieldDef, FieldType};
use crate::legacy::storage::{
    WprsCfContext, find_field_def, format_field_for_display, get_field,
    get_rest_fields_for_post_type, json_to_scalar_string, matching_field_groups_for_post,
    resolve_field_def_by_path, safe_esc_html, safe_esc_url, safe_kses_post, write_typed_field,
};
use serde_json::{Map, Value as JsonValue};
use std::sync::Arc;
use wprs_php::{Key, PhpArray, Value as PhpValue};
use wprs_sdk::{
    BlockBindingSource, RestPostFieldRegistration, SharedShortcodeGroup, ShortcodeCallback,
    ShortcodeRegistration, register_block_bindings_source, register_rest_post_field,
    register_shared_shortcodes,
};

/// Register `wprs-cf/field` and `acf/field` Block Bindings sources.
pub fn register_block_bindings<C: WprsCfContext + 'static>(cx: &mut C) {
    for (name, label) in [
        ("wprs-cf/field", "WPRS Custom Fields"),
        ("acf/field", "Custom Fields (ACF)"),
    ] {
        register_block_bindings_source(
            cx,
            BlockBindingSource {
                name: name.into(),
                label: label.into(),
                get_value: Arc::new(|cx: &mut C, args, block_context, attribute| {
                    resolve_block_binding(cx, args, block_context, attribute)
                }),
            },
        );
    }
}

/// Resolve a Block Binding value for `wprs-cf/field` / `acf/field`.
///
/// Supports `args.key` (including dot-paths such as `hero.title` or `hero.image`)
/// and adapts `Image` & `Link` values to `url`, `alt`, `title`, `id`, `text`,
/// `linkTarget`, and `content` attributes.
pub fn resolve_block_binding<C: WprsCfContext>(
    cx: &mut C,
    args: &PhpArray,
    block_context: &PhpArray,
    attribute: &str,
) -> Option<PhpValue> {
    let field_path = php_str(args, "key")
        .or_else(|| php_str(args, "field"))
        .or_else(|| php_str(args, "name"))?;
    let trimmed = field_path.trim();
    if trimmed.is_empty() || trimmed.starts_with('_') {
        return None;
    }

    let post_id = php_int(args, "post_id")
        .or_else(|| php_int(block_context, "postId"))
        .or_else(|| cx.cf_current_post_id())?;
    if !cx.cf_can_read_post(post_id) {
        return None;
    }

    let parts: Vec<&str> = trimmed.split('.').collect();
    let root_def = find_field_def(cx, parts[0], post_id)?;
    let leaf_def = if parts.len() == 1 {
        root_def.clone()
    } else {
        resolve_field_def_by_path(&root_def, &parts[1..])?
    };
    if !root_def.allow_in_bindings || !leaf_def.allow_in_bindings {
        return None;
    }

    let value = get_field(cx, trimmed, post_id)?;
    if value.is_null() {
        return None;
    }

    // Adapt structured Image & Link objects to the requested block attribute.
    if let JsonValue::Object(ref obj) = value {
        let is_image = leaf_def.field_type == FieldType::Image
            || (obj.contains_key("url") && obj.contains_key("alt"));
        if is_image {
            return match attribute {
                "id" => obj.get("id").and_then(JsonValue::as_i64).map(PhpValue::Int),
                "url" | "content" => obj
                    .get("url")
                    .and_then(JsonValue::as_str)
                    .filter(|u| !u.is_empty())
                    .map(|u| PhpValue::String(safe_esc_url(cx, u).into_bytes())),
                "alt" => obj
                    .get("alt")
                    .and_then(JsonValue::as_str)
                    .map(|a| PhpValue::String(a.as_bytes().to_vec())),
                "title" | "caption" => obj
                    .get("title")
                    .and_then(JsonValue::as_str)
                    .map(|t| PhpValue::String(safe_esc_html(cx, t).into_bytes())),
                _ => None,
            };
        }

        let is_link = leaf_def.field_type == FieldType::Link
            || (obj.contains_key("url") && obj.contains_key("target"));
        if is_link {
            return match attribute {
                "url" => obj
                    .get("url")
                    .and_then(JsonValue::as_str)
                    .filter(|u| !u.is_empty())
                    .map(|u| PhpValue::String(safe_esc_url(cx, u).into_bytes())),
                "text" | "content" => {
                    let text = obj
                        .get("title")
                        .and_then(JsonValue::as_str)
                        .filter(|s| !s.is_empty())
                        .or_else(|| obj.get("url").and_then(JsonValue::as_str))?;
                    Some(PhpValue::String(safe_esc_html(cx, text).into_bytes()))
                }
                "linkTarget" => obj
                    .get("target")
                    .and_then(JsonValue::as_str)
                    .filter(|t| !t.is_empty())
                    .map(|t| PhpValue::String(t.as_bytes().to_vec())),
                _ => None,
            };
        }
    }

    // URL attributes expect a safe URL string.
    if attribute == "url" {
        let s = json_to_scalar_string(&value);
        if s.trim().is_empty() {
            return None;
        }
        return Some(PhpValue::String(safe_esc_url(cx, s.trim()).into_bytes()));
    }

    // Image `id` attribute expects an integer.
    if attribute == "id" {
        let id = match &value {
            JsonValue::Number(n) => n.as_i64(),
            JsonValue::String(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        };
        return id.map(PhpValue::Int);
    }

    // Plain HTML attributes (`alt`, `title`, `linkTarget`, `rel`) should not be double-encoded.
    if matches!(attribute, "alt" | "linkTarget" | "rel" | "datetime") {
        let s = json_to_scalar_string(&value);
        return Some(PhpValue::String(s.into_bytes()));
    }

    // Rich text attributes (`content`, `text`, `caption`): sanitize WYSIWYG via KSES,
    // escape all other field types with `esc_html` so untrusted text cannot inject HTML.
    let rendered = match leaf_def.field_type {
        FieldType::Wysiwyg => safe_kses_post(cx, &json_to_scalar_string(&value)),
        _ => format_field_for_display(cx, Some(&leaf_def), &value),
    };
    Some(PhpValue::String(rendered.into_bytes()))
}

struct CachedLegacyShortcodes<C>(Arc<SharedShortcodeGroup<C>>);

/// Register `[wprs_cf]` and `[acf]` shortcodes.
pub fn register_shortcodes<C: WprsCfContext + 'static>(cx: &mut C) {
    let cached = cx.host_shared_state().get_or_init(|| {
        let cb: ShortcodeCallback<C> =
            Arc::new(|cx: &mut C, atts, _content, _tag| render_shortcode(cx, atts));
        CachedLegacyShortcodes(Arc::new(SharedShortcodeGroup {
            tags: &["wprs_cf", "acf"],
            shortcodes: vec![
                ShortcodeRegistration {
                    tag: "wprs_cf".into(),
                    callback: Arc::clone(&cb),
                },
                ShortcodeRegistration {
                    tag: "acf".into(),
                    callback: cb,
                },
            ],
        }))
    });
    register_shared_shortcodes(cx, Arc::clone(&cached.0));
}

/// Render `[wprs_cf field="..." post_id="..."]` / `[acf field="..." post_id="..."]`.
pub fn render_shortcode<C: WprsCfContext>(cx: &mut C, atts: &PhpArray) -> String {
    let Some(field_path) = php_str(atts, "field")
        .or_else(|| php_str(atts, "name"))
        .or_else(|| php_str(atts, "key"))
    else {
        return String::new();
    };
    let trimmed = field_path.trim();
    if trimmed.is_empty() || trimmed.starts_with('_') {
        return String::new();
    }
    let Some(post_id) = php_int(atts, "post_id").or_else(|| cx.cf_current_post_id()) else {
        return String::new();
    };
    if !cx.cf_can_read_post(post_id) {
        return String::new();
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    let Some(root_def) = find_field_def(cx, parts[0], post_id) else {
        return String::new();
    };
    let Some(leaf_def): Option<FieldDef> = (if parts.len() == 1 {
        Some(root_def.clone())
    } else {
        resolve_field_def_by_path(&root_def, &parts[1..])
    }) else {
        return String::new();
    };
    if !root_def.allow_in_bindings || !leaf_def.allow_in_bindings {
        return String::new();
    }
    let Some(value) = get_field(cx, trimmed, post_id) else {
        return String::new();
    };
    format_field_for_display(cx, Some(&leaf_def), &value)
}

/// Register `"wprs_cf"` and `"acf"` top-level fields on `/wp/v2/posts` and `/wp/v2/pages`.
pub fn register_rest_fields<C: WprsCfContext + 'static>(cx: &mut C) {
    for field_name in ["wprs_cf", "acf"] {
        register_rest_post_field(
            cx,
            RestPostFieldRegistration {
                field_name: field_name.into(),
                post_types: vec!["post".into(), "page".into()],
                get_callback: Arc::new(|cx: &mut C, post_id, post_type| {
                    let map = get_rest_fields_for_post_type(cx, post_id, post_type)?;
                    Some(json_to_php(&JsonValue::Object(map)))
                }),
                update_callback: Some(Arc::new(|cx: &mut C, post_id, post_type, incoming| {
                    update_rest_fields(cx, post_id, post_type, incoming)
                })),
            },
        );
    }
}

/// Persist incoming `"wprs_cf"` / `"acf"` REST payload on `POST`/`PUT`/`PATCH`.
pub fn update_rest_fields<C: WprsCfContext>(
    cx: &mut C,
    post_id: i64,
    post_type: &str,
    incoming: &PhpValue,
) -> Result<(), String> {
    if post_id <= 0 {
        return Err("Invalid post ID.".into());
    }
    let cap = if post_type == "page" {
        "edit_pages"
    } else {
        "edit_posts"
    };
    if !cx.cf_current_user_can(cap) {
        return Err("Sorry, you are not allowed to edit custom fields for this post.".into());
    }
    let json_val = php_to_json(incoming);
    let JsonValue::Object(obj) = json_val else {
        return Err("Custom fields payload must be a JSON object.".into());
    };
    let rest_groups: Vec<crate::legacy::model::FieldGroup> =
        matching_field_groups_for_post(cx, post_id)
            .into_iter()
            .filter(|g| g.show_in_rest)
            .collect();
    for (field_name, value) in &obj {
        let trimmed = field_name.trim();
        if trimmed.is_empty() || trimmed.starts_with('_') {
            return Err(format!(
                "Field '{field_name}' cannot be updated via the REST API."
            ));
        }
        let Some(def) = rest_groups
            .iter()
            .flat_map(|g| g.fields.iter())
            .find(|f| f.name == trimmed || f.key == trimmed)
        else {
            return Err(format!(
                "Field '{trimmed}' is not registered for REST updates on this post."
            ));
        };
        write_typed_field(cx, def, &def.name, value, post_id)?;
    }
    Ok(())
}

/// Convert a `serde_json::Value` into a `wprs_php::Value` for REST JSON serialization.
pub fn json_to_php(val: &JsonValue) -> PhpValue {
    match val {
        JsonValue::Null => PhpValue::Null,
        JsonValue::Bool(b) => PhpValue::Bool(*b),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                PhpValue::Int(i)
            } else if let Some(f) = n.as_f64() {
                PhpValue::Float(f)
            } else {
                PhpValue::String(n.to_string().into_bytes())
            }
        }
        JsonValue::String(s) => PhpValue::String(s.as_bytes().to_vec()),
        JsonValue::Array(items) => {
            let mut arr = PhpArray::new();
            for (i, item) in items.iter().enumerate() {
                arr.insert(Key::Int(i as i64), json_to_php(item));
            }
            PhpValue::Array(arr)
        }
        JsonValue::Object(map) => {
            let mut arr = PhpArray::new();
            for (k, v) in map {
                arr.insert(Key::from_bytes(k.as_bytes().to_vec()), json_to_php(v));
            }
            PhpValue::Array(arr)
        }
    }
}

/// Convert a `wprs_php::Value` (from REST JSON body or parsed form arrays) into a `serde_json::Value`.
pub fn php_to_json(val: &PhpValue) -> JsonValue {
    match val {
        PhpValue::Null => JsonValue::Null,
        PhpValue::Bool(b) => JsonValue::Bool(*b),
        PhpValue::Int(i) => JsonValue::from(*i),
        PhpValue::Float(f) => serde_json::Number::from_f64(*f)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        PhpValue::String(bytes) => JsonValue::String(String::from_utf8_lossy(bytes).into_owned()),
        PhpValue::Array(arr) => {
            if arr.is_empty() {
                return JsonValue::Object(Map::new());
            }
            let is_seq = arr
                .iter()
                .enumerate()
                .all(|(idx, (k, _))| *k == Key::Int(idx as i64));
            if is_seq {
                JsonValue::Array(arr.iter().map(|(_, v)| php_to_json(v)).collect())
            } else {
                let mut map = Map::new();
                for (k, v) in arr.iter() {
                    let ks = match k {
                        Key::Int(i) => i.to_string(),
                        Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    };
                    map.insert(ks, php_to_json(v));
                }
                JsonValue::Object(map)
            }
        }
        PhpValue::Object { properties, .. } => {
            let mut map = Map::new();
            for (k, v) in properties.iter() {
                let ks = match k {
                    Key::Int(i) => i.to_string(),
                    Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                };
                map.insert(ks, php_to_json(v));
            }
            JsonValue::Object(map)
        }
    }
}

fn php_str(arr: &PhpArray, name: &str) -> Option<String> {
    match arr.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(PhpValue::String(bytes)) => Some(String::from_utf8_lossy(bytes).into_owned()),
        Some(PhpValue::Int(i)) => Some(i.to_string()),
        _ => None,
    }
}

fn php_int(arr: &PhpArray, name: &str) -> Option<i64> {
    match arr.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(PhpValue::Int(i)) => Some(*i),
        Some(PhpValue::String(bytes)) => String::from_utf8_lossy(bytes).trim().parse::<i64>().ok(),
        _ => None,
    }
}
