//! includes/fields/class-acf-field-output.php.

use super::class_acf_field::{AcfField, FieldTypeInfo};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value};

pub struct Output;

impl<C: ScfContext> AcfField<C> for Output {
    fn info(&self, _cx: &mut C) -> FieldTypeInfo {
        FieldTypeInfo {
            name: "output",
            label: "output".into(),
            category: "",
            public: false,
            ..Default::default()
        }
    }

    fn defaults(&self) -> Value {
        php::assoc([("html", Value::Bool(false))])
    }

    fn show_in_rest(&self) -> bool {
        false
    }
}
