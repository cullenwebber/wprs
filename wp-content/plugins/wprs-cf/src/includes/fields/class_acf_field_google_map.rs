//! includes/fields/class-acf-field-google-map.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, PhpArray, Value, s};

pub struct GoogleMap;

fn json_to_php(val: &serde_json::Value) -> Value {
    match val {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => n
            .as_i64()
            .map(Value::Int)
            .or_else(|| n.as_f64().map(Value::Float))
            .unwrap_or(Value::Null),
        serde_json::Value::String(t) => s(t),
        serde_json::Value::Array(items) => php::list(items.iter().map(json_to_php)),
        serde_json::Value::Object(map) => {
            let mut a = PhpArray::new();
            for (k, v) in map {
                a.insert(php::key(k), json_to_php(v));
            }
            Value::Array(a)
        }
    }
}

impl<C: ScfContext> AcfField<C> for GoogleMap {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "google_map",
            "Google Map",
            "advanced",
            "An interactive UI for selecting a location using Google Maps. Requires a Google Maps API key and additional configuration to display correctly.",
            "google_map",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("height", s("")),
            ("center_lat", s("")),
            ("center_lng", s("")),
            ("zoom", s("")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::LoadValue, Method::UpdateValue]
    }

    /// `acf_field_google_map::load_value()`.
    fn load_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        if value.to_bool() {
            let defaults = php::as_array(&php::assoc([
                ("address", s("")),
                ("lat", Value::Int(0)),
                ("lng", Value::Int(0)),
            ]));
            return php::wp_parse_args(&value, &defaults);
        }
        Value::Bool(false)
    }

    /// `acf_field_google_map::update_value()`.
    fn update_value(
        &self,
        _cx: &mut C,
        mut value: Value,
        _post_id: &Value,
        _field: &Value,
    ) -> Value {
        if php::is_string(&value) {
            let unslashed = php::str_of(&php::wp_unslash(value));
            value = serde_json::from_str::<serde_json::Value>(&unslashed)
                .map(|j| json_to_php(&j))
                .unwrap_or(Value::Null);
        }
        if value.to_bool() {
            Value::Array(php::to_array(value))
        } else {
            Value::Bool(false)
        }
    }
}
