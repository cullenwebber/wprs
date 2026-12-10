//! includes/fields/class-acf-field-select.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::acf_field_functions::{acf_get_field, acf_update_field};
use crate::includes::acf_wp_functions::acf_skip_internal_post_sanitization;
use crate::includes::api::api_helpers::{acf_is_empty, acf_maybe_get, acf_translate};
use crate::includes::class_acf_data::key_of;
use crate::wp::ScfContext;
use crate::wp::php::{self, PhpArray, Value, s};

pub struct Select;

/// `acf_array( $val )`.
pub fn acf_array(v: Value) -> Value {
    Value::Array(php::to_array(v))
}

/// `acf_unarray( $val )` (`reset()`: the first value, or false when empty).
pub fn acf_unarray(v: Value) -> Value {
    match v {
        Value::Array(a) => a
            .iter()
            .next()
            .map(|(_, x)| x.clone())
            .unwrap_or(Value::Bool(false)),
        other => other,
    }
}

/// `acf_decode_choices( $string, $array_keys )`.
pub fn acf_decode_choices(value: &Value, array_keys: bool) -> Value {
    match value {
        Value::Array(_) => return value.clone(),
        _ if php::is_numeric(value) => {}
        Value::String(b) if b.is_empty() => return php::empty_array(),
        Value::String(_) => {}
        _ => return php::empty_array(),
    }
    let text = String::from_utf8_lossy(&value.to_string_bytes()).into_owned();
    let mut out = PhpArray::new();
    for line in text.split('\n') {
        let (k, v) = if line.contains(" : ") {
            let mut parts = line.split(" : ");
            let k = parts.next().unwrap_or("");
            let v = parts.next().unwrap_or("");
            (trim(k), trim(v))
        } else {
            (trim(line), trim(line))
        };
        out.insert(php::key(&k), s(&v));
    }
    if array_keys {
        return php::list(out.iter().map(|(k, _)| match k {
            php::Key::Int(n) => Value::Int(*n),
            php::Key::String(b) => Value::String(b.clone()),
        }));
    }
    Value::Array(out)
}

fn trim(text: &str) -> String {
    String::from_utf8_lossy(&php::trim(text.as_bytes())).into_owned()
}

/// `acf_field_select::format_value_single()`.
pub fn format_value_single(value: Value, field: &Value) -> Value {
    if acf_is_empty(&value) {
        return value;
    }
    let choices = php::at(field, "choices");
    let label = match &choices {
        Value::Array(a) => a
            .get(&key_of(&value))
            .filter(|v| !matches!(v, Value::Null))
            .cloned()
            .unwrap_or_else(|| value.clone()),
        _ => acf_maybe_get(&choices, &php::str_of(&value), value.clone()),
    };
    match php::at_str(field, "return_format").as_str() {
        "label" => label,
        "array" => php::assoc([("value", value), ("label", label)]),
        _ => value,
    }
}

/// `acf_field_select::format_value()`.
pub fn format_value(value: Value, field: &Value) -> Value {
    match value {
        Value::Array(a) => {
            let mut out = PhpArray::new();
            for (k, v) in a.iter() {
                out.insert(k.clone(), format_value_single(v.clone(), field));
            }
            Value::Array(out)
        }
        other => format_value_single(other, field),
    }
}

/// `acf_field_select::update_value()`.
pub fn update_value<C: ScfContext>(
    cx: &mut C,
    value: Value,
    post_id: &Value,
    field: &Value,
) -> Value {
    if php::empty(&value) {
        return value;
    }
    let value = if php::is_array(&value) {
        php::array_map(&value, |v| {
            if php::is_scalar(v) {
                Value::String(v.to_string_bytes())
            } else {
                s("")
            }
        })
    } else {
        value
    };
    if !php::empty_at(field, "save_options") && php::is_array(&value) {
        let selector = if php::at(field, "ID").to_bool() {
            php::at(field, "ID")
        } else {
            php::at(field, "key")
        };
        let field = acf_get_field(cx, &selector);
        if php::empty_at(&field, "ID") {
            return value;
        }
        append_user_choices_to_field(cx, &value, post_id, field);
    }
    value
}

/// `acf_field_select::append_user_choices_to_field()`.
pub fn append_user_choices_to_field<C: ScfContext>(
    cx: &mut C,
    value: &Value,
    post_id: &Value,
    mut field: Value,
) {
    let allow = wprs_hooks::apply_filters(
        cx,
        "acf/fields/allow_append_choices",
        Value::Bool(true),
        &[field.clone(), post_id.clone()],
    );
    if !allow.to_bool() {
        return;
    }
    let max = wprs_hooks::apply_filters(
        cx,
        "acf/fields/max_appended_choices",
        Value::Int(1000),
        &[field.clone(), post_id.clone()],
    )
    .to_int();
    let mut appended = false;
    for v in php::values(value) {
        let mut choices = php::as_array(&php::at(&field, "choices"));
        if choices
            .get(&key_of(&v))
            .is_some_and(|x| !matches!(x, Value::Null))
        {
            continue;
        }
        let v = php::wp_unslash(v);
        let v = wprs_formatting::text::sanitize_text_field(cx, v).unwrap_or_else(|_| s(""));
        if matches!(&v, Value::String(b) if b.is_empty())
            || choices
                .get(&key_of(&v))
                .is_some_and(|x| !matches!(x, Value::Null))
        {
            continue;
        }
        if choices.len() as i64 >= max {
            break;
        }
        choices.insert(key_of(&v), v);
        php::set(&mut field, "choices", Value::Array(choices));
        appended = true;
    }
    if appended {
        let field = php::wp_slash(field);
        acf_skip_internal_post_sanitization(cx, |cx| acf_update_field(cx, field, &[]));
    }
}

/// `acf_field_select::translate_field()`.
pub fn translate_field<C: ScfContext>(cx: &mut C, mut field: Value) -> Value {
    let choices = acf_translate(cx, php::at(&field, "choices"));
    php::set(&mut field, "choices", choices);
    field
}

impl<C: ScfContext> AcfField<C> for Select {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "select",
            "Select",
            "choice",
            "A dropdown list with a selection of choices that you specify.",
            "select",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("multiple", Value::Int(0)),
            ("allow_null", Value::Int(0)),
            ("choices", php::empty_array()),
            ("default_value", s("")),
            ("ui", Value::Int(0)),
            ("ajax", Value::Int(0)),
            ("placeholder", s("")),
            ("return_format", s("value")),
            ("create_options", Value::Int(0)),
            ("save_options", Value::Int(0)),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[
            Method::LoadValue,
            Method::UpdateField,
            Method::UpdateValue,
            Method::TranslateField,
            Method::FormatValue,
        ]
    }

    fn load_value(&self, _cx: &mut C, value: Value, _post_id: &Value, field: &Value) -> Value {
        if php::at(field, "multiple").to_bool() {
            if acf_is_empty(&value) {
                return php::empty_array();
            }
            return acf_array(value);
        }
        acf_unarray(value)
    }

    fn update_field(&self, _cx: &mut C, mut field: Value) -> Value {
        let choices = acf_decode_choices(&php::at(&field, "choices"), false);
        php::set(&mut field, "choices", choices);
        let mut default = acf_decode_choices(&php::at(&field, "default_value"), true);
        if !php::at(&field, "multiple").to_bool() {
            default = acf_unarray(default);
        }
        php::set(&mut field, "default_value", default);
        field
    }

    fn update_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        update_value(cx, value, post_id, field)
    }

    fn translate_field(&self, cx: &mut C, field: Value) -> Value {
        translate_field(cx, field)
    }

    fn format_value(
        &self,
        _cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape: bool,
    ) -> Value {
        format_value(value, field)
    }
}
