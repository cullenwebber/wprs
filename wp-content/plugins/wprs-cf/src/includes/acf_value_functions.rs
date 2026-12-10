//! includes/acf-value-functions.php.

use std::sync::Arc;

use super::acf_field_functions::acf_get_field;
use super::acf_hook_functions::acf_add_filter_variations;
use super::acf_meta_functions::{
    acf_delete_metadata_by_field, acf_get_metadata_by_field, acf_update_metadata_by_field,
};
use super::acf_utility_functions::store;
use super::acf_wp_functions::acf_decode_post_id;
use super::meta::{MetaInstance, acf_get_meta_instance, meta_location, option, user};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

/// The store and variations acf-value-functions.php adds at load.
pub fn register<C: ScfContext>(cx: &mut C) {
    super::acf_utility_functions::acf_register_store(cx, "values").multisite = true;
    acf_add_filter_variations(cx, "acf/load_value", &["type", "name", "key"], 2);
    acf_add_filter_variations(cx, "acf/format_value", &["type", "name", "key"], 2);
    acf_add_filter_variations(cx, "acf/update_value", &["type", "name", "key"], 2);
    acf_add_filter_variations(cx, "acf/delete_value", &["type", "name", "key"], 2);
    acf_add_filter_variations(cx, "acf/preview_value", &["type", "name", "key"], 2);
    // acf_log_invalid_field_notice() only calls _doing_it_wrong() before
    // `init`; plugin code always runs after init here, so it never fires.
    let cb = wprs_hooks::Callback {
        function: Arc::new(|_cx: &mut C, _args: &[Value]| Value::Null),
        accepted_args: 2,
    };
    cx.hooks().add(
        "acf/get_invalid_field_value",
        "acf_log_invalid_field_notice",
        10,
        cb,
    );
}

/// `acf_get_reference( $field_name, $post_id )`.
pub fn acf_get_reference<C: ScfContext>(cx: &mut C, field_name: &str, post_id: &Value) -> Value {
    let r = wprs_hooks::apply_filters(
        cx,
        "acf/pre_load_reference",
        Value::Null,
        &[s(field_name), post_id.clone()],
    );
    if !matches!(r, Value::Null) {
        return r;
    }
    let r = wprs_hooks::apply_filters(
        cx,
        "acf/pre_load_metadata",
        Value::Null,
        &[post_id.clone(), s(field_name), Value::Bool(true)],
    );
    if !matches!(r, Value::Null) {
        return if php::identical(&r, &s("__return_null")) {
            Value::Null
        } else {
            r
        };
    }
    let d = acf_decode_post_id(cx, post_id);
    if php::empty_at(&d, "id") || php::empty_at(&d, "type") {
        return Value::Null;
    }
    let id = php::at(&d, "id");
    let reference = match acf_get_meta_instance(&php::at_str(&d, "type")) {
        Some(MetaInstance::Plain(t)) => meta_location::get_reference(cx, t, &id, field_name),
        Some(MetaInstance::User) => user::get_reference(cx, &id, field_name),
        Some(MetaInstance::Option) => option::get_reference(cx, &id, field_name),
        None => return Value::Null,
    };
    wprs_hooks::apply_filters(
        cx,
        "acf/load_reference",
        reference,
        &[s(field_name), post_id.clone()],
    )
}

fn key(post_id: &Value, name: &str, suffix: &str) -> Value {
    s(&format!("{}:{name}{suffix}", php::str_of(post_id)))
}

/// `acf_get_value( $post_id, $field )`.
pub fn acf_get_value<C: ScfContext>(cx: &mut C, post_id: &Value, field: &Value) -> Value {
    let pre = wprs_hooks::apply_filters(
        cx,
        "acf/pre_load_value",
        Value::Null,
        &[post_id.clone(), field.clone()],
    );
    if !matches!(pre, Value::Null) {
        return pre;
    }
    let field_name = php::at_str(field, "name");
    let d = acf_decode_post_id(cx, post_id);
    let dtype = php::at_str(&d, "type");
    let did = php::at(&d, "id");
    let is_named_option = dtype == "option" && !php::identical(&did, &s("options"));
    let mut allow_load = true;
    if php::empty_at(field, "type") && php::empty_at(field, "key") {
        wprs_hooks::do_action(
            cx,
            "acf/get_invalid_field_value",
            &[field.clone(), s("acf_get_value")],
        );
        let prevent = wprs_hooks::apply_filters(
            cx,
            "acf/prevent_access_to_unknown_fields",
            Value::Bool(false),
            &[],
        );
        if prevent.to_bool() || is_named_option {
            allow_load = false;
        }
    }
    if is_named_option {
        let m = acf_get_metadata_by_field(cx, post_id, field, true);
        // No reference, or a reference to another field (`__key` covers clones).
        let other_field = !php::identical(&m, &php::at(field, "key"))
            && (!php::isset(field, "__key") || !php::identical(&m, &php::at(field, "__key")));
        if !m.to_bool() || other_field {
            allow_load = false;
        }
    }
    let mut value = Value::Null;
    if allow_load {
        let k = key(post_id, &field_name, "");
        if store(cx, "values").has(&k) {
            return store(cx, "values").get(&k);
        }
        value = acf_get_metadata_by_field(cx, post_id, field, false);
    }
    if matches!(value, Value::Null) && php::isset(field, "default_value") {
        value = php::at(field, "default_value");
    }
    let value = wprs_hooks::apply_filters(
        cx,
        "acf/load_value",
        value,
        &[post_id.clone(), field.clone()],
    );
    if allow_load {
        store(cx, "values").set(&key(post_id, &field_name, ""), value.clone());
    }
    value
}

/// `acf_format_value( $value, $post_id, $field, $escape_html )`.
pub fn acf_format_value<C: ScfContext>(
    cx: &mut C,
    value: Value,
    post_id: &Value,
    field: &Value,
    escape_html: bool,
) -> Value {
    let check = wprs_hooks::apply_filters(
        cx,
        "acf/pre_format_value",
        Value::Null,
        &[
            value.clone(),
            post_id.clone(),
            field.clone(),
            Value::Bool(escape_html),
        ],
    );
    if !matches!(check, Value::Null) {
        return check;
    }
    let field_name = php::at_str(field, "name");
    let cache_name = key(
        post_id,
        &field_name,
        if escape_html {
            ":escaped"
        } else {
            ":formatted"
        },
    );
    if store(cx, "values").has(&cache_name) {
        return store(cx, "values").get(&cache_name);
    }
    let value = wprs_hooks::apply_filters(
        cx,
        "acf/format_value",
        value,
        &[post_id.clone(), field.clone(), Value::Bool(escape_html)],
    );
    store(cx, "values").set(&cache_name, value.clone());
    value
}

/// `acf_update_value( $value, $post_id, $field )`.
pub fn acf_update_value<C: ScfContext>(
    cx: &mut C,
    value: Value,
    post_id: &Value,
    field: &Value,
) -> Value {
    let check = wprs_hooks::apply_filters(
        cx,
        "acf/pre_update_value",
        Value::Null,
        &[value.clone(), post_id.clone(), field.clone()],
    );
    if !matches!(check, Value::Null) {
        return check;
    }
    let value = wprs_hooks::apply_filters(
        cx,
        "acf/update_value",
        value.clone(),
        &[post_id.clone(), field.clone(), value],
    );
    if matches!(value, Value::Null) {
        return acf_delete_value(cx, post_id, field);
    }
    let ret = acf_update_metadata_by_field(cx, post_id, field, value, false);
    let k = php::at(field, "key");
    acf_update_metadata_by_field(cx, post_id, field, k, true);
    acf_flush_value_cache(cx, post_id, &php::at_str(field, "name"));
    ret
}

/// Internal unchecked bulk value writer used ONLY by `ACF_Local_Meta`
/// in-memory preview capture (intercepted by `acf/pre_update_metadata`).
pub(crate) fn acf_update_values_unchecked<C: ScfContext>(
    cx: &mut C,
    values: &Value,
    post_id: &Value,
) {
    if let Value::Array(a) = values {
        for (k, v) in a.iter() {
            let k = match k {
                php::Key::String(b) => Value::String(b.clone()),
                php::Key::Int(n) => Value::Int(*n),
            };
            let field = acf_get_field(cx, &k);
            if field.to_bool() {
                acf_update_value(cx, v.clone(), post_id, &field);
            }
        }
    }
}

/// `acf_update_values( $values, $post_id )`.
///
/// Enforces target capability authorization and verifies that every submitted
/// field key belongs to an active field group whose location rules match the
/// target (`post_id` / post type / taxonomy / user / options page).
pub fn acf_update_values<C: ScfContext>(cx: &mut C, values: &Value, post_id: &Value) {
    acf_update_values_for_screen(cx, values, post_id, None);
}

/// Scoped variant of [`acf_update_values`] that binds option saves to a
/// specific registered options page slug and its required capability.
pub fn acf_update_values_for_screen<C: ScfContext>(
    cx: &mut C,
    values: &Value,
    post_id: &Value,
    options_page_slug: Option<&str>,
) {
    let Value::Array(a) = values else {
        return;
    };
    let Some(allowed_keys) = allowed_write_field_keys(cx, post_id, options_page_slug) else {
        return;
    };
    for (k, v) in a.iter() {
        let k = match k {
            php::Key::String(b) => Value::String(b.clone()),
            php::Key::Int(n) => Value::Int(*n),
        };
        let field = acf_get_field(cx, &k);
        if !field.to_bool() {
            continue;
        }
        let field_key = php::at_str(&field, "key");
        if field_key.is_empty() || !allowed_keys.contains(&field_key) {
            continue;
        }
        acf_update_value(cx, v.clone(), post_id, &field);
    }
}

fn collect_field_keys_recursive(fields: &Value, keys: &mut std::collections::HashSet<String>) {
    for field in php::values(fields) {
        let k = php::at_str(&field, "key");
        if !k.is_empty() {
            keys.insert(k);
        }
        if php::isset(&field, "sub_fields") {
            let subs = php::at(&field, "sub_fields");
            collect_field_keys_recursive(&subs, keys);
        }
        if php::isset(&field, "layouts") {
            for layout in php::values(&php::at(&field, "layouts")) {
                if php::isset(&layout, "sub_fields") {
                    let subs = php::at(&layout, "sub_fields");
                    collect_field_keys_recursive(&subs, keys);
                }
            }
        }
    }
}

fn collect_allowed_keys_from_groups<C: ScfContext>(
    cx: &mut C,
    groups: &Value,
    keys: &mut std::collections::HashSet<String>,
) {
    for group in php::values(groups) {
        if !php::at(&group, "active").to_bool() {
            continue;
        }
        let fields = crate::includes::acf_field_functions::acf_get_fields(cx, &group);
        collect_field_keys_recursive(&fields, keys);
    }
}

fn allowed_write_field_keys<C: ScfContext>(
    cx: &mut C,
    post_id: &Value,
    options_page_slug: Option<&str>,
) -> Option<std::collections::HashSet<String>> {
    use crate::includes::acf_field_group_functions::acf_get_field_groups;
    use crate::includes::acf_wp_functions::acf_decode_post_id;

    let decoded = acf_decode_post_id(cx, post_id);
    let target_type = php::at_str(&decoded, "type");
    let mut allowed = std::collections::HashSet::new();

    match target_type.as_str() {
        "post" => {
            let pid = php::at(&decoded, "id").to_int();
            if pid <= 0 {
                return None;
            }
            let post = crate::wp::post::get_post(cx, pid)?;
            let is_page = post.post_type == "page";
            let current_uid = cx.host_current_user_id();
            let is_author = current_uid > 0
                && post
                    .post_author
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .is_some_and(|aid| aid == current_uid);
            let can_edit = cx.host_current_user_can(if is_page {
                "edit_others_pages"
            } else {
                "edit_others_posts"
            }) || (is_author
                && cx.host_current_user_can(if is_page { "edit_pages" } else { "edit_posts" }));
            if !can_edit {
                return None;
            }
            let tpl = crate::wp::meta::get_metadata(
                cx,
                crate::wp::meta::MetaType::Post,
                pid,
                "_wp_page_template",
                true,
            );
            let page_template = if tpl.to_bool() {
                php::str_of(&tpl)
            } else {
                String::new()
            };
            let screen = php::assoc([
                ("post_id", Value::Int(pid)),
                ("post_type", s(&post.post_type)),
                ("post_status", s(&post.post_status)),
                ("page_template", s(&page_template)),
            ]);
            let groups = acf_get_field_groups(cx, &screen);
            collect_allowed_keys_from_groups(cx, &groups, &mut allowed);
        }
        "term" => {
            let tid = php::at(&decoded, "id").to_int();
            if tid <= 0
                || !(cx.host_current_user_can("manage_categories")
                    || cx.host_current_user_can("manage_options"))
            {
                return None;
            }
            let tt_table = crate::wp::db::table(cx, "term_taxonomy");
            let sql = format!("SELECT taxonomy FROM {tt_table} WHERE term_id = {tid} LIMIT 1");
            let rows = crate::wp::db::rows(cx, &sql);
            let taxonomy = rows.first().map(|r| crate::wp::db::col(r, "taxonomy"))?;
            if taxonomy.is_empty() {
                return None;
            }
            let screen = php::assoc([("taxonomy", s(&taxonomy))]);
            let groups = acf_get_field_groups(cx, &screen);
            collect_allowed_keys_from_groups(cx, &groups, &mut allowed);
        }
        "user" => {
            let uid = php::at(&decoded, "id").to_int();
            let current_uid = cx.host_current_user_id();
            if uid <= 0
                || !(cx.host_current_user_can("edit_users")
                    || (current_uid > 0 && current_uid as i64 == uid))
            {
                return None;
            }
            let screen = php::assoc([("user_id", Value::Int(uid)), ("user_form", s("edit"))]);
            let groups = acf_get_field_groups(cx, &screen);
            collect_allowed_keys_from_groups(cx, &groups, &mut allowed);
        }
        "option" => {
            if let Some(slug) = options_page_slug {
                let page = crate::pro::options_page::acf_get_options_page(cx, slug);
                if !page.to_bool() {
                    return None;
                }
                let page_pid = {
                    let p = php::at_str(&page, "post_id");
                    if p.is_empty() {
                        "options".to_string()
                    } else {
                        p
                    }
                };
                if php::str_of(post_id) != page_pid {
                    return None;
                }
                let cap = {
                    let c = php::at_str(&page, "capability");
                    if c.is_empty() {
                        "manage_options".to_string()
                    } else {
                        c
                    }
                };
                if !cx.host_current_user_can(&cap) {
                    return None;
                }
                let screen = php::assoc([("options_page", s(slug))]);
                let groups = acf_get_field_groups(cx, &screen);
                collect_allowed_keys_from_groups(cx, &groups, &mut allowed);
            } else {
                // Unscoped direct options save requires `manage_options` and still
                // restricts writes to field groups matching a registered options page
                // targeting this `post_id` (or `options_page == all`).
                if !cx.host_current_user_can("manage_options") {
                    return None;
                }
                let target_pid = php::str_of(post_id);
                let pages = crate::pro::options_page::acf_get_options_pages(cx);
                for page in php::values(&pages) {
                    let page_pid = {
                        let p = php::at_str(&page, "post_id");
                        if p.is_empty() {
                            "options".to_string()
                        } else {
                            p
                        }
                    };
                    if page_pid != target_pid {
                        continue;
                    }
                    let cap = {
                        let c = php::at_str(&page, "capability");
                        if c.is_empty() {
                            "manage_options".to_string()
                        } else {
                            c
                        }
                    };
                    if !cx.host_current_user_can(&cap) {
                        continue;
                    }
                    let slug = php::at_str(&page, "menu_slug");
                    if !slug.is_empty() {
                        let screen = php::assoc([("options_page", s(&slug))]);
                        let groups = acf_get_field_groups(cx, &screen);
                        collect_allowed_keys_from_groups(cx, &groups, &mut allowed);
                    }
                }
            }
        }
        _ => {
            return None;
        }
    }

    Some(allowed)
}

/// `acf_flush_value_cache( $post_id, $field_name )`.
pub fn acf_flush_value_cache<C: ScfContext>(cx: &mut C, post_id: &Value, field_name: &str) {
    let st = store(cx, "values");
    for suffix in ["", ":formatted", ":escaped"] {
        st.remove(&key(post_id, field_name, suffix));
    }
}

/// `acf_delete_value( $post_id, $field )`.
pub fn acf_delete_value<C: ScfContext>(cx: &mut C, post_id: &Value, field: &Value) -> Value {
    let name = php::at(field, "name");
    wprs_hooks::do_action(
        cx,
        "acf/delete_value",
        &[post_id.clone(), name, field.clone()],
    );
    let ret = acf_delete_metadata_by_field(cx, post_id, field, false);
    acf_delete_metadata_by_field(cx, post_id, field, true);
    acf_flush_value_cache(cx, post_id, &php::at_str(field, "name"));
    ret
}

/// `acf_preview_value( $value, $post_id, $field )`.
pub fn acf_preview_value<C: ScfContext>(
    cx: &mut C,
    value: Value,
    post_id: &Value,
    field: &Value,
) -> Value {
    wprs_hooks::apply_filters(
        cx,
        "acf/preview_value",
        value,
        &[post_id.clone(), field.clone()],
    )
}
