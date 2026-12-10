//! includes/fields/class-acf-field-repeater.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::acf_field_functions::{
    acf_delete_field, acf_duplicate_fields, acf_get_fields, acf_update_field,
};
use crate::includes::acf_meta_functions::acf_get_metadata_by_field;
use crate::includes::acf_value_functions::{
    acf_delete_value, acf_format_value, acf_get_value, acf_update_value,
};
use crate::includes::api::api_helpers::acf_extract_var;
use crate::includes::validation::acf_validate_value;
use crate::wp::ScfContext;
use crate::wp::php::{self, Key, PhpArray, Value, s};

pub struct Repeater;

impl Repeater {
    /// `acf_field_repeater::update_row( $row, $i, $field, $post_id )`.
    pub fn update_row<C: ScfContext>(
        cx: &mut C,
        row: &Value,
        i: i64,
        field: &Value,
        post_id: &Value,
    ) -> bool {
        if !php::is_array(row) || php::empty_at(field, "sub_fields") {
            return false;
        }
        let parent_name = php::at_str(field, "name");
        for mut sub in php::values(&php::at(field, "sub_fields")) {
            let sub_name = php::at_str(&sub, "name");
            if sub_name.is_empty() {
                continue;
            }
            let key = php::at_str(&sub, "key");
            let orig_name = php::at_str(&sub, "_name");
            let v = if php::isset(row, &key) {
                php::at(row, &key)
            } else if php::isset(row, &orig_name) {
                php::at(row, &orig_name)
            } else {
                continue;
            };
            php::set(
                &mut sub,
                "name",
                s(&format!("{parent_name}_{i}_{sub_name}")),
            );
            acf_update_value(cx, v, post_id, &sub);
        }
        true
    }

    /// `acf_field_repeater::delete_row( $i, $field, $post_id )`.
    pub fn delete_row<C: ScfContext>(cx: &mut C, i: i64, field: &Value, post_id: &Value) -> bool {
        if php::empty_at(field, "sub_fields") {
            return false;
        }
        let parent_name = php::at_str(field, "name");
        for mut sub in php::values(&php::at(field, "sub_fields")) {
            let sub_name = php::at_str(&sub, "name");
            if sub_name.is_empty() {
                continue;
            }
            php::set(
                &mut sub,
                "name",
                s(&format!("{parent_name}_{i}_{sub_name}")),
            );
            acf_delete_value(cx, post_id, &sub);
        }
        true
    }
}

impl<C: ScfContext> AcfField<C> for Repeater {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        let mut info = type_info(
            cx,
            "repeater",
            "Repeater",
            "layout",
            "Provides a solution for repeating content such as slides, team members, and call-to-action tiles, by acting as a parent to a set of subfields which can be repeated again and again.",
            "repeater",
        );
        info.pro = true;
        info
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("sub_fields", php::empty_array()),
            ("min", Value::Int(0)),
            ("max", Value::Int(0)),
            ("rows_per_page", Value::Int(20)),
            ("layout", s("table")),
            ("button_label", s("")),
            ("collapsed", s("")),
        ])
    }

    fn supports(&self) -> Value {
        php::assoc([("bindings", Value::Bool(false))])
    }

    fn methods(&self) -> &'static [Method] {
        &[
            Method::LoadField,
            Method::LoadValue,
            Method::FormatValue,
            Method::ValidateValue,
            Method::UpdateValue,
            Method::DeleteField,
            Method::DeleteValue,
            Method::UpdateField,
            Method::DuplicateField,
            Method::TranslateField,
        ]
    }

    /// `acf_field_repeater::load_field()`.
    fn load_field(&self, cx: &mut C, mut field: Value) -> Value {
        let min = php::at(&field, "min").to_int();
        let max = php::at(&field, "max").to_int();
        php::set(&mut field, "min", Value::Int(min));
        php::set(&mut field, "max", Value::Int(max));
        let key = php::at(&field, "key");
        let sub_fields = acf_get_fields(cx, &field);
        if sub_fields.to_bool() {
            let mut updated = Vec::new();
            for mut sub in php::values(&sub_fields) {
                php::set(&mut sub, "parent_repeater", key.clone());
                updated.push(sub);
            }
            php::set(&mut field, "sub_fields", php::list(updated));
        }
        if php::at(&field, "rows_per_page").to_int() < 1 {
            php::set(&mut field, "rows_per_page", Value::Int(20));
        }
        if php::at_str(&field, "button_label").is_empty() {
            php::set(&mut field, "button_label", s("Add Row"));
        }
        field
    }

    /// `acf_field_repeater::load_value()`.
    fn load_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        if php::empty(&value) || !php::is_numeric(&value) || php::empty_at(field, "sub_fields") {
            return Value::Bool(false);
        }
        let count = value.to_int();
        let parent_name = php::at_str(field, "name");
        let sub_fields = php::values(&php::at(field, "sub_fields"));
        let mut rows = PhpArray::new();
        for i in 0..count {
            let mut row = PhpArray::new();
            for mut sub in sub_fields.clone() {
                let sub_name = php::at_str(&sub, "name");
                if sub_name.is_empty() {
                    continue;
                }
                let sub_key = php::at_str(&sub, "key");
                php::set(
                    &mut sub,
                    "name",
                    s(&format!("{parent_name}_{i}_{sub_name}")),
                );
                let sub_val = acf_get_value(cx, post_id, &sub);
                row.insert(php::key(&sub_key), sub_val);
            }
            rows.insert(Key::Int(i), Value::Array(row));
        }
        Value::Array(rows)
    }

    /// `acf_field_repeater::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        post_id: &Value,
        field: &Value,
        escape_html: bool,
    ) -> Value {
        if php::empty(&value) || !php::is_array(&value) || php::empty_at(field, "sub_fields") {
            return Value::Bool(false);
        }
        let parent_name = php::at_str(field, "name");
        let sub_fields = php::values(&php::at(field, "sub_fields"));
        let mut out_rows = PhpArray::new();
        if let Value::Array(arr) = value {
            for (row_key, mut row_val) in arr.iter().map(|(k, v)| (k.clone(), v.clone())) {
                let row_idx = match &row_key {
                    Key::Int(n) => n.to_string(),
                    Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                };
                for mut sub in sub_fields.clone() {
                    let sub_name = php::at_str(&sub, "name");
                    if sub_name.is_empty() {
                        continue;
                    }
                    let sub_key = php::at_str(&sub, "key");
                    let orig_name = php::at_str(&sub, "_name");
                    let sub_val = acf_extract_var(&mut row_val, &sub_key, Value::Null);
                    php::set(
                        &mut sub,
                        "name",
                        s(&format!("{parent_name}_{row_idx}_{sub_name}")),
                    );
                    let formatted = acf_format_value(cx, sub_val, post_id, &sub, escape_html);
                    php::set(&mut row_val, &orig_name, formatted);
                }
                out_rows.insert(row_key, row_val);
            }
        }
        Value::Array(out_rows)
    }

    /// `acf_field_repeater::update_value()`.
    fn update_value(&self, cx: &mut C, mut value: Value, post_id: &Value, field: &Value) -> Value {
        if php::empty_at(field, "sub_fields") {
            return value;
        }
        if !php::is_array(&value) {
            value = php::empty_array();
        }
        php::unset(&mut value, "acfcloneindex");
        let old_count = acf_get_metadata_by_field(cx, post_id, field, false).to_int();
        let mut new_count: i64 = 0;
        for row in php::values(&value) {
            if !php::is_array(&row) {
                continue;
            }
            Self::update_row(cx, &row, new_count, field, post_id);
            new_count += 1;
        }
        if old_count > new_count {
            for i in new_count..old_count {
                Self::delete_row(cx, i, field, post_id);
            }
        }
        if new_count == 0 {
            s("")
        } else {
            Value::Int(new_count)
        }
    }

    /// `acf_field_repeater::validate_value()`.
    fn validate_value(
        &self,
        cx: &mut C,
        mut valid: Value,
        value: &Value,
        field: &Value,
        input: &Value,
    ) -> Value {
        let mut val = value.clone();
        let count: i64 = if php::is_array(&val) {
            php::unset(&mut val, "acfcloneindex");
            php::as_array(&val).len() as i64
        } else {
            0
        };
        if !php::empty_at(field, "required") && count == 0 {
            valid = Value::Bool(false);
        }
        let min = php::at(field, "min").to_int();
        if min > 0 && count < min {
            return s(&format!("Minimum rows not reached ({min} rows)"));
        }
        if count > 0 && !php::empty_at(field, "sub_fields") {
            let input_str = php::str_of(input);
            let subs = php::values(&php::at(field, "sub_fields"));
            if let Value::Array(rows) = &val {
                for (rk, row) in rows.iter() {
                    let ri = match rk {
                        Key::Int(n) => n.to_string(),
                        Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    };
                    for sub in &subs {
                        let k = php::at_str(sub, "key");
                        if !php::isset(row, &k) {
                            continue;
                        }
                        acf_validate_value(
                            cx,
                            &php::at(row, &k),
                            sub,
                            &s(&format!("{input_str}[{ri}][{k}]")),
                        );
                    }
                }
            }
        }
        valid
    }

    /// `acf_field_repeater::delete_value()`.
    fn delete_value(&self, cx: &mut C, post_id: &Value, _key: &Value, field: &Value) {
        let old_count = acf_get_metadata_by_field(cx, post_id, field, false).to_int();
        for i in 0..old_count {
            Self::delete_row(cx, i, field, post_id);
        }
    }

    /// `acf_field_repeater::update_field()`.
    fn update_field(&self, _cx: &mut C, mut field: Value) -> Value {
        php::unset(&mut field, "sub_fields");
        field
    }

    /// `acf_field_repeater::delete_field()`.
    fn delete_field(&self, cx: &mut C, field: &Value) {
        for sub in php::values(&php::at(field, "sub_fields")) {
            acf_delete_field(cx, &php::at(&sub, "ID"));
        }
    }

    /// `acf_field_repeater::duplicate_field()`.
    fn duplicate_field(&self, cx: &mut C, mut field: Value) -> Value {
        let sub_fields = acf_extract_var(&mut field, "sub_fields", php::empty_array());
        let field = acf_update_field(cx, field, &[]);
        acf_duplicate_fields(cx, &sub_fields, php::at(&field, "ID").to_int());
        field
    }

    /// `acf_field_repeater::translate_field()`.
    fn translate_field(&self, _cx: &mut C, field: Value) -> Value {
        field
    }
}
