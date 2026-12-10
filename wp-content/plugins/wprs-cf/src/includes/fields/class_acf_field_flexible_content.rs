//! includes/fields/class-acf-field-flexible-content.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::acf_field_functions::{
    acf_delete_field, acf_duplicate_fields, acf_get_fields, acf_update_field,
};
use crate::includes::acf_meta_functions::acf_get_metadata_by_field;
use crate::includes::acf_value_functions::{
    acf_delete_value, acf_format_value, acf_get_value, acf_update_value,
};
use crate::includes::api::api_helpers::{acf_extract_var, acf_get_array};
use crate::includes::validation::acf_validate_value;
use crate::wp::ScfContext;
use crate::wp::php::{self, Key, PhpArray, Value, s};

pub struct FlexibleContent;

impl FlexibleContent {
    fn get_valid_layout(layout: &Value) -> Value {
        let defaults = php::as_array(&php::assoc([
            ("key", s("")),
            ("name", s("")),
            ("label", s("")),
            ("display", s("block")),
            ("sub_fields", php::empty_array()),
            ("min", s("")),
            ("max", s("")),
        ]));
        php::wp_parse_args(layout, &defaults)
    }

    fn layout_sub_fields(field: &Value, layout_name: &str) -> Vec<Value> {
        for layout in php::values(&php::at(field, "layouts")) {
            if php::at_str(&layout, "name") == layout_name {
                return php::values(&php::at(&layout, "sub_fields"));
            }
        }
        Vec::new()
    }

    /// `acf_field_flexible_content::update_row()`.
    pub fn update_row<C: ScfContext>(
        cx: &mut C,
        row: &Value,
        i: i64,
        field: &Value,
        post_id: &Value,
    ) -> bool {
        let layout_name = php::at_str(row, "acf_fc_layout");
        let subs = Self::layout_sub_fields(field, &layout_name);
        let parent_name = php::at_str(field, "name");
        for mut sub in subs {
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

    /// `acf_field_flexible_content::delete_row()`.
    pub fn delete_row<C: ScfContext>(
        cx: &mut C,
        i: i64,
        layout_name: &str,
        field: &Value,
        post_id: &Value,
    ) -> bool {
        let subs = Self::layout_sub_fields(field, layout_name);
        let parent_name = php::at_str(field, "name");
        for mut sub in subs {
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

impl<C: ScfContext> AcfField<C> for FlexibleContent {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        let mut info = type_info(
            cx,
            "flexible_content",
            "Flexible Content",
            "layout",
            "Allows you to define, create and manage content with total control by creating layouts that contain subfields that content editors can choose from. We do not recommend using this field in ACF Blocks.",
            "flexible_content",
        );
        info.pro = true;
        info
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("layouts", php::empty_array()),
            ("min", s("")),
            ("max", s("")),
            ("button_label", s("Add Row")),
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
            Method::DeleteValue,
            Method::UpdateField,
            Method::DeleteField,
            Method::DuplicateField,
            Method::TranslateField,
        ]
    }

    /// `acf_field_flexible_content::load_field()`.
    fn load_field(&self, cx: &mut C, mut field: Value) -> Value {
        if php::empty_at(&field, "layouts") {
            return field;
        }
        let mut sub_fields = php::values(&acf_get_fields(cx, &field));
        let mut out_layouts = PhpArray::new();
        if let Value::Array(layouts_arr) = php::at(&field, "layouts") {
            for (k, raw_layout) in layouts_arr.iter() {
                let mut layout = Self::get_valid_layout(raw_layout);
                let lkey = php::at_str(&layout, "key");
                let mut matched = php::values(&php::at(&layout, "sub_fields"));
                let mut remaining = Vec::new();
                for mut sf in sub_fields {
                    let pl = php::at_str(&sf, "parent_layout");
                    if pl.is_empty() || pl == lkey {
                        if pl.is_empty() {
                            php::set(&mut sf, "parent_layout", s(&lkey));
                        }
                        matched.push(sf);
                    } else {
                        remaining.push(sf);
                    }
                }
                sub_fields = remaining;
                php::set(&mut layout, "sub_fields", php::list(matched));
                out_layouts.insert(k.clone(), layout);
            }
        }
        php::set(&mut field, "layouts", Value::Array(out_layouts));
        field
    }

    /// `acf_field_flexible_content::load_value()`.
    fn load_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        if php::empty(&value) || php::empty_at(field, "layouts") {
            return value;
        }
        let arr = acf_get_array(&value, "");
        let parent_name = php::at_str(field, "name");
        let mut rows = PhpArray::new();
        if let Value::Array(a) = arr {
            for (k, lval) in a.iter() {
                let Key::Int(i) = *k else {
                    continue;
                };
                if i < 0 {
                    continue;
                }
                let lname = php::str_of(lval);
                let mut row = PhpArray::new();
                row.insert(php::key("acf_fc_layout"), s(&lname));
                for mut sub in Self::layout_sub_fields(field, &lname) {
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
                    let v = acf_get_value(cx, post_id, &sub);
                    row.insert(php::key(&sub_key), v);
                }
                rows.insert(Key::Int(i), Value::Array(row));
            }
        }
        Value::Array(rows)
    }

    /// `acf_field_flexible_content::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        post_id: &Value,
        field: &Value,
        escape_html: bool,
    ) -> Value {
        if php::empty(&value) || php::empty_at(field, "layouts") {
            return Value::Bool(false);
        }
        let parent_name = php::at_str(field, "name");
        let mut out_rows = PhpArray::new();
        if let Value::Array(rows) = value {
            for (rk, mut row) in rows.iter().map(|(k, v)| (k.clone(), v.clone())) {
                let ri = match &rk {
                    Key::Int(n) => n.to_string(),
                    Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                };
                let lname = php::at_str(&row, "acf_fc_layout");
                for mut sub in Self::layout_sub_fields(field, &lname) {
                    let sub_name = php::at_str(&sub, "name");
                    if sub_name.is_empty() {
                        continue;
                    }
                    let sub_key = php::at_str(&sub, "key");
                    let orig_name = php::at_str(&sub, "_name");
                    let sub_val = acf_extract_var(&mut row, &sub_key, Value::Null);
                    php::set(
                        &mut sub,
                        "name",
                        s(&format!("{parent_name}_{ri}_{sub_name}")),
                    );
                    let formatted = acf_format_value(cx, sub_val, post_id, &sub, escape_html);
                    php::set(&mut row, &orig_name, formatted);
                }
                out_rows.insert(rk, row);
            }
        }
        Value::Array(out_rows)
    }

    /// `acf_field_flexible_content::update_value()`.
    fn update_value(&self, cx: &mut C, mut value: Value, post_id: &Value, field: &Value) -> Value {
        if php::empty_at(field, "layouts") || php::empty_at(field, "name") {
            return value;
        }
        let old_val = acf_get_metadata_by_field(cx, post_id, field, false);
        let old_layouts: Vec<String> = if php::is_array(&old_val) {
            php::values(&old_val).iter().map(php::str_of).collect()
        } else {
            Vec::new()
        };
        php::unset(&mut value, "acfcloneindex");
        let mut order: Vec<Value> = Vec::new();
        let mut i: i64 = 0;
        if php::is_array(&value) {
            for row in php::values(&value) {
                if !php::is_array(&row) || !php::isset(&row, "acf_fc_layout") {
                    continue;
                }
                let lname = php::at_str(&row, "acf_fc_layout");
                if let Some(old_l) = old_layouts.get(i as usize)
                    && old_l != &lname
                {
                    Self::delete_row(cx, i, old_l, field, post_id);
                }
                Self::update_row(cx, &row, i, field, post_id);
                order.push(s(&lname));
                i += 1;
            }
        }
        for (idx, old_l) in old_layouts.iter().enumerate().skip(i as usize) {
            Self::delete_row(cx, idx as i64, old_l, field, post_id);
        }
        let meta_name = format!("{}_layout_meta", php::at_str(field, "name"));
        crate::includes::acf_meta_functions::acf_update_metadata(
            cx,
            post_id,
            &meta_name,
            php::assoc([
                ("disabled", php::empty_array()),
                ("renamed", php::empty_array()),
            ]),
            true,
        );
        if order.is_empty() {
            s("")
        } else {
            php::list(order)
        }
    }

    /// `acf_field_flexible_content::validate_value()`.
    fn validate_value(
        &self,
        cx: &mut C,
        mut valid: Value,
        value: &Value,
        field: &Value,
        input: &Value,
    ) -> Value {
        let mut val = value.clone();
        let count = if php::is_array(&val) {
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
            return s(&format!("This field requires at least {min} blocks"));
        }
        if count > 0
            && let Value::Array(rows) = &val
        {
            let input_str = php::str_of(input);
            for (rk, row) in rows.iter() {
                let ri = match rk {
                    Key::Int(n) => n.to_string(),
                    Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                };
                let lname = php::at_str(row, "acf_fc_layout");
                for sub in Self::layout_sub_fields(field, &lname) {
                    let k = php::at_str(&sub, "key");
                    if !php::isset(row, &k) {
                        continue;
                    }
                    acf_validate_value(
                        cx,
                        &php::at(row, &k),
                        &sub,
                        &s(&format!("{input_str}[{ri}][{k}]")),
                    );
                }
            }
        }
        valid
    }

    /// `acf_field_flexible_content::delete_value()`.
    fn delete_value(&self, cx: &mut C, post_id: &Value, _key: &Value, field: &Value) {
        let old_val = acf_get_metadata_by_field(cx, post_id, field, false);
        if php::is_array(&old_val) {
            for (i, l) in php::values(&old_val).iter().enumerate() {
                Self::delete_row(cx, i as i64, &php::str_of(l), field, post_id);
            }
        }
    }

    /// `acf_field_flexible_content::update_field()`.
    fn update_field(&self, _cx: &mut C, mut field: Value) -> Value {
        if let Value::Array(layouts) = php::at(&field, "layouts") {
            let mut clean = PhpArray::new();
            for (k, mut l) in layouts.iter().map(|(k, v)| (k.clone(), v.clone())) {
                php::unset(&mut l, "sub_fields");
                clean.insert(k, l);
            }
            php::set(&mut field, "layouts", Value::Array(clean));
        }
        field
    }

    /// `acf_field_flexible_content::delete_field()`.
    fn delete_field(&self, cx: &mut C, field: &Value) {
        for layout in php::values(&php::at(field, "layouts")) {
            for sub in php::values(&php::at(&layout, "sub_fields")) {
                acf_delete_field(cx, &php::at(&sub, "ID"));
            }
        }
    }

    /// `acf_field_flexible_content::duplicate_field()`.
    fn duplicate_field(&self, cx: &mut C, mut field: Value) -> Value {
        let mut all_subs = Vec::new();
        if let Value::Array(layouts) = php::at(&field, "layouts") {
            let mut clean = PhpArray::new();
            for (k, mut l) in layouts.iter().map(|(k, v)| (k.clone(), v.clone())) {
                let extra = acf_extract_var(&mut l, "sub_fields", php::empty_array());
                all_subs.extend(php::values(&extra));
                clean.insert(k, l);
            }
            php::set(&mut field, "layouts", Value::Array(clean));
        }
        let field = acf_update_field(cx, field, &[]);
        acf_duplicate_fields(cx, &php::list(all_subs), php::at(&field, "ID").to_int());
        field
    }

    /// `acf_field_flexible_content::translate_field()`.
    fn translate_field(&self, _cx: &mut C, field: Value) -> Value {
        field
    }
}
