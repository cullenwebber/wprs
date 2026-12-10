//! includes/fields/class-acf-field-relationship.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::api::api_helpers::{acf_get_array, acf_idval, acf_is_sequential_array};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Relationship;

impl<C: ScfContext> AcfField<C> for Relationship {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "relationship",
            "Relationship",
            "relational",
            "A dual-column interface to select one or more posts, pages, or custom post type items to create a relationship with the item that you're currently editing. Includes options to search and filter.",
            "relationship",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("post_type", php::empty_array()),
            ("taxonomy", php::empty_array()),
            ("min", Value::Int(0)),
            ("max", Value::Int(0)),
            (
                "filters",
                php::list([s("search"), s("post_type"), s("taxonomy")]),
            ),
            ("elements", php::empty_array()),
            ("return_format", s("object")),
            ("bidirectional_target", php::empty_array()),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[
            Method::FormatValue,
            Method::ValidateValue,
            Method::UpdateValue,
        ]
    }

    /// `acf_field_relationship::update_value()`.
    fn update_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        if php::empty(&value) {
            return value;
        }
        if acf_is_sequential_array(&value) {
            let ids: Vec<Value> = php::values(&value)
                .iter()
                .map(|v| s(&acf_idval(v).to_string()))
                .collect();
            php::list(ids)
        } else {
            Value::Int(acf_idval(&value))
        }
    }

    /// `acf_field_relationship::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        if php::empty(&value) {
            return value;
        }
        let ids: Vec<i64> = php::values(&acf_get_array(&value, ""))
            .iter()
            .map(Value::to_int)
            .collect();
        if php::at_str(field, "return_format") == "object" {
            let posts: Vec<Value> = ids
                .into_iter()
                .filter_map(|id| cx.host_get_post(id))
                .collect();
            php::list(posts)
        } else {
            php::list(ids.into_iter().map(Value::Int))
        }
    }

    /// `acf_field_relationship::validate_value()`.
    fn validate_value(
        &self,
        _cx: &mut C,
        valid: Value,
        value: &Value,
        field: &Value,
        _input: &Value,
    ) -> Value {
        let count = if php::is_array(value) {
            php::as_array(value).len() as i64
        } else {
            0
        };
        let min = php::at(field, "min").to_int();
        if count < min {
            let label = php::at_str(field, "label");
            let word = if min == 1 { "selection" } else { "selections" };
            return s(&format!("{label} requires at least {min} {word}"));
        }
        valid
    }
}
