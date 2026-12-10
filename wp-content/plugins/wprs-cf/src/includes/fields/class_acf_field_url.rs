//! includes/fields/class-acf-field-url.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Url;

impl<C: ScfContext> AcfField<C> for Url {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "url",
            "URL",
            "basic",
            "A text input specifically designed for storing web addresses.",
            "url",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([("default_value", s("")), ("placeholder", s(""))])
    }

    fn supports(&self) -> Value {
        php::assoc([("escaping_html", Value::Bool(true))])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::ValidateValue, Method::FormatValue]
    }

    fn validate_value(
        &self,
        _cx: &mut C,
        valid: Value,
        value: &Value,
        _field: &Value,
        _input: &Value,
    ) -> Value {
        if php::empty(value) {
            return valid;
        }
        let Value::String(b) = value else {
            return s("Value must be a valid URL");
        };
        let has_scheme = b.windows(3).any(|w| w == b"://");
        if has_scheme || b.starts_with(b"//") {
            valid
        } else {
            s("Value must be a valid URL")
        }
    }

    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        _post_id: &Value,
        _field: &Value,
        escape_html: bool,
    ) -> Value {
        if escape_html {
            if php::is_string(&value) {
                return wprs_formatting::url::esc_url(cx, value, Value::Null, s("display"))
                    .unwrap_or_else(|_| s(""));
            }
            return s("");
        }
        value
    }
}
