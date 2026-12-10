//! includes/fields/class-acf-field-number.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Number;

/// `acf_str_exists( ',', $value )` then `str_replace( ',', '', $value )`.
fn strip_commas(value: Value) -> Value {
    match &value {
        Value::String(b) if b.contains(&b',') => {
            Value::String(b.iter().copied().filter(|c| *c != b',').collect())
        }
        _ => value,
    }
}

impl<C: ScfContext> AcfField<C> for Number {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "number",
            "Number",
            "basic",
            "An input limited to numerical values.",
            "number",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("default_value", s("")),
            ("min", s("")),
            ("max", s("")),
            ("step", s("")),
            ("placeholder", s("")),
            ("prepend", s("")),
            ("append", s("")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::ValidateValue, Method::UpdateValue]
    }

    fn validate_value(
        &self,
        _cx: &mut C,
        mut valid: Value,
        value: &Value,
        field: &Value,
        _input: &Value,
    ) -> Value {
        let value = strip_commas(value.clone());
        if !php::is_numeric(&value) {
            if !php::empty(&value) {
                valid = s("Value must be a number");
            }
            return valid;
        }
        let v = value.to_float();
        let min = php::at(field, "min");
        if php::is_numeric(&min) && v < min.to_float() {
            valid = s(&format!(
                "Value must be equal to or higher than {}",
                php::str_of(&min)
            ));
        }
        let max = php::at(field, "max");
        if php::is_numeric(&max) && v > max.to_float() {
            valid = s(&format!(
                "Value must be equal to or lower than {}",
                php::str_of(&max)
            ));
        }
        valid
    }

    fn update_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        if php::empty(&value) {
            return value;
        }
        strip_commas(value)
    }
}
