//! includes/fields/class-acf-field-email.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Email;

/// `filter_var( $value, FILTER_VALIDATE_EMAIL, FILTER_FLAG_EMAIL_UNICODE ) !== false`,
/// the flags SCF passes (`defined( 'FILTER_FLAG_EMAIL_UNICODE' )` is true).
pub fn filter_validate_email(value: &[u8]) -> bool {
    wprs_php::filter::filter_validate_email(value, wprs_php::filter::FILTER_FLAG_EMAIL_UNICODE)
}

impl<C: ScfContext> AcfField<C> for Email {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "email",
            "Email",
            "basic",
            "A text input specifically designed for storing email addresses.",
            "email",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("default_value", s("")),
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
        cx: &mut C,
        valid: Value,
        value: &Value,
        _field: &Value,
        _input: &Value,
    ) -> Value {
        if value.to_bool() {
            let unslashed = php::wp_unslash(value.clone()).to_string_bytes();
            if !filter_validate_email(&unslashed) {
                let escaped = wprs_formatting::escaping::esc_html(cx, &value.to_string_bytes())
                    .map(|v| php::str_of(&v))
                    .unwrap_or_default();
                return s(&format!("'{escaped}' is not a valid email address"));
            }
        }
        valid
    }
}
