//! includes/fields/class-acf-field-image.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use super::class_acf_field_file::File;
use crate::includes::api::api_helpers::{acf_get_attachment, wp_get_attachment_url};
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, post};

pub struct Image;

impl<C: ScfContext> AcfField<C> for Image {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "image",
            "Image",
            "content",
            "Uses the native WordPress media picker to upload, or choose images.",
            "image",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("return_format", s("array")),
            ("preview_size", s("medium")),
            ("library", s("all")),
            ("min_width", Value::Int(0)),
            ("min_height", Value::Int(0)),
            ("min_size", Value::Int(0)),
            ("max_width", Value::Int(0)),
            ("max_height", Value::Int(0)),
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

    /// `acf_field_image::update_value()`.
    fn update_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        File.update_value(cx, value, post_id, field)
    }

    /// `acf_field_image::format_value()`.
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

    /// `acf_field_image::validate_value()`.
    fn validate_value(
        &self,
        cx: &mut C,
        valid: Value,
        value: &Value,
        field: &Value,
        input: &Value,
    ) -> Value {
        if !php::identical(&valid, &Value::Bool(true)) || php::empty(value) {
            return valid;
        }
        if php::is_numeric(value) {
            let id = value.to_int();
            let valid_img = post::get_post(cx, id).is_some_and(|p| {
                p.post_type == "attachment" && p.post_mime_type.starts_with("image/")
            });
            if !valid_img {
                return s("File must be a valid image.");
            }
        }
        File.validate_value(cx, valid, value, field, input)
    }
}
