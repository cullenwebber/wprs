//! includes/fields/class-acf-field-post_object.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::api::api_helpers::{acf_get_numeric, acf_idval, acf_is_sequential_array};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct PostObject;

impl<C: ScfContext> AcfField<C> for PostObject {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "post_object",
            "Post Object",
            "relational",
            "An interactive and customizable UI for picking one or many posts, pages or post type items with the option to search. ",
            "post_object",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("post_type", php::empty_array()),
            ("taxonomy", php::empty_array()),
            ("allow_null", Value::Int(0)),
            ("multiple", Value::Int(0)),
            ("return_format", s("object")),
            ("ui", Value::Int(1)),
            ("bidirectional_target", php::empty_array()),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::LoadValue, Method::FormatValue, Method::UpdateValue]
    }

    /// `acf_field_post_object::load_value()`.
    fn load_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        if php::identical(&value, &s("null")) {
            return Value::Bool(false);
        }
        value
    }

    /// `acf_field_post_object::update_value()`.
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

    /// `acf_field_post_object::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        let mut value = acf_get_numeric(&value);
        if php::empty(&value) {
            return Value::Bool(false);
        }
        if php::at_str(field, "return_format") == "object" {
            let mut posts = Vec::new();
            for v in php::values(&value) {
                if let Some(p) = cx.host_get_post(v.to_int()) {
                    posts.push(p);
                }
            }
            value = php::list(posts);
        }
        if php::empty_at(field, "multiple") && php::is_array(&value) {
            value = php::values(&value)
                .into_iter()
                .next()
                .unwrap_or(Value::Bool(false));
        }
        value
    }
}
