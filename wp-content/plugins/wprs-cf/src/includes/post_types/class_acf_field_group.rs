//! includes/post-types/class-acf-field-group.php: `ACF_Field_Group`.

use std::sync::Arc;

use super::super::acf_field_functions::{
    acf_delete_field, acf_get_fields, acf_prepare_fields_for_import, acf_trash_field,
    acf_untrash_field, acf_update_field,
};
use super::super::acf_field_group_functions::acf_get_field_group_visibility;
use super::super::class_acf_internal_post_type::{self as base, PostTypeDef};
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, post};

fn settings() -> PhpArray {
    php::as_array(&php::assoc([
        ("ID", Value::Int(0)),
        ("key", s("")),
        ("title", s("")),
        ("fields", php::empty_array()),
        ("location", php::empty_array()),
        ("menu_order", Value::Int(0)),
        ("position", s("normal")),
        ("style", s("default")),
        ("label_placement", s("top")),
        ("instruction_placement", s("label")),
        ("hide_on_screen", php::empty_array()),
        ("active", Value::Bool(true)),
        ("description", s("")),
        ("show_in_rest", Value::Bool(false)),
        ("display_title", s("")),
        ("enable_acf_abilities", Value::Bool(true)),
        ("ai_description", s("")),
    ]))
}

pub static DEF: PostTypeDef = PostTypeDef {
    post_type: "acf-field-group",
    post_key_prefix: "group_",
    cache_key: "acf_get_field_group_post:key:",
    cache_key_plural: "acf_get_field_group_posts",
    hook_name: "field_group",
    hook_name_plural: "field_groups",
    store: "field-groups",
    settings,
};

/// `__construct()`.
pub fn construct<C: ScfContext>(cx: &mut C) {
    base::construct(cx, &DEF);
    let cb = wprs_hooks::Callback {
        function: Arc::new(|_cx: &mut C, args: &[Value]| {
            pre_update_field_group(args.first().cloned().unwrap_or(Value::Null))
        }),
        accepted_args: 1,
    };
    cx.hooks().add(
        "acf/pre_update_field_group",
        "ACF_Field_Group::pre_update_field_group",
        1,
        cb,
    );
}

/// `filter_posts( $posts, $args )`.
pub fn filter_posts<C: ScfContext>(
    cx: &mut C,
    _def: &PostTypeDef,
    posts: &Value,
    args: &Value,
) -> Value {
    if !php::empty_at(args, "ignore_location_rules") {
        return base::base_filter_posts(posts, args);
    }
    let mut out = PhpArray::new();
    for p in php::values(posts) {
        if acf_get_field_group_visibility(cx, &p, args) {
            php::push(&mut out, p);
        }
    }
    Value::Array(out)
}

/// `pre_update_field_group( $field_group )`.
pub fn pre_update_field_group(mut group: Value) -> Value {
    let location = php::at(&group, "location");
    if location.to_bool() {
        let l = php::array_values(&php::array_filter(&location));
        let l = php::array_map(&l, php::array_filter);
        let l = php::array_map(&l, php::array_values);
        php::set(&mut group, "location", l);
    }
    group
}

/// The field loop `delete_post()` runs before deleting the group.
pub fn delete_fields<C: ScfContext>(cx: &mut C, group: &Value) {
    for field in php::values(&acf_get_fields(cx, group)) {
        acf_delete_field(cx, &php::at(&field, "ID"));
    }
}

/// The field loop `trash_post()` runs.
pub fn trash_fields<C: ScfContext>(cx: &mut C, group: &Value) {
    for field in php::values(&acf_get_fields(cx, group)) {
        acf_trash_field(cx, &php::at(&field, "ID"));
    }
}

/// The field loop `untrash_post()` runs.
pub fn untrash_fields<C: ScfContext>(cx: &mut C, group: &Value) {
    for field in php::values(&acf_get_fields(cx, group)) {
        acf_untrash_field(cx, &php::at(&field, "ID"));
    }
}

/// The field half of `import_post()`, between preparing and `update_post()`.
pub fn import_fields<C: ScfContext>(cx: &mut C, def: &PostTypeDef, mut group: Value) -> Value {
    let fields = acf_prepare_fields_for_import(cx, &php::at(&group, "fields"));
    let mut ids = PhpArray::new();
    if php::at(&group, "ID").to_bool() {
        let db_fields = acf_get_fields(cx, &group);
        let db_fields = acf_prepare_fields_for_import(cx, &db_fields);
        let keys: Vec<Value> = php::values(&fields)
            .iter()
            .map(|f| php::at(f, "key"))
            .collect();
        for field in php::values(&db_fields) {
            let key = php::at(&field, "key");
            ids.insert(
                super::super::class_acf_data::key_of(&key),
                php::at(&field, "ID"),
            );
            if !keys.iter().any(|k| php::identical(k, &key)) {
                acf_delete_field(cx, &php::at(&field, "ID"));
            }
        }
    }
    if !php::at(&group, "ID").to_bool() {
        let key = php::at_str(&group, "key");
        let id = post::wp_insert_post(
            cx,
            &php::assoc([("post_title", s(&key)), ("post_type", s(def.post_type))]),
        );
        php::set(&mut group, "ID", Value::Int(id));
    }
    let gkey = super::super::class_acf_data::key_of(&php::at(&group, "key"));
    ids.insert(gkey, php::at(&group, "ID"));
    for mut field in php::values(&fields) {
        let fk = super::super::class_acf_data::key_of(&php::at(&field, "key"));
        if let Some(id) = ids.get(&fk)
            && !matches!(id, Value::Null)
        {
            php::set(&mut field, "ID", id.clone());
        }
        let pk = super::super::class_acf_data::key_of(&php::at(&field, "parent"));
        if let Some(id) = ids.get(&pk)
            && !matches!(id, Value::Null)
        {
            php::set(&mut field, "parent", id.clone());
        }
        let field = acf_update_field(cx, field, &[]);
        let fk = super::super::class_acf_data::key_of(&php::at(&field, "key"));
        ids.insert(fk, php::at(&field, "ID"));
    }
    group
}
