//! includes/fields/class-acf-field-oembed.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Oembed;

impl<C: ScfContext> AcfField<C> for Oembed {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "oembed",
            "oEmbed",
            "content",
            "An interactive component for embedding videos, images, tweets, audio and other content by making use of the native WordPress oEmbed functionality.",
            "oembed",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([("width", s("")), ("height", s(""))])
    }

    fn supports(&self) -> Value {
        php::assoc([("escaping_html", Value::Bool(true))])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::PrepareField, Method::FormatValue]
    }

    /// `acf_field_oembed::prepare_field()`.
    fn prepare_field(&self, _cx: &mut C, mut field: Value) -> Value {
        if !php::at(&field, "width").to_bool() {
            php::set(&mut field, "width", Value::Int(640));
        }
        if !php::at(&field, "height").to_bool() {
            php::set(&mut field, "height", Value::Int(390));
        }
        field
    }

    /// `acf_field_oembed::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        if php::empty(&value) {
            return value;
        }
        let field = self.prepare_field(cx, field.clone());
        let url = php::str_of(&value);
        let width = php::at(&field, "width").to_int();
        let height = php::at(&field, "height").to_int();
        wprs_hooks::apply_filters(
            cx,
            "embed_oembed_html",
            s(&url),
            &[
                s(&url),
                php::assoc([("width", Value::Int(width)), ("height", Value::Int(height))]),
            ],
        )
    }
}
