//! includes/fields/class-acf-field-gallery.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::api::api_helpers::{
    acf_get_array, acf_get_attachment, acf_idval, wp_get_attachment_url,
};
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, post};

pub struct Gallery;

impl<C: ScfContext> AcfField<C> for Gallery {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        let mut info = type_info(
            cx,
            "gallery",
            "Gallery",
            "content",
            "An interactive interface for managing a collection of attachments, such as images.",
            "gallery",
        );
        info.pro = true;
        info
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("return_format", s("array")),
            ("preview_size", s("medium")),
            ("insert", s("append")),
            ("library", s("all")),
            ("min", Value::Int(0)),
            ("max", Value::Int(0)),
            ("min_width", Value::Int(0)),
            ("min_height", Value::Int(0)),
            ("min_size", Value::Int(0)),
            ("max_width", Value::Int(0)),
            ("max_height", Value::Int(0)),
            ("max_size", Value::Int(0)),
            ("mime_types", s("")),
        ])
    }

    fn supports(&self) -> Value {
        php::assoc([("bindings", Value::Bool(false))])
    }

    fn methods(&self) -> &'static [Method] {
        &[
            Method::FormatValue,
            Method::ValidateValue,
            Method::UpdateValue,
        ]
    }

    /// `acf_field_gallery::update_value()`.
    fn update_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        if php::empty(&value) {
            return value;
        }
        let arr = acf_get_array(&value, "");
        let ids: Vec<Value> = php::values(&arr)
            .iter()
            .map(|v| s(&acf_idval(v).to_string()))
            .collect();
        php::list(ids)
    }

    /// `acf_field_gallery::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        if !value.to_bool() {
            return Value::Bool(false);
        }
        let arr = acf_get_array(&value, "");
        let fmt = php::at_str(field, "return_format");
        let mut out = Vec::new();
        for v in php::values(&arr) {
            let id = v.to_int();
            let Some(p) = post::get_post(cx, id) else {
                continue;
            };
            if p.post_type != "attachment" {
                continue;
            }
            let item = match fmt.as_str() {
                "array" => acf_get_attachment(cx, id),
                "url" => wp_get_attachment_url(cx, id),
                "object" => cx.host_get_post(id).unwrap_or(Value::Int(id)),
                _ => Value::Int(id),
            };
            out.push(item);
        }
        if out.is_empty() {
            Value::Bool(false)
        } else {
            php::list(out)
        }
    }

    /// `acf_field_gallery::validate_value()`.
    fn validate_value(
        &self,
        cx: &mut C,
        valid: Value,
        value: &Value,
        field: &Value,
        _input: &Value,
    ) -> Value {
        if !php::identical(&valid, &Value::Bool(true)) {
            return valid;
        }
        let items = if php::is_array(value) {
            php::values(value)
        } else {
            Vec::new()
        };
        for item in &items {
            if php::is_numeric(item) {
                let id = item.to_int();
                let valid_img = post::get_post(cx, id).is_some_and(|p| {
                    p.post_type == "attachment" && p.post_mime_type.starts_with("image/")
                });
                if !valid_img {
                    return s("File must be a valid image.");
                }
            }
        }
        let min = php::at(field, "min").to_int();
        if min > 0 && (items.len() as i64) < min {
            let label = php::at_str(field, "label");
            let word = if min == 1 { "selection" } else { "selections" };
            return s(&format!("{label} requires at least {min} {word}"));
        }
        valid
    }
}
