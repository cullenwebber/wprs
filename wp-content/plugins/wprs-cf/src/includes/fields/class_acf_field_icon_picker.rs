//! includes/fields/class-acf-field-icon_picker.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::api::api_helpers::{acf_get_attachment, wp_get_attachment_url};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct IconPicker;

impl<C: ScfContext> AcfField<C> for IconPicker {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "icon_picker",
            "Icon Picker",
            "advanced",
            "An interactive UI for selecting an icon. Select from Dashicons, the media library, or a standalone URL input.",
            "icon_picker",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("library", s("all")),
            (
                "tabs",
                php::list([s("dashicons"), s("media_library"), s("url")]),
            ),
            ("return_format", s("string")),
            (
                "default_value",
                php::assoc([("type", Value::Null), ("value", Value::Null)]),
            ),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::ValidateValue, Method::FormatValue]
    }

    /// `acf_field_icon_picker::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        mut value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        if php::empty(&value) {
            if php::isset(field, "default_value") {
                return php::at(field, "default_value");
            }
            return Value::Bool(false);
        }
        let return_format = php::at_str(field, "return_format");
        if php::at_str(&value, "type") == "media_library" {
            let id = php::at(&value, "value").to_int();
            php::set(&mut value, "value", Value::Int(id));
            if return_format == "string" {
                return wp_get_attachment_url(cx, id);
            } else if return_format == "array" {
                let att = acf_get_attachment(cx, id);
                php::set(&mut value, "value", att);
                return value;
            }
        }
        if return_format == "string" {
            return php::at(&value, "value");
        }
        value
    }

    /// `acf_field_icon_picker::validate_value()`.
    fn validate_value(
        &self,
        _cx: &mut C,
        valid: Value,
        value: &Value,
        field: &Value,
        _input: &Value,
    ) -> Value {
        if php::empty(value) && php::empty_at(field, "required") {
            return Value::Bool(true);
        }
        if !php::empty_at(field, "required") && (php::empty(value) || php::empty_at(value, "value"))
        {
            return Value::Bool(false);
        }
        if !php::is_array(value) {
            return valid;
        }
        if !php::isset(value, "type") {
            return s("Icon picker requires an icon type.");
        }
        if !php::isset(value, "value") {
            return s("Icon picker requires a value.");
        }
        Value::Bool(true)
    }
}
