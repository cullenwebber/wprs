//! includes/fields/class-acf-field-radio.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use super::class_acf_field_select::{self as select, acf_decode_choices};
use crate::includes::acf_field_functions::{acf_get_field, acf_update_field};
use crate::includes::acf_wp_functions::acf_skip_internal_post_sanitization;
use crate::includes::class_acf_data::key_of;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Radio;

/// `acf_field_radio::update_field()`.
pub fn update_field(mut field: Value) -> Value {
    let choices = acf_decode_choices(&php::at(&field, "choices"), false);
    php::set(&mut field, "choices", choices);
    field
}

/// `acf_field_radio::load_value()` (`array_pop`).
pub fn load_value(value: Value) -> Value {
    match value {
        Value::Array(a) => a
            .iter()
            .last()
            .map(|(_, v)| v.clone())
            .unwrap_or(Value::Null),
        other => other,
    }
}

impl<C: ScfContext> AcfField<C> for Radio {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "radio",
            "Radio Button",
            "choice",
            "A group of radio button inputs that allows the user to make a single selection from values that you specify.",
            "radio",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("layout", s("vertical")),
            ("choices", php::empty_array()),
            ("default_value", s("")),
            ("other_choice", Value::Int(0)),
            ("save_other_choice", Value::Int(0)),
            ("allow_null", Value::Int(0)),
            ("return_format", s("value")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[
            Method::UpdateField,
            Method::UpdateValue,
            Method::LoadValue,
            Method::TranslateField,
            Method::FormatValue,
        ]
    }

    fn update_field(&self, _cx: &mut C, field: Value) -> Value {
        update_field(field)
    }

    fn update_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        if !value.to_bool() && !php::is_numeric(&value) {
            return value;
        }
        let choices = php::at(field, "choices");
        let known = match &choices {
            Value::Array(a) => a
                .get(&key_of(&value))
                .is_some_and(|v| !matches!(v, Value::Null)),
            _ => false,
        };
        if !php::at(field, "save_other_choice").to_bool() || known {
            return value;
        }
        let selector = if php::at(field, "ID").to_bool() {
            php::at(field, "ID")
        } else {
            php::at(field, "key")
        };
        let mut field = acf_get_field(cx, &selector);
        if !php::at(&field, "ID").to_bool() {
            return value;
        }
        let value = php::wp_unslash(value);
        let value = wprs_formatting::text::sanitize_text_field(cx, value).unwrap_or_else(|_| s(""));
        let allow = wprs_hooks::apply_filters(
            cx,
            "acf/fields/allow_append_choices",
            Value::Bool(true),
            &[field.clone(), post_id.clone()],
        );
        if !allow.to_bool() {
            return value;
        }
        let max = wprs_hooks::apply_filters(
            cx,
            "acf/fields/max_appended_choices",
            Value::Int(1000),
            &[field.clone(), post_id.clone()],
        )
        .to_int();
        let mut choices = php::as_array(&php::at(&field, "choices"));
        if choices.len() as i64 >= max {
            return value;
        }
        choices.insert(key_of(&value), value.clone());
        php::set(&mut field, "choices", Value::Array(choices));
        let field = php::wp_slash(field);
        acf_skip_internal_post_sanitization(cx, |cx| acf_update_field(cx, field, &[]));
        value
    }

    fn load_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        load_value(value)
    }

    fn translate_field(&self, cx: &mut C, field: Value) -> Value {
        select::translate_field(cx, field)
    }

    fn format_value(
        &self,
        _cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape: bool,
    ) -> Value {
        select::format_value(value, field)
    }
}
