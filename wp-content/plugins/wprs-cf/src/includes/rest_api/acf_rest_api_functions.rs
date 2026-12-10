//! includes/rest-api/acf-rest-api-functions.php.

use crate::includes::acf_hook_functions::acf_add_filter_variations;
use crate::includes::acf_value_functions::acf_format_value;
use crate::wp::ScfContext;
use crate::wp::php::{self, PhpArray, Value, s};

/// Register REST filter variations.
pub fn register<C: ScfContext>(cx: &mut C) {
    acf_add_filter_variations(cx, "acf/rest/get_field_schema", &["type", "name", "key"], 1);
    acf_add_filter_variations(cx, "acf/rest/get_field_links", &["type", "name", "key"], 2);
    acf_add_filter_variations(
        cx,
        "acf/rest/format_value_for_rest",
        &["type", "name", "key"],
        2,
    );
}

/// `acf_format_value_for_rest( $value, $post_id, $field, $format = 'light' )`.
pub fn acf_format_value_for_rest<C: ScfContext>(
    cx: &mut C,
    value: Value,
    post_id: &Value,
    field: &Value,
    format: &str,
) -> Value {
    let formatted = if format == "standard" {
        acf_format_value(cx, value, post_id, field, false)
    } else {
        value
    };
    wprs_hooks::apply_filters(
        cx,
        "acf/rest/format_value_for_rest",
        formatted,
        &[post_id.clone(), field.clone(), s(format)],
    )
}

/// `scf_rest_format_standard_value( $value, $post_id, $field )`.
pub fn scf_rest_format_standard_value<C: ScfContext>(
    cx: &mut C,
    value: Value,
    post_id: &Value,
    field: &Value,
) -> Value {
    let formatted = acf_format_value(cx, value, post_id, field, false);
    if php::at_str(field, "type") == "user" {
        return scf_rest_sanitize_user_data(formatted, field);
    }
    formatted
}

/// `scf_rest_sanitize_user_data( $formatted_value, $raw_value, $field )`.
pub fn scf_rest_sanitize_user_data(formatted_value: Value, field: &Value) -> Value {
    if !php::is_array(field) || php::at_str(field, "type") != "user" {
        return formatted_value;
    }
    if !formatted_value.to_bool() {
        return formatted_value;
    }
    let to_id = |u: &Value| -> i64 {
        match u {
            Value::Array(_) => php::get(u, "ID")
                .or_else(|| php::get(u, "id"))
                .map(Value::to_int)
                .unwrap_or(0),
            Value::Object { properties, .. } => properties
                .get_bytes(b"ID")
                .or_else(|| properties.get_bytes(b"id"))
                .map(Value::to_int)
                .unwrap_or(0),
            other => other.to_int(),
        }
    };
    if !php::empty_at(field, "multiple")
        && let Value::Array(arr) = &formatted_value
    {
        let mut out = PhpArray::new();
        for (i, (_, u)) in arr.iter().enumerate() {
            out.insert(php::Key::Int(i as i64), Value::Int(to_id(u)));
        }
        return Value::Array(out);
    }
    Value::Int(to_id(&formatted_value))
}

/// `acf_get_field_rest_schema( $field )`.
pub fn acf_get_field_rest_schema<C: ScfContext>(cx: &mut C, field: &Value) -> Value {
    let schema = php::assoc([("type", php::list([s("string"), s("null")]))]);
    wprs_hooks::apply_filters(
        cx,
        "acf/rest/get_field_schema",
        schema,
        std::slice::from_ref(field),
    )
}
