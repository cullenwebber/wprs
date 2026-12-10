//! includes/fields/class-acf-field-file.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::api::api_helpers::{acf_get_attachment, acf_idval, wp_get_attachment_url};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct File;

impl<C: ScfContext> AcfField<C> for File {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "file",
            "File",
            "content",
            "Uses the native WordPress media picker to upload, or choose files.",
            "file",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("return_format", s("array")),
            ("library", s("all")),
            ("min_size", Value::Int(0)),
            ("max_size", Value::Int(0)),
            ("mime_types", s("")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[
            Method::FormatValue,
            Method::UpdateValue,
            Method::ValidateValue,
        ]
    }

    /// `acf_field_file::update_value()`.
    fn update_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        if php::empty(&value) {
            return value;
        }
        Value::Int(acf_idval(&value))
    }

    /// `acf_field_file::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        if php::empty(&value) || !php::is_numeric(&value) {
            return Value::Bool(false);
        }
        let id = value.to_int();
        match php::at_str(field, "return_format").as_str() {
            "url" => wp_get_attachment_url(cx, id),
            "array" => acf_get_attachment(cx, id),
            _ => Value::Int(id),
        }
    }

    /// `acf_field_file::validate_value()`.
    fn validate_value(
        &self,
        _cx: &mut C,
        valid: Value,
        _value: &Value,
        _field: &Value,
        _input: &Value,
    ) -> Value {
        valid
    }
}
