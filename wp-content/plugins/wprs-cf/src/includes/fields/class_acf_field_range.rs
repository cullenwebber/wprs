//! includes/fields/class-acf-field-range.php (extends acf_field_number).

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Range;

impl<C: ScfContext> AcfField<C> for Range {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "range",
            "Range",
            "basic",
            "An input for selecting a numerical value within a specified range using a range slider element.",
            "range",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("default_value", s("")),
            ("min", s("")),
            ("max", s("")),
            ("step", s("")),
            ("prepend", s("")),
            ("append", s("")),
        ])
    }

    /// acf_field_range extends acf_field_number, so it inherits the number
    /// field's `validate_value` and `update_value` hooks.
    fn methods(&self) -> &'static [Method] {
        &[Method::ValidateValue, Method::UpdateValue]
    }

    fn validate_value(
        &self,
        cx: &mut C,
        valid: Value,
        value: &Value,
        field: &Value,
        input: &Value,
    ) -> Value {
        <super::class_acf_field_number::Number as AcfField<C>>::validate_value(
            &super::class_acf_field_number::Number,
            cx,
            valid,
            value,
            field,
            input,
        )
    }

    fn update_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        <super::class_acf_field_number::Number as AcfField<C>>::update_value(
            &super::class_acf_field_number::Number,
            cx,
            value,
            post_id,
            field,
        )
    }
}
