//! includes/fields/class-acf-field-accordion.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Accordion;

impl<C: ScfContext> AcfField<C> for Accordion {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "accordion",
            "Accordion",
            "layout",
            "Allows you to group and organize custom fields into collapsable panels that are shown while editing content. Useful for keeping large datasets tidy.",
            "accordion",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("open", Value::Int(0)),
            ("multi_expand", Value::Int(0)),
            ("endpoint", Value::Int(0)),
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
        &[Method::LoadField]
    }

    /// `acf_field__accordion::load_field()`.
    fn load_field(&self, _cx: &mut C, mut field: Value) -> Value {
        php::set(&mut field, "name", s(""));
        php::set(&mut field, "required", Value::Int(0));
        php::set(&mut field, "value", Value::Bool(false));
        field
    }
}
