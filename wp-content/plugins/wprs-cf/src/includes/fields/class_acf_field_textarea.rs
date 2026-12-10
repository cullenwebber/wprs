//! includes/fields/class-acf-field-textarea.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use super::class_acf_field_text::maxlength_check;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Textarea;

impl<C: ScfContext> AcfField<C> for Textarea {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "textarea",
            "Text Area",
            "basic",
            "A basic textarea input for storing paragraphs of text.",
            "textarea",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("default_value", s("")),
            ("new_lines", s("")),
            ("maxlength", s("")),
            ("placeholder", s("")),
            ("rows", s("")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::FormatValue, Method::ValidateValue]
    }

    fn format_value(
        &self,
        _cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape: bool,
    ) -> Value {
        if php::empty(&value) || !php::is_string(&value) {
            return value;
        }
        let new_lines = php::at(field, "new_lines");
        let bytes = value.to_string_bytes();
        if new_lines.loose_eq(&s("wpautop")) {
            return Value::String(wprs_formatting::autop::wpautop(&bytes, true).unwrap_or(bytes));
        }
        if new_lines.loose_eq(&s("br")) {
            return Value::String(nl2br(&bytes));
        }
        value
    }

    fn validate_value(
        &self,
        _cx: &mut C,
        valid: Value,
        value: &Value,
        field: &Value,
        _input: &Value,
    ) -> Value {
        let max = php::at(field, "maxlength");
        if max.to_bool() && php::is_scalar(value) {
            return maxlength_check(valid, value, field);
        }
        valid
    }
}

/// PHP `nl2br()`: `<br />` before each `\r\n`, `\n\r`, `\n` or `\r`.
pub fn nl2br(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 16);
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        if c == b'\r' || c == b'\n' {
            out.extend_from_slice(b"<br />");
            out.push(c);
            if i + 1 < text.len() {
                let n = text[i + 1];
                if (c == b'\r' && n == b'\n') || (c == b'\n' && n == b'\r') {
                    out.push(n);
                    i += 1;
                }
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}
