//! includes/fields/class-acf-field-text.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, acf_strlen, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Text;

impl<C: ScfContext> AcfField<C> for Text {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "text",
            "Text",
            "basic",
            "A basic text input, useful for storing single string values.",
            "text",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("default_value", s("")),
            ("maxlength", s("")),
            ("placeholder", s("")),
            ("prepend", s("")),
            ("append", s("")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::ValidateValue]
    }

    fn validate_value(
        &self,
        _cx: &mut C,
        valid: Value,
        value: &Value,
        field: &Value,
        _input: &Value,
    ) -> Value {
        maxlength_check(valid, value, field)
    }
}

/// The `maxlength` check text and textarea share.
pub fn maxlength_check(valid: Value, value: &Value, field: &Value) -> Value {
    let max = php::at(field, "maxlength");
    if php::isset(field, "maxlength")
        && max.to_bool()
        && php::is_scalar(value)
        && (acf_strlen(value) as f64) > max.to_float()
    {
        return s(&format!(
            "Value must not exceed {} characters",
            max.to_int()
        ));
    }
    valid
}
