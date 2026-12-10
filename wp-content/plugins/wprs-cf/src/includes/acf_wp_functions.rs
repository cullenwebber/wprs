//! includes/acf-wp-functions.php (core paths).

use std::sync::Arc;

use super::api::api_helpers::{acf_get_data, acf_set_data, scf_numeric_to_int};
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, post, taxonomy};

/// `acf_decode_post_id( $post_id )`: `(type, id)` where id is an int or the
/// original string for options.
pub fn acf_decode_post_id<C: ScfContext>(cx: &mut C, post_id: &Value) -> Value {
    let compact = |t: &str, id: Value| php::assoc([("type", s(t)), ("id", id)]);
    let (mut ty, id): (String, Value);
    if php::is_numeric(post_id) {
        ty = "post".into();
        id = Value::Int(scf_numeric_to_int(post_id));
    } else if let Value::String(b) = post_id {
        let text = String::from_utf8_lossy(b).into_owned();
        match text.rfind('_') {
            Some(i) if i > 0 => {
                ty = text[..i].to_string();
                id = s(&text[i + 1..]);
            }
            _ => {
                ty = text.clone();
                id = s("");
            }
        }
    } else {
        return compact("", Value::Int(0));
    }
    let numeric = php::is_numeric(&id);
    let absint = |v: &Value| Value::Int(v.to_int().abs());
    let format = format!("{ty}_{}", if numeric { "%d" } else { "%s" });
    let (t, out_id) = match format.as_str() {
        "post_%d" | "attachment_%d" | "menu_item_%d" => ("post".to_string(), absint(&id)),
        "term_%d" | "menu_%d" => ("term".to_string(), absint(&id)),
        "comment_%d" => ("comment".to_string(), absint(&id)),
        "user_%d" => ("user".to_string(), absint(&id)),
        "widget_%s" | "widget_%d" | "option_%s" => ("option".to_string(), post_id.clone()),
        "block_%s" | "block_%d" => ("block".to_string(), post_id.clone()),
        "blog_%d" | "site_%d" => {
            let t = if taxonomy::taxonomy_exists(cx, &ty) {
                "term"
            } else {
                "blog"
            };
            (t.to_string(), absint(&id))
        }
        "woo_order_%d" => ("woo_order".to_string(), absint(&id)),
        _ => {
            if taxonomy::taxonomy_exists(cx, &ty) && numeric {
                ("term".to_string(), absint(&id))
            } else {
                ("option".to_string(), post_id.clone())
            }
        }
    };
    ty = t;
    let decoded = compact(&ty, out_id);
    wprs_hooks::apply_filters(
        cx,
        "acf/decode_post_id",
        decoded,
        std::slice::from_ref(post_id),
    )
}

/// `acf_insert_or_update_internal_post( $postarr )`.
pub fn acf_insert_or_update_internal_post<C: ScfContext>(cx: &mut C, postarr: &Value) -> i64 {
    let saving = acf_get_data(cx, "saving_internal_post_content");
    acf_set_data(
        cx,
        "saving_internal_post_content",
        php::get(postarr, "post_content")
            .cloned()
            .unwrap_or(Value::Null),
    );
    let id = if !php::empty_at(postarr, "ID") {
        post::wp_update_post(cx, postarr)
    } else {
        post::wp_insert_post(cx, postarr)
    };
    acf_set_data(cx, "saving_internal_post_content", saving);
    id
}

/// `acf_get_internal_post_types()`.
pub fn acf_get_internal_post_types<C: ScfContext>(cx: &mut C) -> Vec<String> {
    let all = super::acf_utility_functions::store(cx, "internal-post-types").all();
    php::as_array(&all)
        .iter()
        .map(|(k, _)| match k {
            php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            php::Key::Int(n) => n.to_string(),
        })
        .collect()
}

/// `_acf_preserve_internal_post_content()`, hooked on `wp_insert_post_data`.
fn preserve_internal_post_content<C: ScfContext>(cx: &mut C, args: &[Value]) -> Value {
    let mut data = args.first().cloned().unwrap_or(Value::Null);
    let postarr = args.get(1).cloned().unwrap_or(Value::Null);
    let unsanitized = match args.get(2).cloned().unwrap_or(Value::Null) {
        Value::Object { properties, .. } => Value::Array(properties),
        other => other,
    };
    let update = args.get(3).is_some_and(Value::to_bool);
    let mut types = vec!["acf-field".to_string()];
    types.extend(acf_get_internal_post_types(cx));
    if !php::isset(&data, "post_type") || !types.contains(&php::at_str(&data, "post_type")) {
        return data;
    }
    if !php::is_array(&unsanitized) || !php::isset(&unsanitized, "post_content") {
        return data;
    }
    let expected = acf_get_data(cx, "saving_internal_post_content");
    let given = php::at(&unsanitized, "post_content");
    let mut preserve = !matches!(expected, Value::Null) && php::identical(&expected, &given);
    if !preserve && update && !php::empty_at(&postarr, "ID") {
        let id = php::intval(&php::at(&postarr, "ID"));
        let stored = php::wp_slash(s(&post::get_post_field(cx, "post_content", id)));
        preserve = php::identical(&stored, &given);
    }
    if preserve {
        php::set(&mut data, "post_content", given);
    }
    data
}

/// `acf_skip_internal_post_sanitization( $callback )`.
pub fn acf_skip_internal_post_sanitization<C: ScfContext, T>(
    cx: &mut C,
    callback: impl FnOnce(&mut C) -> T,
) -> T {
    let skipping = acf_get_data(cx, "skip_internal_post_sanitization");
    acf_set_data(cx, "skip_internal_post_sanitization", Value::Bool(true));
    let out = callback(cx);
    acf_set_data(cx, "skip_internal_post_sanitization", skipping);
    out
}

/// `_acf_should_sanitize_internal_post_settings()`.
pub fn acf_should_sanitize_internal_post_settings<C: ScfContext>(cx: &mut C) -> bool {
    !acf_get_data(cx, "skip_internal_post_sanitization").to_bool()
        && !cx.host_current_user_can("unfiltered_html")
}

/// `_acf_maybe_kses_internal_post_settings( $settings )`.
pub fn acf_maybe_kses_internal_post_settings<C: ScfContext>(cx: &mut C, settings: Value) -> Value {
    if !acf_should_sanitize_internal_post_settings(cx) {
        return settings;
    }
    kses_post_deep_with_keys(cx, settings)
}

/// `_acf_kses_post_deep_with_keys( $data )`.
fn kses_post_deep_with_keys<C: ScfContext>(cx: &mut C, data: Value) -> Value {
    let kses = |cx: &mut C, b: &[u8]| -> Vec<u8> {
        let has_tag = b.windows(2).any(|w| {
            w[0] == b'<' && (w[1].is_ascii_alphabetic() || matches!(w[1], b'/' | b'!' | b'?'))
        });
        if has_tag {
            wprs_formatting::kses::kses_post(cx, b).unwrap_or_default()
        } else {
            b.to_vec()
        }
    };
    match data {
        Value::String(b) => Value::String(kses(cx, &b)),
        Value::Array(a) => {
            let mut out = PhpArray::new();
            for (k, v) in a.iter() {
                let key = match k {
                    php::Key::String(b) => php::Key::from_bytes(kses(cx, b)),
                    other => other.clone(),
                };
                out.insert(key, kses_post_deep_with_keys(cx, v.clone()));
            }
            Value::Array(out)
        }
        other => other,
    }
}

/// The hooks acf-wp-functions.php adds at load.
pub fn register<C: ScfContext>(cx: &mut C) {
    let cb = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, args: &[Value]| preserve_internal_post_content(cx, args)),
        accepted_args: 4,
    };
    cx.hooks().add(
        "wp_insert_post_data",
        "_acf_preserve_internal_post_content",
        i64::MAX,
        cb,
    );
}
