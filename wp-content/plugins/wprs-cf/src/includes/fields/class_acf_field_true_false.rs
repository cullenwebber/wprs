//! includes/fields/class-acf-field-true_false.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::api::api_helpers::acf_translate;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct TrueFalse;

impl<C: ScfContext> AcfField<C> for TrueFalse {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "true_false",
            "True / False",
            "choice",
            "A toggle that allows you to pick a value of 1 or 0 (on or off, true or false, etc). Can be presented as a stylized switch or checkbox.",
            "true_false",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("default_value", Value::Int(0)),
            ("message", s("")),
            ("ui", Value::Int(0)),
            ("ui_on_text", s("")),
            ("ui_off_text", s("")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[
            Method::FormatValue,
            Method::ValidateValue,
            Method::TranslateField,
        ]
    }

    fn format_value(
        &self,
        _cx: &mut C,
        value: Value,
        _post_id: &Value,
        _field: &Value,
        _escape: bool,
    ) -> Value {
        Value::Bool(!php::empty(&value))
    }

    fn validate_value(
        &self,
        _cx: &mut C,
        valid: Value,
        value: &Value,
        field: &Value,
        _input: &Value,
    ) -> Value {
        if !php::at(field, "required").to_bool() {
            return valid;
        }
        if !value.to_bool() {
            return Value::Bool(false);
        }
        valid
    }

    fn translate_field(&self, cx: &mut C, mut field: Value) -> Value {
        for k in ["message", "ui_on_text", "ui_off_text"] {
            let v = acf_translate(cx, php::at(&field, k));
            php::set(&mut field, k, v);
        }
        field
    }
}
