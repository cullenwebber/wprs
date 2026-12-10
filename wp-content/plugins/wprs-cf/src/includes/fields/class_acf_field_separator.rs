//! includes/fields/class-acf-field-separator.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Separator;

impl<C: ScfContext> AcfField<C> for Separator {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        let mut info = type_info(cx, "separator", "Separator", "layout", "", "separator");
        info.doc_url.clear();
        info.tutorial_url.clear();
        info
    }

    fn supports(&self) -> Value {
        php::assoc([("required", Value::Bool(false))])
    }

    fn show_in_rest(&self) -> bool {
        false
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::LoadField]
    }

    /// `acf_field_separator::load_field()`.
    fn load_field(&self, _cx: &mut C, mut field: Value) -> Value {
        php::set(&mut field, "name", s(""));
        php::set(&mut field, "required", Value::Int(0));
        php::set(&mut field, "value", Value::Bool(false));
        field
    }
}
