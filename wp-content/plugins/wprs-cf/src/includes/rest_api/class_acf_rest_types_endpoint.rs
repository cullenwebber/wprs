//! includes/rest-api/class-acf-rest-types-endpoint.php: `SCF_Rest_Types_Endpoint`.

use std::sync::Arc;

use crate::includes::acf_field_functions::acf_get_fields;
use crate::includes::acf_field_group_functions::acf_get_field_groups;
use crate::includes::acf_internal_post_type_functions::acf_get_internal_post_type_posts;
use crate::includes::api::api_helpers::acf_get_setting;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};
use wprs_sdk::{RestPostFieldRegistration, register_rest_post_field};

/// `SCF_Rest_Types_Endpoint::register_extra_fields()`.
pub fn register<C: ScfContext>(cx: &mut C) {
    if !acf_get_setting(cx, "rest_api_enabled", Value::Bool(true)).to_bool() {
        return;
    }
    register_rest_post_field(
        cx,
        RestPostFieldRegistration {
            field_name: "scf_field_groups".into(),
            post_types: vec!["type".into()],
            get_callback: Arc::new(|cx: &mut C, edit_flag, post_type| {
                // `scf_field_groups` schema context is `['edit']` only.
                if edit_flag == 0 {
                    return None;
                }
                Some(get_scf_fields(cx, post_type))
            }),
            update_callback: None,
        },
    );
    register_rest_post_field(
        cx,
        RestPostFieldRegistration {
            field_name: "scf_post_id".into(),
            post_types: vec!["type".into()],
            get_callback: Arc::new(|cx: &mut C, _edit_flag, post_type| {
                Some(get_scf_post_id(cx, post_type))
            }),
            update_callback: None,
        },
    );
}

/// `SCF_Rest_Types_Endpoint::get_scf_fields( $post_type_object )`.
pub fn get_scf_fields<C: ScfContext>(cx: &mut C, post_type: &str) -> Value {
    let cap = php::str_of(&acf_get_setting(cx, "capability", s("manage_options")));
    if !cx.host_current_user_can(&cap) {
        return php::empty_array();
    }
    let groups = acf_get_field_groups(cx, &php::assoc([("post_type", s(post_type))]));
    let mut out = Vec::new();
    for group in php::values(&groups) {
        if php::empty_at(&group, "show_in_rest") {
            continue;
        }
        let mut group_fields = Vec::new();
        for field in php::values(&acf_get_fields(cx, &group)) {
            group_fields.push(php::assoc([
                ("name", php::at(&field, "name")),
                ("label", php::at(&field, "label")),
                ("type", php::at(&field, "type")),
            ]));
        }
        out.push(php::assoc([
            ("title", php::at(&group, "title")),
            ("fields", php::list(group_fields)),
        ]));
    }
    php::list(out)
}

/// `SCF_Rest_Types_Endpoint::get_scf_post_id( $post_type_object )`.
pub fn get_scf_post_id<C: ScfContext>(cx: &mut C, slug: &str) -> Value {
    let scf_post_types = acf_get_internal_post_type_posts(cx, "acf-post-type", &php::empty_array());
    let cap = php::str_of(&acf_get_setting(cx, "capability", s("manage_options")));
    for pt in php::values(&scf_post_types) {
        if php::at_str(&pt, "post_type") == slug {
            let id = php::at(&pt, "ID").to_int();
            if id <= 0 || !cx.host_current_user_can(&cap) {
                return Value::Null;
            }
            return Value::Int(id);
        }
    }
    Value::Null
}
