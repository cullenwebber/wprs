//! includes/fields/class-acf-field-tab.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Tab;

impl<C: ScfContext> AcfField<C> for Tab {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        let mut info = type_info(
            cx,
            "tab",
            "Tab",
            "layout",
            "Allows you to group fields into tabbed sections in the edit screen. Useful for keeping fields organized and structured.",
            "tab",
        );
        info.preview_image = format!(
            "{}/assets/images/field-type-previews/field-preview-tabs.png",
            crate::includes::acf_utility_functions::acf_get_url(cx, "")
        );
        info
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("placement", s("top")),
            ("endpoint", Value::Int(0)),
            ("selected", Value::Int(0)),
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

    /// `acf_field_tab::load_field()`.
    fn load_field(&self, _cx: &mut C, mut field: Value) -> Value {
        php::set(&mut field, "name", s(""));
        php::set(&mut field, "instructions", s(""));
        php::set(&mut field, "required", Value::Int(0));
        php::set(&mut field, "value", Value::Bool(false));
        field
    }
}
