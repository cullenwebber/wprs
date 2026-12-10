//! includes/fields/class-acf-field-message.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Message;

impl<C: ScfContext> AcfField<C> for Message {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        let mut info = type_info(
            cx,
            "message",
            "Message",
            "layout",
            "Used to display a message to editors alongside other fields. Useful for providing additional context or instructions around your fields.",
            "message",
        );
        info.doc_url.clear();
        info.tutorial_url.clear();
        info
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("message", s("")),
            ("esc_html", Value::Int(0)),
            ("new_lines", s("wpautop")),
        ])
    }

    fn supports(&self) -> Value {
        php::assoc([
            ("required", Value::Bool(false)),
            ("bindings", Value::Bool(false)),
        ])
    }

    fn show_in_rest(&self) -> bool {
        false
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::TranslateField, Method::LoadField]
    }

    /// `acf_field_message::load_field()`.
    fn load_field(&self, _cx: &mut C, mut field: Value) -> Value {
        php::set(&mut field, "name", s(""));
        php::set(&mut field, "instructions", s(""));
        php::set(&mut field, "required", Value::Int(0));
        php::set(&mut field, "value", Value::Bool(false));
        field
    }

    /// `acf_field_message::translate_field()`.
    fn translate_field(&self, _cx: &mut C, field: Value) -> Value {
        field
    }
}
