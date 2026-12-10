//! includes/local-fields.php: field groups and fields registered in code or
//! loaded from JSON (`acf_add_local_field_group` and friends).

use std::sync::Arc;

use super::acf_field_functions::acf_prepare_fields_for_import;
use super::acf_helper_functions::{
    acf_disable_filter, acf_enable_filter, acf_is_filter_enabled, acf_slugify,
};
use super::acf_internal_post_type_functions as ipt;
use super::acf_utility_functions::store;
use super::api::api_helpers::{acf_extract_var, acf_get_setting};
use super::class_acf_data::AcfData;
use crate::wp::ScfContext;
use crate::wp::php::{self, PhpArray, Value, s};

/// The stores and hooks local-fields.php sets up at load.
pub fn register<C: ScfContext>(cx: &mut C) {
    for name in [
        "local-fields",
        "local-groups",
        "local-empty",
        "local-post-types",
        "local-taxonomies",
        "local-ui-options-pages",
    ] {
        super::acf_utility_functions::acf_register_store(cx, name);
    }
    acf_enable_filter(cx, "local");
    for hook in [
        "acf/load_field_groups",
        "acf/load_post_types",
        "acf/load_taxonomies",
        "acf/load_ui_options_pages",
    ] {
        let cb = wprs_hooks::Callback {
            function: Arc::new(|cx: &mut C, args: &[Value]| {
                let posts = args.first().cloned().unwrap_or(Value::Null);
                let post_type = args
                    .get(1)
                    .map(php::str_of)
                    .unwrap_or_else(|| "acf-field-group".into());
                apply_get_local_internal_posts(cx, posts, &post_type)
            }),
            accepted_args: 2,
        };
        cx.hooks()
            .add(hook, "_acf_apply_get_local_internal_posts", 20, cb);
    }
    let cb = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, args: &[Value]| {
            let id = args.get(1).cloned().unwrap_or(Value::Null);
            Value::Bool(acf_is_local_field_key(cx, &id))
        }),
        accepted_args: 2,
    };
    cx.hooks()
        .add("acf/is_field_key", "_acf_apply_is_local_field_key", 20, cb);
    for hook in [
        "acf/is_field_group_key",
        "acf/is_post_type_key",
        "acf/is_taxonomy_key",
    ] {
        let cb = wprs_hooks::Callback {
            function: Arc::new(|cx: &mut C, args: &[Value]| {
                let id = args.get(1).cloned().unwrap_or(Value::Null);
                let post_type = args
                    .get(2)
                    .map(php::str_of)
                    .unwrap_or_else(|| "acf-field-group".into());
                Value::Bool(acf_is_local_internal_post_type_key(cx, &id, &post_type))
            }),
            accepted_args: 3,
        };
        cx.hooks()
            .add(hook, "_acf_apply_is_local_internal_post_type_key", 20, cb);
    }
    let cb = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, _args: &[Value]| {
            let fields = acf_get_local_fields(cx, &Value::String(Vec::new()));
            if fields.to_bool() {
                acf_add_local_fields(cx, &fields);
            }
            Value::Null
        }),
        accepted_args: 1,
    };
    cx.hooks()
        .add("acf/include_fields", "_acf_do_prepare_local_fields", 0, cb);
}

/// `acf_enable_local()`.
pub fn acf_enable_local<C: ScfContext>(cx: &mut C) {
    acf_enable_filter(cx, "local");
}

/// `acf_disable_local()`.
pub fn acf_disable_local<C: ScfContext>(cx: &mut C) {
    acf_disable_filter(cx, "local");
}

/// `acf_is_local_enabled()`.
pub fn acf_is_local_enabled<C: ScfContext>(cx: &mut C) -> bool {
    acf_is_filter_enabled(cx, "local") && acf_get_setting(cx, "local", Value::Null).to_bool()
}

/// The store name `acf_get_local_store( $name, $post_type )` resolves to.
fn local_store_name<C: ScfContext>(cx: &mut C, name: &str, post_type: &str) -> String {
    let name = match post_type {
        "acf-post-type" => "post-types",
        "acf-taxonomy" => "taxonomies",
        "acf-field-group" => "groups",
        "acf-field" => "fields",
        "acf-ui-options-page" => "ui-options-pages",
        _ => name,
    };
    if acf_is_local_enabled(cx) && !name.is_empty() {
        format!("local-{name}")
    } else {
        "local-empty".into()
    }
}

/// `acf_get_local_store( $name, $post_type )`.
pub fn acf_get_local_store<'a, C: ScfContext>(
    cx: &'a mut C,
    name: &str,
    post_type: &str,
) -> &'a mut AcfData {
    let resolved = local_store_name(cx, name, post_type);
    store(cx, &resolved)
}

/// `acf_reset_local()`.
pub fn acf_reset_local<C: ScfContext>(cx: &mut C) {
    for name in ["fields", "groups", "post-types", "taxonomies"] {
        acf_get_local_store(cx, name, "").reset();
    }
}

/// `acf_get_local_field_groups()`.
pub fn acf_get_local_field_groups<C: ScfContext>(cx: &mut C) -> Value {
    acf_get_local_store(cx, "groups", "").all()
}

/// `acf_get_local_internal_posts( $post_type )`.
pub fn acf_get_local_internal_posts<C: ScfContext>(cx: &mut C, post_type: &str) -> Value {
    acf_get_local_store(cx, "", post_type).all()
}

/// `acf_have_local_field_groups()`.
pub fn acf_have_local_field_groups<C: ScfContext>(cx: &mut C) -> bool {
    acf_get_local_store(cx, "groups", "").count() > 0
}

/// `acf_count_local_field_groups()`.
pub fn acf_count_local_field_groups<C: ScfContext>(cx: &mut C) -> usize {
    acf_get_local_store(cx, "groups", "").count()
}

/// `acf_add_local_field_group( $field_group )`.
pub fn acf_add_local_field_group<C: ScfContext>(cx: &mut C, group: &Value) -> bool {
    let defaults = php::as_array(&php::assoc([
        ("key", s("")),
        ("title", s("")),
        ("fields", php::empty_array()),
        ("local", s("php")),
    ]));
    let mut group = php::wp_parse_args(group, &defaults);
    if !php::at(&group, "key").to_bool() {
        let title = php::at_str(&group, "title");
        let mut key = format!("group_{}", acf_slugify(cx, &title, "_"));
        if key == "group_" {
            key = format!("group_{}", wprs_php::functions::md5_hex(title.as_bytes()));
        }
        php::set(&mut group, "key", s(&key));
    }
    let key = php::at(&group, "key");
    if acf_is_local_field_group(cx, &key) {
        return false;
    }
    let mut group = ipt::acf_prepare_internal_post_type_for_import(cx, group, "acf-field-group");
    let fields = acf_extract_var(&mut group, "fields", Value::Null);
    let key = php::at(&group, "key");
    acf_get_local_store(cx, "groups", "").set(&key, group);
    if fields.to_bool() {
        acf_add_local_fields(cx, &fields);
    }
    true
}

/// `acf_add_local_internal_post_type( $post, $post_type )`.
pub fn acf_add_local_internal_post_type<C: ScfContext>(
    cx: &mut C,
    post: &Value,
    post_type: &str,
) -> bool {
    let defaults = php::as_array(&php::assoc([
        ("key", s("")),
        ("title", s("")),
        ("local", s("json")),
    ]));
    let post = php::wp_parse_args(post, &defaults);
    let key = php::at(&post, "key");
    if acf_is_local_internal_post_type(cx, &key, post_type) {
        return false;
    }
    let post = ipt::acf_prepare_internal_post_type_for_import(cx, post, post_type);
    let key = php::at(&post, "key");
    acf_get_local_store(cx, "", post_type).set(&key, post);
    true
}

/// `acf_remove_local_field_group( $key )`.
pub fn acf_remove_local_field_group<C: ScfContext>(cx: &mut C, key: &Value) {
    acf_remove_local_internal_post_type(cx, key, "acf-field-group");
}

/// `acf_remove_local_internal_post_type( $key, $post_type )`.
pub fn acf_remove_local_internal_post_type<C: ScfContext>(
    cx: &mut C,
    key: &Value,
    post_type: &str,
) {
    acf_get_local_store(cx, "", post_type).remove(key);
}

/// `acf_is_local_field_group( $key )`.
pub fn acf_is_local_field_group<C: ScfContext>(cx: &mut C, key: &Value) -> bool {
    acf_get_local_store(cx, "groups", "").has(key)
}

/// `acf_is_local_internal_post_type( $key, $post_type )`.
pub fn acf_is_local_internal_post_type<C: ScfContext>(
    cx: &mut C,
    key: &Value,
    post_type: &str,
) -> bool {
    acf_get_local_store(cx, "", post_type).has(key)
}

/// `acf_is_local_field_group_key( $key )`.
pub fn acf_is_local_field_group_key<C: ScfContext>(cx: &mut C, key: &Value) -> bool {
    acf_is_local_internal_post_type_key(cx, key, "acf-field-group")
}

/// `acf_is_local_internal_post_type_key( $key, $post_type )`.
pub fn acf_is_local_internal_post_type_key<C: ScfContext>(
    cx: &mut C,
    key: &Value,
    post_type: &str,
) -> bool {
    acf_get_local_store(cx, "", post_type).is(key)
}

/// `acf_get_local_field_group( $key )`.
pub fn acf_get_local_field_group<C: ScfContext>(cx: &mut C, key: &Value) -> Value {
    acf_get_local_store(cx, "groups", "").get(key)
}

/// `acf_get_local_internal_post_type( $key, $post_type )`.
pub fn acf_get_local_internal_post_type<C: ScfContext>(
    cx: &mut C,
    key: &Value,
    post_type: &str,
) -> Value {
    acf_get_local_store(cx, "", post_type).get(key)
}

/// `acf_add_local_fields( $fields )`.
pub fn acf_add_local_fields<C: ScfContext>(cx: &mut C, fields: &Value) {
    let fields = acf_prepare_fields_for_import(cx, fields);
    for field in php::values(&fields) {
        acf_add_local_field(cx, &field, true);
    }
}

/// `acf_get_local_fields( $parent )`.
pub fn acf_get_local_fields<C: ScfContext>(cx: &mut C, parent: &Value) -> Value {
    if parent.to_bool() {
        let mut args = PhpArray::new();
        args.insert(php::key("parent"), parent.clone());
        Value::Array(acf_get_local_store(cx, "fields", "").query(&args, "AND"))
    } else {
        acf_get_local_store(cx, "fields", "").all()
    }
}

/// `acf_have_local_fields( $parent )`.
pub fn acf_have_local_fields<C: ScfContext>(cx: &mut C, parent: &Value) -> bool {
    acf_get_local_fields(cx, parent).to_bool()
}

/// `acf_count_local_fields( $parent )`.
pub fn acf_count_local_fields<C: ScfContext>(cx: &mut C, parent: &Value) -> usize {
    php::count(&acf_get_local_fields(cx, parent))
}

/// `acf_add_local_field( $field, $prepared )`.
pub fn acf_add_local_field<C: ScfContext>(cx: &mut C, field: &Value, prepared: bool) {
    let defaults = php::as_array(&php::assoc([
        ("key", s("")),
        ("name", s("")),
        ("type", s("")),
        ("parent", s("")),
    ]));
    let mut field = php::wp_parse_args(field, &defaults);
    if !php::at(&field, "key").to_bool() {
        let key = format!("field_{}", php::at_str(&field, "name"));
        php::set(&mut field, "key", s(&key));
    }
    if !prepared {
        acf_add_local_fields(cx, &php::list([field]));
        return;
    }
    let mut key = php::at(&field, "key");
    let name = php::at(&field, "name");
    let st = acf_get_local_store(cx, "fields", "");
    if st.is(&key) {
        let old_key = generate_local_key(&st.get(&key));
        let new_key = generate_local_key(&field);
        if old_key != new_key {
            key = s(&new_key);
        }
    }
    st.set(&key, field);
    st.alias(&key, &[name]);
}

/// `_acf_generate_local_key( $field )`.
fn generate_local_key(field: &Value) -> String {
    format!(
        "{}:{}",
        php::at_str(field, "key"),
        php::at_str(field, "parent")
    )
}

/// `acf_remove_local_field( $key )`.
pub fn acf_remove_local_field<C: ScfContext>(cx: &mut C, key: &Value) {
    acf_get_local_store(cx, "fields", "").remove(key);
}

/// `acf_is_local_field( $key )`.
pub fn acf_is_local_field<C: ScfContext>(cx: &mut C, key: &Value) -> bool {
    acf_get_local_store(cx, "fields", "").has(key)
}

/// `acf_is_local_field_key( $key )`.
pub fn acf_is_local_field_key<C: ScfContext>(cx: &mut C, key: &Value) -> bool {
    acf_get_local_store(cx, "fields", "").is(key)
}

/// `acf_get_local_field( $key )`.
pub fn acf_get_local_field<C: ScfContext>(cx: &mut C, key: &Value) -> Value {
    acf_get_local_store(cx, "fields", "").get(key)
}

/// `_acf_apply_get_local_internal_posts( $posts, $post_type )`.
fn apply_get_local_internal_posts<C: ScfContext>(
    cx: &mut C,
    posts: Value,
    post_type: &str,
) -> Value {
    let local = acf_get_local_internal_posts(cx, post_type);
    if !local.to_bool() {
        return posts;
    }
    let mut posts = php::as_array(&posts);
    let map: Vec<(php::Key, Value)> = posts
        .iter()
        .map(|(k, p)| (k.clone(), php::at(p, "key")))
        .collect();
    for mut p in php::values(&local) {
        let pk = php::at(&p, "key");
        match map.iter().find(|(_, k)| php::identical(k, &pk)) {
            Some((i, _)) => {
                php::unset(&mut p, "ID");
                let existing = posts.get(i).cloned().unwrap_or(Value::Null);
                let merged = php::array_merge(&php::as_array(&existing), &php::as_array(&p));
                posts.insert(i.clone(), Value::Array(merged));
            }
            None => {
                let full = ipt::acf_get_internal_post_type(cx, &pk, post_type);
                php::push(&mut posts, full);
            }
        }
    }
    // wp_list_sort( $posts, array( 'menu_order' => 'ASC', 'title' => 'ASC' ) ).
    let mut items: Vec<(php::Key, Value)> =
        posts.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    items.sort_by(|(_, a), (_, b)| {
        let ma = php::at(a, "menu_order");
        let mb = php::at(b, "menu_order");
        let by_order = php_compare(&ma, &mb);
        if by_order != std::cmp::Ordering::Equal {
            return by_order;
        }
        php_compare(&php::at(a, "title"), &php::at(b, "title"))
    });
    // wp_list_sort() preserves keys only with $preserve_keys; the default resets.
    php::list(items.into_iter().map(|(_, v)| v))
}

/// PHP 8 `<=>` for the scalar types wp_list_sort compares.
pub fn php_compare(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Value::String(x), Value::String(y)) if !(php::is_numeric(a) && php::is_numeric(b)) => {
            x.cmp(y)
        }
        _ => {
            let (x, y) = (a.to_float(), b.to_float());
            x.partial_cmp(&y).unwrap_or(Ordering::Equal)
        }
    }
}
