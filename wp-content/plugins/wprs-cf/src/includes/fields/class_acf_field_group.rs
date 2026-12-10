//! includes/fields/class-acf-field-group.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::acf_field_functions::{
    acf_delete_field, acf_duplicate_fields, acf_get_fields, acf_update_field,
};
use crate::includes::acf_value_functions::{
    acf_delete_value, acf_format_value, acf_get_value, acf_update_value,
};
use crate::includes::api::api_helpers::acf_extract_var;
use crate::includes::validation::acf_validate_value;
use crate::wp::ScfContext;
use crate::wp::php::{self, PhpArray, Value, s};

pub struct Group;

impl Group {
    /// `acf_field__group::prepare_field_for_db( $field )`: prefix sub-field names with `<parent>_`.
    fn prepare_field_for_db(mut field: Value) -> Value {
        let prefix = php::at_str(&field, "name");
        if prefix.is_empty() {
            return field;
        }
        let subs = php::values(&php::at(&field, "sub_fields"));
        let mut out = Vec::with_capacity(subs.len());
        for mut sub in subs {
            let sub_name = php::at_str(&sub, "name");
            if !sub_name.is_empty() {
                php::set(&mut sub, "name", s(&format!("{prefix}_{sub_name}")));
            }
            out.push(sub);
        }
        php::set(&mut field, "sub_fields", php::list(out));
        field
    }
}

impl<C: ScfContext> AcfField<C> for Group {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "group",
            "Group",
            "layout",
            "Provides a way to structure fields into groups to better organize the data and the edit screen.",
            "group",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([("sub_fields", php::empty_array()), ("layout", s("block"))])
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
            Method::DuplicateField,
            Method::DeleteValue,
            Method::DeleteField,
        ]
    }

    /// `acf_field__group::load_field()`.
    fn load_field(&self, cx: &mut C, mut field: Value) -> Value {
        let sub_fields = acf_get_fields(cx, &field);
        if sub_fields.to_bool() {
            php::set(&mut field, "sub_fields", sub_fields);
        }
        field
    }

    /// `acf_field__group::load_value()`.
    fn load_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        if php::empty_at(field, "sub_fields") {
            return value;
        }
        let field = Self::prepare_field_for_db(field.clone());
        let mut out = PhpArray::new();
        for sub in php::values(&php::at(&field, "sub_fields")) {
            let key = php::at_str(&sub, "key");
            let v = acf_get_value(cx, post_id, &sub);
            out.insert(php::key(&key), v);
        }
        Value::Array(out)
    }

    /// `acf_field__group::format_value()`.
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
        let field = Self::prepare_field_for_db(field.clone());
        for sub in php::values(&php::at(&field, "sub_fields")) {
            let key = php::at_str(&sub, "key");
            let name = php::at_str(&sub, "_name");
            let sub_val = acf_extract_var(&mut value, &key, Value::Null);
            let formatted = acf_format_value(cx, sub_val, post_id, &sub, escape_html);
            php::set(&mut value, &name, formatted);
        }
        value
    }

    /// `acf_field__group::update_value()`.
    fn update_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        if !php::is_array(&value) || php::empty_at(field, "sub_fields") {
            return Value::Null;
        }
        let field = Self::prepare_field_for_db(field.clone());
        for sub in php::values(&php::at(&field, "sub_fields")) {
            let key = php::at_str(&sub, "key");
            let name = php::at_str(&sub, "_name");
            let v = if php::isset(&value, &key) {
                php::at(&value, &key)
            } else if php::isset(&value, &name) {
                php::at(&value, &name)
            } else {
                continue;
            };
            acf_update_value(cx, v, post_id, &sub);
        }
        s("")
    }

    /// `acf_field__group::validate_value()`.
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
            let sub_input = s(&format!("{input_str}[{k}]"));
            acf_validate_value(cx, &php::at(value, &k), &sub, &sub_input);
        }
        valid
    }

    /// `acf_field__group::delete_value()`.
    fn delete_value(&self, cx: &mut C, post_id: &Value, _key: &Value, field: &Value) {
        if php::empty_at(field, "sub_fields") {
            return;
        }
        let field = Self::prepare_field_for_db(field.clone());
        for sub in php::values(&php::at(&field, "sub_fields")) {
            acf_delete_value(cx, post_id, &sub);
        }
    }

    /// `acf_field__group::delete_field()`.
    fn delete_field(&self, cx: &mut C, field: &Value) {
        for sub in php::values(&php::at(field, "sub_fields")) {
            acf_delete_field(cx, &php::at(&sub, "ID"));
        }
    }

    /// `acf_field__group::duplicate_field()`.
    fn duplicate_field(&self, cx: &mut C, mut field: Value) -> Value {
        let sub_fields = acf_extract_var(&mut field, "sub_fields", php::empty_array());
        let field = acf_update_field(cx, field, &[]);
        acf_duplicate_fields(cx, &sub_fields, php::at(&field, "ID").to_int());
        field
    }
}
