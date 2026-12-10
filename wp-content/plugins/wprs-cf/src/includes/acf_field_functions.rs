//! includes/acf-field-functions.php (data paths; the render functions belong
//! to the rendering lane, see docs/scf-plan.md).

use std::sync::Arc;

use super::acf_field_group_functions::acf_get_field_group;
use super::acf_helper_functions::{acf_cache_key, acf_maybe_unserialize};
use super::acf_hook_functions::{acf_add_action_variations, acf_add_filter_variations};
use super::acf_utility_functions::{store, uniqid};
use super::acf_wp_functions::{
    acf_insert_or_update_internal_post, acf_maybe_kses_internal_post_settings,
    acf_should_sanitize_internal_post_settings, acf_skip_internal_post_sanitization,
};
use super::api::api_helpers::{
    acf_append_data, acf_extract_vars, acf_get_data, acf_get_setting, acf_get_sub_array, acf_idify,
    acf_parse_types, acf_translate,
};
use super::local_fields::{
    acf_get_local_field, acf_get_local_fields, acf_have_local_fields, acf_is_local_field,
};
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::post;
use crate::wp::{ScfContext, cache};

/// The stores, variations and filters acf-field-functions.php adds at load.
pub fn register<C: ScfContext>(cx: &mut C) {
    super::acf_utility_functions::acf_register_store(cx, "fields").multisite = true;
    super::acf_utility_functions::acf_register_store(cx, "field-type-schemas");
    acf_add_filter_variations(cx, "acf/load_field", &["type", "name", "key"], 0);
    acf_add_filter_variations(cx, "acf/validate_field", &["type"], 0);
    acf_add_filter_variations(cx, "acf/translate_field", &["type"], 0);
    let cb = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, args: &[Value]| {
            acf_translate_field(cx, args.first().cloned().unwrap_or(Value::Null))
        }),
        accepted_args: 1,
    };
    cx.hooks()
        .add("acf/validate_field", "acf_translate_field", 10, cb);
    acf_add_filter_variations(cx, "acf/clone_field", &["type"], 0);
    acf_add_filter_variations(cx, "acf/prepare_field", &["type", "name", "key"], 0);
    acf_add_action_variations(cx, "acf/render_field", &["type", "name", "key"], 0);
    acf_add_filter_variations(cx, "acf/update_field", &["type", "name", "key"], 0);
    let cb = wprs_hooks::Callback {
        function: Arc::new(|_cx: &mut C, args: &[Value]| {
            if args.get(3).map(php::str_of).as_deref() == Some("acf-field") {
                args.get(5).cloned().unwrap_or(Value::Null)
            } else {
                args.first().cloned().unwrap_or(Value::Null)
            }
        }),
        accepted_args: 6,
    };
    cx.hooks().add(
        "wp_unique_post_slug",
        "_acf_apply_unique_field_slug",
        999,
        cb,
    );
    acf_add_action_variations(cx, "acf/delete_field", &["type", "name", "key"], 0);
    let cb = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, args: &[Value]| {
            let id = args.get(1).map(Value::to_int).unwrap_or(0);
            if post::get_post_type(cx, id).as_deref() == Some("acf-field") {
                args.get(2).cloned().unwrap_or(Value::Null)
            } else {
                args.first().cloned().unwrap_or(Value::Null)
            }
        }),
        accepted_args: 3,
    };
    cx.hooks().add(
        "wp_untrash_post_status",
        "_acf_untrash_field_post_status",
        10,
        cb,
    );
    acf_add_filter_variations(cx, "acf/get_sub_field", &["type"], 2);
    acf_add_filter_variations(cx, "acf/duplicate_field", &["type"], 0);
    acf_add_filter_variations(cx, "acf/prepare_field_for_export", &["type"], 0);
    acf_add_filter_variations(cx, "acf/prepare_field_for_import", &["type"], 0);
}

fn object_id(id: &Value) -> Value {
    match id {
        Value::Object { properties, .. } => {
            properties.get_bytes(b"ID").cloned().unwrap_or(Value::Null)
        }
        other => other.clone(),
    }
}

/// `acf_get_field( $id )`.
pub fn acf_get_field<C: ScfContext>(cx: &mut C, id: &Value) -> Value {
    let id = object_id(id);
    if store(cx, "fields").has(&id) {
        return store(cx, "fields").get(&id);
    }
    let field = if acf_is_local_field(cx, &id) {
        acf_get_local_field(cx, &id)
    } else {
        acf_get_raw_field(cx, &id)
    };
    if !field.to_bool() {
        return Value::Bool(false);
    }
    let mut field = acf_validate_field(cx, field);
    php::set(&mut field, "prefix", s("acf"));
    let field = wprs_hooks::apply_filters(cx, "acf/load_field", field, &[]);
    let key = php::at(&field, "key");
    let st = store(cx, "fields");
    st.set(&key, field.clone());
    st.alias(&key, &[php::at(&field, "ID"), php::at(&field, "name")]);
    field
}

/// `acf_get_raw_field( $id )`.
pub fn acf_get_raw_field<C: ScfContext>(cx: &mut C, id: &Value) -> Value {
    let Some(p) = acf_get_field_post(cx, id) else {
        return Value::Bool(false);
    };
    if p.post_type != "acf-field" {
        return Value::Bool(false);
    }
    let mut field = Value::Array(php::to_array(acf_maybe_unserialize(&s(&p.post_content))));
    php::set(&mut field, "ID", Value::Int(p.id));
    php::set(&mut field, "key", s(&p.post_name));
    php::set(&mut field, "label", s(&p.post_title));
    php::set(&mut field, "name", s(&p.post_excerpt));
    php::set(&mut field, "menu_order", Value::Int(p.menu_order));
    php::set(&mut field, "parent", Value::Int(p.post_parent));
    field
}

/// `acf_get_field_post( $id )`.
pub fn acf_get_field_post<C: ScfContext>(cx: &mut C, id: &Value) -> Option<post::WpPost> {
    if php::is_numeric(id) {
        return post::get_post(cx, id.to_int());
    }
    let Value::String(b) = id else {
        return None;
    };
    let id_str = String::from_utf8_lossy(b).into_owned();
    let by_key = acf_is_field_key(cx, id);
    let ty = if by_key { "key" } else { "name" };
    let cache_key = acf_cache_key(cx, &format!("acf_get_field_post:{ty}:{id_str}"));
    let post_id = match cache::get(cx, &cache_key, "secure-custom-fields") {
        Some(v) => v.to_int(),
        None => {
            let args = php::assoc([
                ("posts_per_page", Value::Int(1)),
                ("post_type", s("acf-field")),
                ("orderby", s("menu_order title")),
                ("order", s("ASC")),
                ("suppress_filters", Value::Bool(false)),
                ("cache_results", Value::Bool(true)),
                ("update_post_meta_cache", Value::Bool(false)),
                ("update_post_term_cache", Value::Bool(false)),
                (&*format!("acf_field_{ty}"), id.clone()),
            ]);
            let found = post::get_posts(cx, &args).first().map_or(0, |p| p.id);
            cache::set(cx, &cache_key, Value::Int(found), "secure-custom-fields");
            found
        }
    };
    if post_id != 0 {
        post::get_post(cx, post_id)
    } else {
        None
    }
}

/// `acf_is_field_key( $id )`.
pub fn acf_is_field_key<C: ScfContext>(cx: &mut C, id: &Value) -> bool {
    if let Value::String(b) = id
        && b.starts_with(b"field_")
    {
        return true;
    }
    wprs_hooks::apply_filters(
        cx,
        "acf/is_field_key",
        Value::Bool(false),
        std::slice::from_ref(id),
    )
    .to_bool()
}

/// `acf_validate_field( $field )`.
pub fn acf_validate_field<C: ScfContext>(cx: &mut C, field: Value) -> Value {
    if php::is_array(&field) && !php::empty_at(&field, "_valid") {
        return field;
    }
    let defaults = php::as_array(&php::assoc([
        ("ID", Value::Int(0)),
        ("key", s("")),
        ("label", s("")),
        ("name", s("")),
        ("aria-label", s("")),
        ("prefix", s("")),
        ("type", s("text")),
        ("value", Value::Null),
        ("menu_order", Value::Int(0)),
        ("instructions", s("")),
        ("required", Value::Bool(false)),
        ("id", s("")),
        ("class", s("")),
        ("conditional_logic", Value::Bool(false)),
        ("parent", Value::Int(0)),
        ("wrapper", php::empty_array()),
    ]));
    let mut field = php::wp_parse_args(&field, &defaults);
    let id = php::at(&field, "ID").to_int();
    php::set(&mut field, "ID", Value::Int(id));
    let order = php::at(&field, "menu_order").to_int();
    php::set(&mut field, "menu_order", Value::Int(order));
    if php::at(&field, "ID").to_int() == 0 && !php::isset(&field, "allow_in_bindings") {
        php::set(&mut field, "allow_in_bindings", Value::Bool(false));
    }
    let wrapper = php::at(&field, "wrapper");
    let mut scalar_only = PhpArray::new();
    if let Value::Array(a) = &wrapper {
        for (k, v) in a.iter() {
            if php::is_scalar(v) {
                scalar_only.insert(k.clone(), v.clone());
            }
        }
    }
    let wrapper_defaults = php::as_array(&php::assoc([
        ("width", s("")),
        ("class", s("")),
        ("id", s("")),
    ]));
    let wrapper = php::wp_parse_args(&Value::Array(scalar_only), &wrapper_defaults);
    php::set(&mut field, "wrapper", wrapper);
    let name = php::at(&field, "name");
    php::set(&mut field, "_name", name);
    php::set(&mut field, "_valid", Value::Int(1));
    wprs_hooks::apply_filters(cx, "acf/validate_field", field, &[])
}

/// `acf_get_valid_field( $field )`.
pub fn acf_get_valid_field<C: ScfContext>(cx: &mut C, field: Value) -> Value {
    acf_validate_field(cx, field)
}

/// `acf_translate_field( $field )`.
pub fn acf_translate_field<C: ScfContext>(cx: &mut C, mut field: Value) -> Value {
    let l10n = acf_get_setting(cx, "l10n", Value::Null).to_bool();
    let domain = acf_get_setting(cx, "l10n_textdomain", Value::Null).to_bool();
    if l10n && domain {
        let label = acf_translate(cx, php::at(&field, "label"));
        php::set(&mut field, "label", label);
        let instructions = acf_translate(cx, php::at(&field, "instructions"));
        php::set(&mut field, "instructions", instructions);
        field = wprs_hooks::apply_filters(cx, "acf/translate_field", field, &[]);
    }
    field
}

/// `acf_get_fields( $parent )`.
pub fn acf_get_fields<C: ScfContext>(cx: &mut C, parent: &Value) -> Value {
    let parent = if php::is_array(parent) {
        parent.clone()
    } else {
        let p = acf_get_field_group(cx, parent);
        if !p.to_bool() {
            return php::empty_array();
        }
        p
    };
    let mut fields = PhpArray::new();
    let key = php::at(&parent, "key");
    if acf_have_local_fields(cx, &key) {
        for raw in php::values(&acf_get_local_fields(cx, &key)) {
            let f = acf_get_field(cx, &php::at(&raw, "key"));
            php::push(&mut fields, f);
        }
    } else {
        for raw in php::values(&acf_get_raw_fields(cx, &php::at(&parent, "ID"))) {
            let f = acf_get_field(cx, &php::at(&raw, "ID"));
            php::push(&mut fields, f);
        }
    }
    wprs_hooks::apply_filters(cx, "acf/load_fields", Value::Array(fields), &[parent])
}

/// `acf_get_raw_fields( $id )`.
pub fn acf_get_raw_fields<C: ScfContext>(cx: &mut C, id: &Value) -> Value {
    let id_str = php::str_of(id);
    let cache_key = acf_cache_key(cx, &format!("acf_get_field_posts:{id_str}"));
    let ids: Vec<i64> = match cache::get(cx, &cache_key, "secure-custom-fields") {
        Some(v) => php::values(&v).iter().map(Value::to_int).collect(),
        None => {
            let args = php::assoc([
                ("posts_per_page", Value::Int(-1)),
                ("post_type", s("acf-field")),
                ("orderby", s("menu_order")),
                ("order", s("ASC")),
                ("suppress_filters", Value::Bool(true)),
                ("cache_results", Value::Bool(true)),
                ("update_post_meta_cache", Value::Bool(false)),
                ("update_post_term_cache", Value::Bool(false)),
                ("post_parent", id.clone()),
                ("post_status", php::list([s("publish"), s("trash")])),
            ]);
            let ids: Vec<i64> = post::get_posts(cx, &args).iter().map(|p| p.id).collect();
            cache::set(
                cx,
                &cache_key,
                php::list(ids.iter().map(|i| Value::Int(*i))),
                "secure-custom-fields",
            );
            ids
        }
    };
    let mut out = PhpArray::new();
    for pid in ids {
        let f = acf_get_raw_field(cx, &Value::Int(pid));
        php::push(&mut out, f);
    }
    Value::Array(out)
}

/// `acf_get_field_count( $parent )`.
pub fn acf_get_field_count<C: ScfContext>(cx: &mut C, parent: &Value) -> Value {
    let key = php::at(parent, "key");
    let raw = if acf_have_local_fields(cx, &key) {
        acf_get_local_fields(cx, &key)
    } else {
        acf_get_raw_fields(cx, &php::at(parent, "ID"))
    };
    let n = Value::Int(php::count(&raw) as i64);
    wprs_hooks::apply_filters(cx, "acf/get_field_count", n, std::slice::from_ref(parent))
}

/// `acf_clone_field( $field, $clone_field )`.
pub fn acf_clone_field<C: ScfContext>(cx: &mut C, mut field: Value, clone_field: &Value) -> Value {
    php::set(&mut field, "_clone", php::at(clone_field, "key"));
    wprs_hooks::apply_filters(
        cx,
        "acf/clone_field",
        field,
        std::slice::from_ref(clone_field),
    )
}

/// `acf_prepare_field( $field )`.
pub fn acf_prepare_field<C: ScfContext>(cx: &mut C, mut field: Value) -> Value {
    if !php::empty_at(&field, "_prepare") {
        return field;
    }
    if php::at(&field, "key").to_bool() {
        let key = php::at(&field, "key");
        php::set(&mut field, "name", key);
    }
    if !php::empty_at(&field, "prefix") {
        let name = format!(
            "{}[{}]",
            php::at_str(&field, "prefix"),
            php::at_str(&field, "name")
        );
        php::set(&mut field, "name", s(&name));
    }
    let id = acf_idify(&php::at_str(&field, "name"));
    php::set(&mut field, "id", s(&id));
    php::set(&mut field, "_prepare", Value::Bool(true));
    wprs_hooks::apply_filters(cx, "acf/prepare_field", field, &[])
}

/// `acf_update_field( $field, $specific )`.
pub fn acf_update_field<C: ScfContext>(cx: &mut C, field: Value, specific: &[String]) -> Value {
    let field = acf_validate_field(cx, field);
    let field = php::wp_unslash(field);
    let mut field = acf_parse_types(&field);
    let cl = php::at(&field, "conditional_logic");
    if cl.to_bool() {
        let cl = php::array_values(&php::array_filter(&cl));
        let cl = php::array_map(&cl, php::array_filter);
        let cl = php::array_map(&cl, php::array_values);
        php::set(&mut field, "conditional_logic", cl);
    }
    let parent = php::at(&field, "parent");
    if parent.to_bool() && !php::is_numeric(&parent) {
        let id = acf_get_field_post(cx, &parent).map_or(0, |p| p.id);
        php::set(&mut field, "parent", Value::Int(id));
    }
    let field = wprs_hooks::apply_filters(cx, "acf/update_field", field, &[]);
    let mut field = acf_maybe_kses_internal_post_settings(cx, field);
    if acf_should_sanitize_internal_post_settings(cx) {
        let wrapper = php::to_array(php::at(&field, "wrapper"));
        let mut kept = PhpArray::new();
        for (k, v) in wrapper.iter() {
            if matches!(k, php::Key::String(b) if matches!(b.as_slice(), b"width" | b"class" | b"id"))
            {
                kept.insert(k.clone(), v.clone());
            }
        }
        php::set(&mut field, "wrapper", Value::Array(kept));
        php::unset(&mut field, "data");
    }
    let mut content = field.clone();
    acf_extract_vars(
        &mut content,
        &[
            "ID",
            "key",
            "label",
            "name",
            "prefix",
            "value",
            "menu_order",
            "id",
            "class",
            "parent",
            "_name",
            "_prepare",
            "_valid",
        ],
    );
    let mut save = php::assoc([
        ("ID", php::at(&field, "ID")),
        ("post_status", s("publish")),
        ("post_type", s("acf-field")),
        ("post_title", php::at(&field, "label")),
        ("post_name", php::at(&field, "key")),
        ("post_excerpt", php::at(&field, "name")),
        (
            "post_content",
            Value::String(php::maybe_serialize(&content)),
        ),
        ("post_parent", php::at(&field, "parent")),
        ("menu_order", php::at(&field, "menu_order")),
    ]);
    if !specific.is_empty() {
        let mut keys = specific.to_vec();
        keys.push("ID".into());
        save = acf_get_sub_array(&save, &keys);
    }
    let save = php::wp_slash(save);
    let post_id = acf_insert_or_update_internal_post(cx, &save);
    if !php::at(&field, "ID").to_bool() {
        php::set(&mut field, "ID", Value::Int(post_id));
    }
    acf_flush_field_cache(cx, &field);
    wprs_hooks::do_action(cx, "acf/updated_field", &[field.clone()]);
    field
}

/// `acf_flush_field_cache( $field )`.
pub fn acf_flush_field_cache<C: ScfContext>(cx: &mut C, field: &Value) {
    store(cx, "fields").remove(&php::at(field, "key"));
    for k in [
        format!("acf_get_field_post:name:{}", php::at_str(field, "name")),
        format!("acf_get_field_post:key:{}", php::at_str(field, "key")),
        format!("acf_get_field_posts:{}", php::at_str(field, "parent")),
    ] {
        let k = acf_cache_key(cx, &k);
        cache::delete(cx, &k, "secure-custom-fields");
    }
}

/// `acf_delete_field( $id )`.
pub fn acf_delete_field<C: ScfContext>(cx: &mut C, id: &Value) -> bool {
    let field = acf_get_field(cx, id);
    if !field.to_bool() || !php::at(&field, "ID").to_bool() {
        return false;
    }
    post::wp_delete_post(cx, php::at(&field, "ID").to_int());
    acf_flush_field_cache(cx, &field);
    wprs_hooks::do_action(cx, "acf/delete_field", &[field]);
    true
}

/// `acf_trash_field( $id )`.
pub fn acf_trash_field<C: ScfContext>(cx: &mut C, id: &Value) -> bool {
    let field = acf_get_field(cx, id);
    if !field.to_bool() || !php::at(&field, "ID").to_bool() {
        return false;
    }
    post::wp_trash_post(cx, php::at(&field, "ID").to_int());
    wprs_hooks::do_action(cx, "acf/trash_field", &[field]);
    true
}

/// `acf_untrash_field( $id )`.
pub fn acf_untrash_field<C: ScfContext>(cx: &mut C, id: &Value) -> bool {
    let field = acf_get_field(cx, id);
    if !field.to_bool() || !php::at(&field, "ID").to_bool() {
        return false;
    }
    post::wp_untrash_post(cx, php::at(&field, "ID").to_int());
    acf_flush_field_cache(cx, &field);
    wprs_hooks::do_action(cx, "acf/untrash_field", &[field]);
    true
}

/// `acf_prefix_fields( &$fields, $prefix )`.
pub fn acf_prefix_fields(fields: &mut Value, prefix: &str) {
    if let Value::Array(a) = fields {
        let mut out = PhpArray::new();
        for (k, f) in a.iter() {
            let mut f = f.clone();
            let old = php::at_str(&f, "prefix");
            let rest = old.get(3..).unwrap_or("");
            php::set(&mut f, "prefix", s(&format!("{prefix}{rest}")));
            out.insert(k.clone(), f);
        }
        *a = out;
    }
}

/// `acf_get_sub_field( $id, $field )`.
pub fn acf_get_sub_field<C: ScfContext>(cx: &mut C, id: &Value, field: &Value) -> Value {
    let mut sub = Value::Bool(false);
    if php::isset(field, "sub_fields") {
        sub = acf_search_fields(id, &php::at(field, "sub_fields"));
    }
    wprs_hooks::apply_filters(cx, "acf/get_sub_field", sub, &[id.clone(), field.clone()])
}

/// `acf_search_fields( $id, $fields )`.
pub fn acf_search_fields(id: &Value, fields: &Value) -> Value {
    for key in ["key", "name", "_name", "__name"] {
        for f in php::values(fields) {
            if php::isset(&f, key) && php::identical(&php::at(&f, key), id) {
                return f;
            }
        }
    }
    Value::Bool(false)
}

/// `acf_is_field( $field )`.
pub fn acf_is_field(field: &Value) -> bool {
    php::is_array(field) && php::isset(field, "key") && php::isset(field, "name")
}

/// `acf_get_field_ancestors( $field )`.
pub fn acf_get_field_ancestors<C: ScfContext>(cx: &mut C, field: &Value) -> Value {
    let mut out = PhpArray::new();
    let mut field = field.clone();
    loop {
        let parent = php::at(&field, "parent");
        if !parent.to_bool() {
            break;
        }
        field = acf_get_field(cx, &parent);
        if !field.to_bool() {
            break;
        }
        let id = php::at(&field, "ID");
        php::push(
            &mut out,
            if id.to_bool() {
                id
            } else {
                php::at(&field, "key")
            },
        );
    }
    Value::Array(out)
}

/// `acf_duplicate_fields( $fields, $parent_id )`.
pub fn acf_duplicate_fields<C: ScfContext>(cx: &mut C, fields: &Value, parent_id: i64) -> Value {
    let mut keys = PhpArray::new();
    for f in php::values(fields) {
        let new_key = uniqid(cx, "field_");
        keys.insert(
            super::class_acf_data::key_of(&php::at(&f, "key")),
            s(&new_key),
        );
    }
    acf_append_data(cx, "generated_keys", Value::Array(keys));
    let mut out = PhpArray::new();
    for f in php::values(fields) {
        let id = if php::at(&f, "ID").to_bool() {
            php::at(&f, "ID")
        } else {
            php::at(&f, "key")
        };
        let d = acf_duplicate_field(cx, &id, parent_id);
        php::push(&mut out, d);
    }
    Value::Array(out)
}

/// `acf_duplicate_field( $id, $parent_id )`.
pub fn acf_duplicate_field<C: ScfContext>(cx: &mut C, id: &Value, parent_id: i64) -> Value {
    let mut field = acf_get_field(cx, id);
    if !field.to_bool() {
        return Value::Bool(false);
    }
    php::set(&mut field, "ID", Value::Int(0));
    let keys = acf_get_data(cx, "generated_keys");
    let key = php::at_str(&field, "key");
    let new_key = if php::isset(&keys, &key) {
        php::at(&keys, &key)
    } else {
        s(&uniqid(cx, "field_"))
    };
    php::set(&mut field, "key", new_key);
    if parent_id != 0 {
        php::set(&mut field, "parent", Value::Int(parent_id));
    }
    let cl = php::at(&field, "conditional_logic");
    if cl.to_bool()
        && let Value::Array(groups) = cl
    {
        let mut new_groups = PhpArray::new();
        for (gi, group) in groups.iter() {
            let mut new_group = PhpArray::new();
            for (ri, rule) in php::as_array(group).iter() {
                let mut rule = rule.clone();
                let rf = php::at_str(&rule, "field");
                let mapped = if php::isset(&keys, &rf) {
                    php::at(&keys, &rf)
                } else {
                    php::at(&rule, "field")
                };
                php::set(&mut rule, "field", mapped);
                new_group.insert(ri.clone(), rule);
            }
            new_groups.insert(gi.clone(), Value::Array(new_group));
        }
        php::set(&mut field, "conditional_logic", Value::Array(new_groups));
    }
    acf_skip_internal_post_sanitization(cx, |cx| {
        let field = wprs_hooks::apply_filters(cx, "acf/duplicate_field", field, &[]);
        acf_update_field(cx, field, &[])
    })
}

/// `acf_prepare_fields_for_export( $fields )`.
pub fn acf_prepare_fields_for_export<C: ScfContext>(cx: &mut C, fields: &Value) -> Value {
    let mut out = PhpArray::new();
    if let Value::Array(a) = fields {
        for (k, f) in a.iter() {
            out.insert(k.clone(), acf_prepare_field_for_export(cx, f.clone()));
        }
    }
    Value::Array(out)
}

/// `acf_prepare_field_for_export( $field )`.
pub fn acf_prepare_field_for_export<C: ScfContext>(cx: &mut C, mut field: Value) -> Value {
    acf_extract_vars(
        &mut field,
        &[
            "ID",
            "prefix",
            "value",
            "menu_order",
            "id",
            "class",
            "parent",
            "_name",
            "_prepare",
            "_valid",
        ],
    );
    wprs_hooks::apply_filters(cx, "acf/prepare_field_for_export", field, &[])
}

/// `acf_prepare_fields_for_import( $fields )`.
pub fn acf_prepare_fields_for_import<C: ScfContext>(cx: &mut C, fields: &Value) -> Value {
    let mut list: Vec<Value> = php::values(fields);
    let mut i = 0;
    while i < list.len() {
        let field = acf_prepare_field_for_import(cx, list[i].clone());
        if php::isset(&field, "key") {
            list[i] = field;
        } else {
            // array_splice( $fields, $i, 1, $field ): the returned list of
            // fields replaces the one entry.
            let replacement = php::values(&field);
            list.splice(i..=i, replacement);
        }
        i += 1;
    }
    wprs_hooks::apply_filters(cx, "acf/prepare_fields_for_import", php::list(list), &[])
}

/// `acf_prepare_field_for_import( $field )`.
pub fn acf_prepare_field_for_import<C: ScfContext>(cx: &mut C, field: Value) -> Value {
    wprs_hooks::apply_filters(cx, "acf/prepare_field_for_import", field, &[])
}

/// `acf_get_field_label( $field, $context )`.
pub fn acf_get_field_label<C: ScfContext>(cx: &mut C, field: &Value, context: &str) -> Value {
    let raw = php::at_str(field, "label");
    let mut label = wprs_formatting::escaping::esc_html(cx, raw.as_bytes())
        .map(|v| php::str_of(&v))
        .unwrap_or(raw);
    if context == "admin" && label.is_empty() {
        label = "(no label)".into();
    }
    if php::at(field, "required").to_bool() {
        label.push_str(" <span class=\"acf-required\">*</span>");
    }
    if !php::empty_at(field, "experimental") {
        label.push_str(" <span class=\"acf-experimental-badge\">Experimental</span>");
    }
    wprs_hooks::apply_filters(
        cx,
        "acf/get_field_label",
        s(&label),
        &[field.clone(), s(context)],
    )
}
