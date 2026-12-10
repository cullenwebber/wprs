//! includes/fields/class-acf-field-color_picker.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct ColorPicker;

impl ColorPicker {
    /// `acf_field_color_picker::string_to_array( $value )`.
    fn string_to_array(value: &Value) -> Value {
        let raw = if php::is_string(value) {
            php::str_of(value).trim().to_string()
        } else {
            String::new()
        };
        if let Some(hex) = raw.strip_prefix('#') {
            if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                let r = i64::from_str_radix(&hex[0..2], 16).unwrap_or(0);
                let g = i64::from_str_radix(&hex[2..4], 16).unwrap_or(0);
                let b = i64::from_str_radix(&hex[4..6], 16).unwrap_or(0);
                return php::assoc([
                    ("red", Value::Int(r)),
                    ("green", Value::Int(g)),
                    ("blue", Value::Int(b)),
                    ("alpha", Value::Float(1.0)),
                ]);
            }
            if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                let d = |i: usize| {
                    let ch = &hex[i..=i];
                    i64::from_str_radix(&format!("{ch}{ch}"), 16).unwrap_or(0)
                };
                return php::assoc([
                    ("red", Value::Int(d(0))),
                    ("green", Value::Int(d(1))),
                    ("blue", Value::Int(d(2))),
                    ("alpha", Value::Float(1.0)),
                ]);
            }
        }
        let lower = raw.to_ascii_lowercase();
        if let Some(inner) = lower
            .strip_prefix("rgba(")
            .or_else(|| lower.strip_prefix("rgb("))
            .and_then(|s| s.strip_suffix(')'))
        {
            let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
            if parts.len() == 4 {
                return php::assoc([
                    ("red", Value::Int(parts[0].parse().unwrap_or(0))),
                    ("green", Value::Int(parts[1].parse().unwrap_or(0))),
                    ("blue", Value::Int(parts[2].parse().unwrap_or(0))),
                    ("alpha", Value::Float(parts[3].parse().unwrap_or(1.0))),
                ]);
            }
            if parts.len() == 3 {
                return php::assoc([
                    ("red", Value::Int(parts[0].parse().unwrap_or(0))),
                    ("green", Value::Int(parts[1].parse().unwrap_or(0))),
                    ("blue", Value::Int(parts[2].parse().unwrap_or(0))),
                    ("alpha", Value::Float(1.0)),
                ]);
            }
        }
        php::assoc([
            ("red", Value::Int(0)),
            ("green", Value::Int(0)),
            ("blue", Value::Int(0)),
            ("alpha", Value::Float(0.0)),
        ])
    }
}

impl<C: ScfContext> AcfField<C> for ColorPicker {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "color_picker",
            "Color Picker",
            "advanced",
            "An interactive UI for selecting a color, or specifying a Hex value.",
            "color_picker",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("default_value", s("")),
            ("enable_opacity", Value::Bool(false)),
            ("custom_palette_source", s("")),
            ("palette_colors", s("")),
            ("show_color_wheel", Value::Bool(true)),
            ("return_format", s("string")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::FormatValue]
    }

    /// `acf_field_color_picker::format_value()`.
    fn format_value(
        &self,
        _cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        if php::at_str(field, "return_format") == "array" {
            Self::string_to_array(&value)
        } else {
            value
        }
    }
}
