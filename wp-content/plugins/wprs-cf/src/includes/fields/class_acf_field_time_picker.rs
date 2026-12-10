//! includes/fields/class-acf-field-time_picker.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::api::api_helpers::acf_format_date;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct TimePicker;

impl<C: ScfContext> AcfField<C> for TimePicker {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        let mut info = type_info(
            cx,
            "time_picker",
            "Time Picker",
            "advanced",
            "An interactive UI for picking a time. The time format can be customized using the field settings.",
            "time_picker",
        );
        info.preview_image = format!(
            "{}/assets/images/field-type-previews/field-preview-time.png",
            crate::includes::acf_utility_functions::acf_get_url(cx, "")
        );
        info
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("display_format", s("g:i a")),
            ("return_format", s("g:i a")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::FormatValue, Method::LoadField]
    }

    /// `acf_field_time_picker::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        let fmt = php::at_str(field, "return_format");
        acf_format_date(cx, &value, &fmt)
    }

    /// `acf_field_time_picker::load_field()`.
    fn load_field(&self, _cx: &mut C, mut field: Value) -> Value {
        if php::empty_at(&field, "display_format") {
            php::set(&mut field, "display_format", s("g:i a"));
        }
        if php::empty_at(&field, "return_format") {
            php::set(&mut field, "return_format", s("g:i a"));
        }
        field
    }
}
