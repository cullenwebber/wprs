//! includes/fields/class-acf-field-checkbox.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use super::class_acf_field_select::{self as select, acf_array, acf_decode_choices};
use crate::includes::acf_field_functions::acf_get_field;
use crate::includes::api::api_helpers::acf_is_empty;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Checkbox;

impl<C: ScfContext> AcfField<C> for Checkbox {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "checkbox",
            "Checkbox",
            "choice",
            "A group of checkbox inputs that allow the user to select one, or multiple values that you specify.",
            "checkbox",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("layout", s("vertical")),
            ("choices", php::empty_array()),
            ("default_value", s("")),
            ("allow_custom", Value::Int(0)),
            ("save_custom", Value::Int(0)),
            ("toggle", Value::Int(0)),
            ("return_format", s("value")),
            ("custom_choice_button_text", s("Add new choice")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[
            Method::ValidateValue,
            Method::UpdateField,
            Method::UpdateValue,
            Method::TranslateField,
            Method::FormatValue,
        ]
    }

    fn validate_value(
        &self,
        _cx: &mut C,
        valid: Value,
        value: &Value,
        field: &Value,
        _input: &Value,
    ) -> Value {
        if !php::is_array(value) || php::empty_at(field, "allow_custom") {
            return valid;
        }
        for v in php::values(value) {
            if php::empty(&v) && !php::identical(&v, &s("0")) {
                return s("Checkbox custom values cannot be empty. Uncheck any empty values.");
            }
        }
        valid
    }

    fn update_field(&self, _cx: &mut C, mut field: Value) -> Value {
        let choices = acf_decode_choices(&php::at(&field, "choices"), false);
        php::set(&mut field, "choices", choices);
        let default = acf_decode_choices(&php::at(&field, "default_value"), true);
        php::set(&mut field, "default_value", default);
        field
    }

    fn update_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        if php::empty(&value) {
            return value;
        }
        let value = select::update_value(cx, value, post_id, field);
        if php::at(field, "save_custom").to_bool() {
            let selector = if php::at(field, "ID").to_bool() {
                php::at(field, "ID")
            } else {
                php::at(field, "key")
            };
            let field = acf_get_field(cx, &selector);
            if !field.to_bool() {
                return Value::Bool(false);
            }
            if !php::at(&field, "ID").to_bool() {
                return value;
            }
            select::append_user_choices_to_field(cx, &value, post_id, field);
        }
        value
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
        if acf_is_empty(&value) {
            return php::empty_array();
        }
        select::format_value(acf_array(value), field)
    }
}
