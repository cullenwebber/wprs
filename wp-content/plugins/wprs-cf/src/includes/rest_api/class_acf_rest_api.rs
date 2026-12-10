//! includes/rest-api/class-acf-rest-api.php: `ACF_Rest_Api`.

use std::sync::Arc;

use super::acf_rest_api_functions::{acf_format_value_for_rest, scf_rest_format_standard_value};
use crate::includes::acf_field_functions::{acf_get_fields, acf_search_fields};
use crate::includes::acf_field_group_functions::acf_get_field_groups;
use crate::includes::acf_utility_functions::store;
use crate::includes::acf_value_functions::{acf_get_value, acf_update_value};
use crate::includes::api::api_helpers::{acf_extract_var, acf_get_setting};
use crate::includes::fields::acf_get_field_type;
use crate::wp::ScfContext;
use crate::wp::php::{self, PhpArray, Value, s};
use wprs_sdk::{RestPostFieldRegistration, register_rest_post_field};

/// `ACF_Rest_Api::register_field()`: registers `"acf"` on REST post types.
pub fn register<C: ScfContext>(cx: &mut C) {
    if !acf_get_setting(cx, "rest_api_enabled", Value::Bool(true)).to_bool() {
        return;
    }
    register_rest_post_field(
        cx,
        RestPostFieldRegistration {
            field_name: "acf".into(),
            post_types: vec!["post".into(), "page".into(), "attachment".into()],
            get_callback: Arc::new(|cx: &mut C, post_id, post_type| {
                Some(load_fields(cx, post_id, post_type))
            }),
            update_callback: Some(Arc::new(|cx: &mut C, post_id, post_type, incoming| {
                update_fields(cx, post_id, post_type, incoming)
            })),
        },
    );
}

/// `ACF_Rest_Api::get_field_groups_by_id( $object_id, 'post', $object_sub_type, $scope )`.
pub fn get_field_groups_by_id<C: ScfContext>(
    cx: &mut C,
    object_id: i64,
    post_type: &str,
    scope: &[String],
) -> Vec<Value> {
    let args = php::assoc([
        ("post_id", Value::Int(object_id)),
        ("post_type", s(post_type)),
    ]);
    let groups = acf_get_field_groups(cx, &args);
    php::values(&groups)
        .into_iter()
        .filter(|g| {
            if !scope.is_empty() && !scope.iter().any(|k| k == &php::at_str(g, "key")) {
                return false;
            }
            php::at(g, "show_in_rest").to_bool()
        })
        .collect()
}

/// `ACF_Rest_Api::load_fields()` for a post object.
///
/// Returns an empty PHP array (`[]` in JSON) when no `show_in_rest` field groups
/// match, matching PHP SCF's `"acf": []`.
pub fn load_fields<C: ScfContext>(cx: &mut C, post_id: i64, post_type: &str) -> Value {
    if !acf_get_setting(cx, "rest_api_enabled", Value::Bool(true)).to_bool() {
        return php::empty_array();
    }
    let field_groups = get_field_groups_by_id(cx, post_id, post_type, &[]);
    if field_groups.is_empty() {
        return php::empty_array();
    }

    let pid = Value::Int(post_id);
    let format = php::str_of(&acf_get_setting(cx, "rest_api_format", s("light")));
    let mut fields = PhpArray::new();

    for group in field_groups {
        for field in php::values(&acf_get_fields(cx, &group)) {
            let ftype_name = php::at_str(&field, "type");
            let show_in_rest = acf_get_field_type(cx, &ftype_name)
                .map(|t| t.show_in_rest())
                .unwrap_or(true);
            if !show_in_rest {
                continue;
            }
            let name = php::at_str(&field, "name");
            if name.is_empty() {
                continue;
            }
            let value = acf_get_value(cx, &pid, &field);
            let rest_value = acf_format_value_for_rest(cx, value.clone(), &pid, &field, &format);
            let source_formatted = if ftype_name == "oembed" && format != "standard" {
                rest_value.clone()
            } else {
                scf_rest_format_standard_value(cx, value, &pid, &field)
            };
            fields.insert(php::key(&name), rest_value);
            fields.insert(
                php::key(&format!("{name}_source")),
                php::assoc([
                    ("label", php::at(&field, "label")),
                    ("type", s(&ftype_name)),
                    ("formatted_value", source_formatted),
                ]),
            );
        }
    }

    store(cx, "values").reset();
    Value::Array(fields)
}

/// `ACF_Rest_Api::update_fields()` for a post object.
pub fn update_fields<C: ScfContext>(
    cx: &mut C,
    post_id: i64,
    post_type: &str,
    incoming: &Value,
) -> Result<(), String> {
    if !acf_get_setting(cx, "rest_api_enabled", Value::Bool(true)).to_bool() {
        return Ok(());
    }
    if php::empty(incoming) {
        return Ok(());
    }
    let cap = if post_type == "page" {
        "edit_pages"
    } else {
        "edit_posts"
    };
    if !cx.host_current_user_can(cap) {
        return Err("Sorry, you are not allowed to edit custom fields for this post.".into());
    }
    let mut data = incoming.clone();
    let scope_val = acf_extract_var(&mut data, "_acf_field_group_scope", php::empty_array());
    let scope: Vec<String> = php::values(&scope_val).iter().map(php::str_of).collect();
    let key_map = acf_extract_var(&mut data, "_acf_field_key_map", php::empty_array());

    let field_groups = get_field_groups_by_id(cx, post_id, post_type, &scope);
    let mut all_fields = Vec::new();
    for group in field_groups {
        all_fields.extend(php::values(&acf_get_fields(cx, &group)));
    }
    let all_fields_val = php::list(all_fields);
    let pid = Value::Int(post_id);

    if let Value::Array(arr) = data {
        for (k, v) in arr.iter() {
            let mut field_name = match k {
                php::Key::Int(n) => n.to_string(),
                php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            };
            if field_name.starts_with('_') {
                return Err(format!(
                    "Protected meta key `{field_name}` cannot be updated via SCF REST API."
                ));
            }
            if php::isset(&key_map, &field_name) {
                field_name = php::at_str(&key_map, &field_name);
                if field_name.starts_with('_') {
                    return Err(format!(
                        "Protected meta key `{field_name}` cannot be updated via SCF REST API."
                    ));
                }
            }
            let field = acf_search_fields(&s(&field_name), &all_fields_val);
            if field.to_bool() {
                acf_update_value(cx, v.clone(), &pid, &field);
            } else {
                return Err(format!(
                    "Field `{field_name}` is not registered with show_in_rest for this post."
                ));
            }
        }
    }
    Ok(())
}
