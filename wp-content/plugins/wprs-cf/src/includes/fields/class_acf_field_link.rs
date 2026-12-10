//! includes/fields/class-acf-field-link.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Link;

impl Link {
    /// `acf_field_link::get_link( $value )`.
    fn get_link(value: &Value) -> Value {
        let mut link = php::assoc([("title", s("")), ("url", s("")), ("target", s(""))]);
        if php::is_array(value) {
            let defaults = php::as_array(&link);
            link = php::wp_parse_args(value, &defaults);
        } else if php::is_string(value) {
            php::set(&mut link, "url", value.clone());
        }
        link
    }
}

impl<C: ScfContext> AcfField<C> for Link {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "link",
            "Link",
            "relational",
            "Allows you to specify a link and its properties such as title and target using the WordPress native link picker.",
            "link",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([("return_format", s("array"))])
    }

    fn methods(&self) -> &'static [Method] {
        &[
            Method::FormatValue,
            Method::ValidateValue,
            Method::UpdateValue,
        ]
    }

    /// `acf_field_link::update_value()`.
    fn update_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        if php::empty(&value) || php::empty_at(&value, "url") {
            return s("");
        }
        value
    }

    /// `acf_field_link::format_value()`.
    fn format_value(
        &self,
        _cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        if php::empty(&value) {
            return value;
        }
        let link = Self::get_link(&value);
        if php::at_str(field, "return_format") == "url" {
            return php::at(&link, "url");
        }
        link
    }

    /// `acf_field_link::validate_value()`.
    fn validate_value(
        &self,
        _cx: &mut C,
        valid: Value,
        value: &Value,
        field: &Value,
        _input: &Value,
    ) -> Value {
        if php::empty_at(field, "required") {
            return valid;
        }
        if php::empty(value) || php::empty_at(value, "url") {
            return Value::Bool(false);
        }
        valid
    }
}
