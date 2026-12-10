//! includes/fields/class-acf-field-button-group.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use super::{class_acf_field_radio as radio, class_acf_field_select as select};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct ButtonGroup;

impl<C: ScfContext> AcfField<C> for ButtonGroup {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "button_group",
            "Button Group",
            "choice",
            "A group of buttons with values that you specify, users can choose one option from the values provided.",
            "button_group",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("choices", php::empty_array()),
            ("default_value", s("")),
            ("allow_null", Value::Int(0)),
            ("return_format", s("value")),
            ("layout", s("horizontal")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[
            Method::UpdateField,
            Method::LoadValue,
            Method::TranslateField,
            Method::FormatValue,
        ]
    }

    fn update_field(&self, _cx: &mut C, field: Value) -> Value {
        radio::update_field(field)
    }

    fn load_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        radio::load_value(value)
    }

    fn translate_field(&self, cx: &mut C, field: Value) -> Value {
        select::translate_field(cx, field)
    }

    fn format_value(
        &self,
        _cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape: bool,
    ) -> Value {
        select::format_value(value, field)
    }
}
