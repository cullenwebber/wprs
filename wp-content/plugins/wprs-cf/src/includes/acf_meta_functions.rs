//! includes/acf-meta-functions.php.

use super::acf_field_functions::acf_get_field;
use super::acf_value_functions::acf_get_reference;
use super::acf_wp_functions::acf_decode_post_id;
use super::api::api_helpers::acf_get_setting;
use super::meta::{MetaInstance, acf_get_meta_instance, meta_location, option, user};
use crate::wp::meta::{self, MetaType};
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, db, options};

/// `_scf_is_protected_user_meta_name( $key )`.
fn is_protected_user_meta_name<C: ScfContext>(cx: &mut C, key: &str) -> bool {
    if matches!(key, "session_tokens" | "_application_passwords") {
        return true;
    }
    let base_prefix = cx.host_table_prefix();
    for suffix in ["capabilities", "user_level"] {
        if format!("{base_prefix}{suffix}") == key {
            return true;
        }
        if !key.ends_with(&format!("_{suffix}"))
            || (!base_prefix.is_empty() && !key.starts_with(&base_prefix))
        {
            continue;
        }
        let site_id = key
            .replace(&base_prefix, "")
            .replace(&format!("_{suffix}"), "");
        if php::is_numeric_bytes(site_id.as_bytes()) {
            return true;
        }
    }
    false
}

/// `scf_is_protected_user_meta_key( $meta_key, $user_id )`.
pub fn scf_is_protected_user_meta_key<C: ScfContext>(
    cx: &mut C,
    meta_key: &str,
    user_id: i64,
) -> bool {
    let unslashed = php::str_of(&php::wp_unslash(s(meta_key)));
    if is_protected_user_meta_name(cx, meta_key) || is_protected_user_meta_name(cx, &unslashed) {
        return true;
    }
    if user_id <= 0 {
        return false;
    }
    let sql = format!(
        "SELECT meta_key FROM {} WHERE meta_key = {} AND user_id = {user_id}",
        db::table(cx, "usermeta"),
        db::quote(cx, &unslashed)
    );
    let keys: Vec<String> = db::rows(cx, &sql)
        .iter()
        .map(|r| db::col(r, "meta_key"))
        .collect();
    keys.iter().any(|k| is_protected_user_meta_name(cx, k))
}

fn decoded<C: ScfContext>(cx: &mut C, post_id: &Value) -> (String, Value) {
    let d = acf_decode_post_id(cx, post_id);
    (php::at_str(&d, "type"), php::at(&d, "id"))
}

/// `acf_get_meta( $post_id )`.
pub fn acf_get_meta<C: ScfContext>(cx: &mut C, post_id: &Value) -> Value {
    let pre = wprs_hooks::apply_filters(
        cx,
        "acf/pre_load_meta",
        Value::Null,
        std::slice::from_ref(post_id),
    );
    if !matches!(pre, Value::Null) {
        return if php::identical(&pre, &s("__return_null")) {
            Value::Null
        } else {
            pre
        };
    }
    let (ty, id) = decoded(cx, post_id);
    let m = match acf_get_meta_instance(&ty) {
        Some(MetaInstance::Plain(t)) => meta_location::get_meta(cx, t, &id),
        Some(MetaInstance::User) => user::get_meta(cx, &id),
        Some(MetaInstance::Option) => option::get_meta(cx, &id),
        None => php::empty_array(),
    };
    wprs_hooks::apply_filters(cx, "acf/load_meta", m, std::slice::from_ref(post_id))
}

/// `acf_get_option_meta( $prefix )`.
pub fn acf_get_option_meta<C: ScfContext>(cx: &mut C, prefix: &str) -> Value {
    let esc_like = |t: &str| {
        t.replace('\\', "\\\\")
            .replace('_', "\\_")
            .replace('%', "\\%")
    };
    let search = format!("{}%", esc_like(&format!("{prefix}_")));
    let search_hidden = format!("{}%", esc_like(&format!("_{prefix}_")));
    let sql = format!(
        // SCF's query has no ORDER BY; MySQL answers in option_name index
        // order, which this makes explicit for every driver (docs/scf-plan.md).
        "SELECT * FROM {} WHERE option_name LIKE {} OR option_name LIKE {} ORDER BY option_name",
        db::table(cx, "options"),
        db::quote(cx, &search),
        db::quote(cx, &search_hidden)
    );
    let len = format!("{prefix}_").len();
    let mut out = PhpArray::new();
    for row in db::rows(cx, &sql) {
        let name = db::col(&row, "option_name");
        let key = name.get(len..).unwrap_or("").to_string();
        let mut list = out
            .get_bytes(key.as_bytes())
            .cloned()
            .unwrap_or(Value::Null);
        php::push_value(&mut list, s(&db::col(&row, "option_value")));
        out.insert(php::key(&key), list);
    }
    Value::Array(out)
}

/// `acf_get_metadata_by_field( $post_id, $field, $hidden )`.
pub fn acf_get_metadata_by_field<C: ScfContext>(
    cx: &mut C,
    post_id: &Value,
    field: &Value,
    hidden: bool,
) -> Value {
    if php::empty_at(field, "name") {
        return Value::Null;
    }
    let name = php::at_str(field, "name");
    let pre = wprs_hooks::apply_filters(
        cx,
        "acf/pre_load_metadata",
        Value::Null,
        &[post_id.clone(), s(&name), Value::Bool(hidden)],
    );
    if !matches!(pre, Value::Null) {
        return if php::identical(&pre, &s("__return_null")) {
            Value::Null
        } else {
            pre
        };
    }
    let (ty, id) = decoded(cx, post_id);
    if !id.to_bool() {
        return Value::Null;
    }
    let Some(instance) = acf_get_meta_instance(&ty) else {
        return Value::Bool(false);
    };
    match (instance, hidden) {
        (MetaInstance::Plain(t), true) => meta_location::get_reference(cx, t, &id, &name),
        (MetaInstance::Plain(t), false) => meta_location::get_value(cx, t, &id, field),
        (MetaInstance::User, true) => user::get_reference(cx, &id, &name),
        (MetaInstance::User, false) => user::get_value(cx, &id, field),
        (MetaInstance::Option, true) => option::get_reference(cx, &id, &name),
        (MetaInstance::Option, false) => option::get_value(cx, &id, field),
    }
}

/// `acf_get_metadata( $post_id, $name, $hidden )` (deprecated path, kept).
pub fn acf_get_metadata<C: ScfContext>(
    cx: &mut C,
    post_id: &Value,
    name: &str,
    hidden: bool,
) -> Value {
    let pre = wprs_hooks::apply_filters(
        cx,
        "acf/pre_load_metadata",
        Value::Null,
        &[post_id.clone(), s(name), Value::Bool(hidden)],
    );
    if !matches!(pre, Value::Null) {
        return if php::identical(&pre, &s("__return_null")) {
            Value::Null
        } else {
            pre
        };
    }
    let (ty, id) = decoded(cx, post_id);
    let prefix = if hidden { "_" } else { "" };
    if !id.to_bool() {
        return Value::Null;
    }
    if ty == "user" && scf_is_protected_user_meta_key(cx, &format!("{prefix}{name}"), 0) {
        return Value::Null;
    }
    if ty == "option" {
        return options::get_option(
            cx,
            &format!("{prefix}{}_{name}", php::str_of(&id)),
            Value::Null,
        );
    }
    let Some(mt) = MetaType::from_name(&ty) else {
        return Value::Null;
    };
    let m = meta::get_metadata(cx, mt, id.to_int(), &format!("{prefix}{name}"), false);
    php::get_key(&m, &php::Key::Int(0))
        .cloned()
        .unwrap_or(Value::Null)
}

/// `acf_update_metadata( $post_id, $name, $value, $hidden )`.
pub fn acf_update_metadata<C: ScfContext>(
    cx: &mut C,
    post_id: &Value,
    name: &str,
    value: Value,
    hidden: bool,
) -> Value {
    let pre = wprs_hooks::apply_filters(
        cx,
        "acf/pre_update_metadata",
        Value::Null,
        &[post_id.clone(), s(name), value.clone(), Value::Bool(hidden)],
    );
    if !matches!(pre, Value::Null) {
        return pre;
    }
    let (ty, id) = decoded(cx, post_id);
    let prefix = if hidden { "_" } else { "" };
    if !id.to_bool() {
        return Value::Bool(false);
    }
    if ty == "user" && scf_is_protected_user_meta_key(cx, &format!("{prefix}{name}"), id.to_int()) {
        return Value::Bool(false);
    }
    if ty == "option" {
        let value = php::wp_unslash(value);
        let autoload = Value::Bool(acf_get_setting(cx, "autoload", Value::Null).to_bool());
        let opt = format!("{prefix}{}_{name}", php::str_of(&id));
        return Value::Bool(options::update_option(cx, &opt, value, autoload));
    }
    let Some(mt) = MetaType::from_name(&ty) else {
        return Value::Bool(false);
    };
    meta::update_metadata(
        cx,
        mt,
        id.to_int(),
        &format!("{prefix}{name}"),
        value,
        s(""),
    )
}

/// `acf_delete_metadata( $post_id, $name, $hidden )`.
pub fn acf_delete_metadata<C: ScfContext>(
    cx: &mut C,
    post_id: &Value,
    name: &str,
    hidden: bool,
) -> Value {
    let pre = wprs_hooks::apply_filters(
        cx,
        "acf/pre_delete_metadata",
        Value::Null,
        &[post_id.clone(), s(name), Value::Bool(hidden)],
    );
    if !matches!(pre, Value::Null) {
        return pre;
    }
    let (ty, id) = decoded(cx, post_id);
    let prefix = if hidden { "_" } else { "" };
    if !id.to_bool() {
        return Value::Bool(false);
    }
    if ty == "user" && scf_is_protected_user_meta_key(cx, &format!("{prefix}{name}"), id.to_int()) {
        return Value::Bool(false);
    }
    if ty == "option" {
        return Value::Bool(options::delete_option(
            cx,
            &format!("{prefix}{}_{name}", php::str_of(&id)),
        ));
    }
    let Some(mt) = MetaType::from_name(&ty) else {
        return Value::Bool(false);
    };
    Value::Bool(meta::delete_metadata(
        cx,
        mt,
        id.to_int(),
        &format!("{prefix}{name}"),
        s(""),
        false,
    ))
}

/// `acf_update_metadata_by_field( $post_id, $field, $value, $hidden )`.
pub fn acf_update_metadata_by_field<C: ScfContext>(
    cx: &mut C,
    post_id: &Value,
    field: &Value,
    value: Value,
    hidden: bool,
) -> Value {
    if php::empty_at(field, "name") {
        return Value::Null;
    }
    let name = php::at_str(field, "name");
    let pre = wprs_hooks::apply_filters(
        cx,
        "acf/pre_update_metadata",
        Value::Null,
        &[
            post_id.clone(),
            s(&name),
            value.clone(),
            Value::Bool(hidden),
        ],
    );
    if !matches!(pre, Value::Null) {
        return pre;
    }
    let (ty, id) = decoded(cx, post_id);
    if !id.to_bool() {
        return Value::Bool(false);
    }
    let Some(instance) = acf_get_meta_instance(&ty) else {
        return Value::Bool(false);
    };
    if hidden {
        let key = php::at_str(field, "key");
        return match instance {
            MetaInstance::Plain(t) => meta_location::update_reference(cx, t, &id, &name, &key),
            MetaInstance::User => user::update_reference(cx, &id, &name, &key),
            MetaInstance::Option => option::update_reference(cx, &id, &name, &key),
        };
    }
    match instance {
        MetaInstance::Plain(t) => meta_location::update_value(cx, t, &id, field, value),
        MetaInstance::User => user::update_value(cx, &id, field, value),
        MetaInstance::Option => option::update_value(cx, &id, field, value),
    }
}

/// `acf_delete_metadata_by_field( $post_id, $field, $hidden )`.
pub fn acf_delete_metadata_by_field<C: ScfContext>(
    cx: &mut C,
    post_id: &Value,
    field: &Value,
    hidden: bool,
) -> Value {
    if php::empty_at(field, "name") {
        return Value::Null;
    }
    let name = php::at_str(field, "name");
    let pre = wprs_hooks::apply_filters(
        cx,
        "acf/pre_delete_metadata",
        Value::Null,
        &[post_id.clone(), s(&name), Value::Bool(hidden)],
    );
    if !matches!(pre, Value::Null) {
        return pre;
    }
    let (ty, id) = decoded(cx, post_id);
    if !id.to_bool() {
        return Value::Bool(false);
    }
    let Some(instance) = acf_get_meta_instance(&ty) else {
        return Value::Bool(false);
    };
    Value::Bool(match (instance, hidden) {
        (MetaInstance::Plain(t), true) => meta_location::delete_reference(cx, t, &id, &name),
        (MetaInstance::Plain(t), false) => meta_location::delete_value(cx, t, &id, field),
        (MetaInstance::User, true) => user::delete_reference(cx, &id, &name),
        (MetaInstance::User, false) => user::delete_value(cx, &id, field),
        (MetaInstance::Option, true) => option::delete_reference(cx, &id, &name),
        (MetaInstance::Option, false) => option::delete_value(cx, &id, field),
    })
}

/// `acf_copy_metadata( $from_post_id, $to_post_id )`.
pub fn acf_copy_metadata<C: ScfContext>(cx: &mut C, from: &Value, to: &Value) {
    let m = acf_get_meta(cx, from);
    let (ty, id) = decoded(cx, to);
    if !m.to_bool() {
        return;
    }
    match acf_get_meta_instance(&ty) {
        Some(MetaInstance::Plain(t)) => meta_location::update_meta(cx, t, &id, &m),
        Some(MetaInstance::User) => user::update_meta(cx, &id, &m),
        Some(MetaInstance::Option) => option::update_meta(cx, &id, &m),
        None => {}
    }
}

/// `acf_get_meta_field( $key, $post_id )`.
pub fn acf_get_meta_field<C: ScfContext>(cx: &mut C, key: &Value, post_id: &Value) -> Value {
    let field_key = acf_get_reference(cx, &php::str_of(key), post_id);
    if field_key.to_bool() {
        let mut field = acf_get_field(cx, &field_key);
        if field.to_bool() {
            php::set(&mut field, "name", key.clone());
            return field;
        }
    }
    Value::Bool(false)
}
