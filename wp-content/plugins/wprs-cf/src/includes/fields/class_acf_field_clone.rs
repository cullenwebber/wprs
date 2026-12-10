//! includes/fields/class-acf-field-clone.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::acf_field_functions::{acf_get_field, acf_get_fields};
use crate::includes::acf_field_group_functions::acf_is_field_group_key;
use crate::includes::acf_value_functions::{acf_format_value, acf_get_value, acf_update_value};
use crate::includes::api::api_helpers::{acf_extract_var, acf_get_array};
use crate::includes::validation::acf_validate_value;
use crate::wp::ScfContext;
use crate::wp::php::{self, PhpArray, Value, s};

pub struct CloneField;

impl CloneField {
    fn get_cloned_fields<C: ScfContext>(cx: &mut C, field: &Value) -> Value {
        if php::empty_at(field, "clone") {
            return php::empty_array();
        }
        let clones = acf_get_array(&php::at(field, "clone"), "");
        let parent_key = php::at_str(field, "key");
        let parent_name = php::at_str(field, "name");
        let prefix_name = !php::empty_at(field, "prefix_name");
        let mut out = Vec::new();
        for selector in php::values(&clones) {
            if acf_is_field_group_key(cx, &selector) {
                for f in php::values(&acf_get_fields(cx, &selector)) {
                    out.push(Self::clone_sub(f, &parent_key, &parent_name, prefix_name));
                }
            } else {
                let f = acf_get_field(cx, &selector);
                if f.to_bool() {
                    out.push(Self::clone_sub(f, &parent_key, &parent_name, prefix_name));
                }
            }
        }
        php::list(out)
    }

    fn clone_sub(mut f: Value, parent_key: &str, parent_name: &str, prefix_name: bool) -> Value {
        let orig_key = php::at_str(&f, "key");
        let orig_name = php::at_str(&f, "name");
        php::set(&mut f, "__key", s(&orig_key));
        php::set(&mut f, "__name", s(&orig_name));
        php::set(&mut f, "key", s(&format!("{parent_key}_{orig_key}")));
        if prefix_name && !parent_name.is_empty() && !orig_name.is_empty() {
            php::set(&mut f, "name", s(&format!("{parent_name}_{orig_name}")));
        }
        f
    }
}

impl<C: ScfContext> AcfField<C> for CloneField {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        let mut info = type_info(
            cx,
            "clone",
            "Clone",
            "layout",
            "Allows you to select and display existing fields. It does not duplicate any fields in the database, but loads and displays the selected fields at run-time. The Clone field can either replace itself with the selected fields or display the selected fields as a group of subfields.",
            "clone",
        );
        info.pro = true;
        info
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("clone", s("")),
            ("prefix_label", Value::Int(0)),
            ("prefix_name", Value::Int(0)),
            ("display", s("seamless")),
            ("layout", s("block")),
        ])
    }

    fn supports(&self) -> Value {
        php::assoc([("bindings", Value::Bool(false))])
    }

    fn have_rows(&self) -> &'static str {
        "single"
    }

    fn methods(&self) -> &'static [Method] {
        &[
            Method::LoadField,
            Method::LoadValue,
            Method::FormatValue,
            Method::UpdateValue,
            Method::ValidateValue,
        ]
    }

    /// `acf_field_clone::load_field()`.
    fn load_field(&self, cx: &mut C, mut field: Value) -> Value {
        let subs = Self::get_cloned_fields(cx, &field);
        php::set(&mut field, "sub_fields", subs);
        field
    }

    /// `acf_field_clone::load_value()`.
    fn load_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        if php::empty_at(field, "sub_fields") {
            return value;
        }
        let mut out = PhpArray::new();
        for sub in php::values(&php::at(field, "sub_fields")) {
            let k = php::at_str(&sub, "key");
            out.insert(php::key(&k), acf_get_value(cx, post_id, &sub));
        }
        Value::Array(out)
    }

    /// `acf_field_clone::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        mut value: Value,
        post_id: &Value,
        field: &Value,
        escape_html: bool,
    ) -> Value {
        if php::empty(&value) {
            return Value::Bool(false);
        }
        for sub in php::values(&php::at(field, "sub_fields")) {
            let k = php::at_str(&sub, "key");
            let orig = php::at_str(&sub, "__name");
            let sub_val = acf_extract_var(&mut value, &k, Value::Null);
            let formatted = acf_format_value(cx, sub_val, post_id, &sub, escape_html);
            php::set(&mut value, &orig, formatted);
        }
        value
    }

    /// `acf_field_clone::update_value()`.
    fn update_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        if !php::is_array(&value) || php::empty_at(field, "sub_fields") {
            return Value::Null;
        }
        for sub in php::values(&php::at(field, "sub_fields")) {
            let k = php::at_str(&sub, "key");
            let name = php::at_str(&sub, "_name");
            let orig = php::at_str(&sub, "__name");
            let v = if php::isset(&value, &k) {
                php::at(&value, &k)
            } else if php::isset(&value, &name) {
                php::at(&value, &name)
            } else if php::isset(&value, &orig) {
                php::at(&value, &orig)
            } else {
                continue;
            };
            acf_update_value(cx, v, post_id, &sub);
        }
        s("")
    }

    /// `acf_field_clone::validate_value()`.
    fn validate_value(
        &self,
        cx: &mut C,
        valid: Value,
        value: &Value,
        field: &Value,
        input: &Value,
    ) -> Value {
        if php::empty(value) || php::empty_at(field, "sub_fields") {
            return valid;
        }
        let input_str = php::str_of(input);
        for sub in php::values(&php::at(field, "sub_fields")) {
            let k = php::at_str(&sub, "key");
            if !php::isset(value, &k) {
                continue;
            }
            acf_validate_value(
                cx,
                &php::at(value, &k),
                &sub,
                &s(&format!("{input_str}[{k}]")),
            );
        }
        valid
    }
}
