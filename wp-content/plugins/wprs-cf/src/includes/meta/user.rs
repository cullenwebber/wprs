//! includes/Meta/User.php: `SCF\Meta\User` (protected keys never pass).

use super::meta_location as base;
use crate::includes::acf_meta_functions::scf_is_protected_user_meta_key;
use crate::wp::ScfContext;
use crate::wp::meta::MetaType;
use crate::wp::php::{self, PhpArray, Value};

const T: MetaType = MetaType::User;

fn without_protected_keys<C: ScfContext>(cx: &mut C, values: &Value, user_id: i64) -> Value {
    let mut out = PhpArray::new();
    if let Value::Array(a) = values {
        for (k, v) in a.iter() {
            let name = match k {
                php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                php::Key::Int(n) => n.to_string(),
            };
            if !scf_is_protected_user_meta_key(cx, &name, user_id) {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Array(out)
}

pub fn get_meta<C: ScfContext>(cx: &mut C, id: &Value) -> Value {
    let m = base::get_meta(cx, T, id);
    without_protected_keys(cx, &m, 0)
}

pub fn get_value<C: ScfContext>(cx: &mut C, id: &Value, field: &Value) -> Value {
    if scf_is_protected_user_meta_key(cx, &php::at_str(field, "name"), 0) {
        return Value::Null;
    }
    base::get_value(cx, T, id, field)
}

pub fn update_meta<C: ScfContext>(cx: &mut C, id: &Value, values: &Value) {
    let filtered = without_protected_keys(cx, values, id.to_int());
    base::update_meta(cx, T, id, &filtered);
}

pub fn update_value<C: ScfContext>(cx: &mut C, id: &Value, field: &Value, value: Value) -> Value {
    if scf_is_protected_user_meta_key(cx, &php::at_str(field, "name"), id.to_int()) {
        return Value::Bool(false);
    }
    base::update_value(cx, T, id, field, value)
}

pub fn delete_value<C: ScfContext>(cx: &mut C, id: &Value, field: &Value) -> bool {
    if scf_is_protected_user_meta_key(cx, &php::at_str(field, "name"), id.to_int()) {
        return false;
    }
    base::delete_value(cx, T, id, field)
}

pub fn get_reference<C: ScfContext>(cx: &mut C, id: &Value, name: &str) -> Value {
    if scf_is_protected_user_meta_key(cx, &format!("_{name}"), 0) {
        return Value::Null;
    }
    base::get_reference(cx, T, id, name)
}

pub fn update_reference<C: ScfContext>(cx: &mut C, id: &Value, name: &str, value: &str) -> Value {
    if scf_is_protected_user_meta_key(cx, &format!("_{name}"), id.to_int()) {
        return Value::Bool(false);
    }
    base::update_reference(cx, T, id, name, value)
}

pub fn delete_reference<C: ScfContext>(cx: &mut C, id: &Value, name: &str) -> bool {
    if scf_is_protected_user_meta_key(cx, &format!("_{name}"), id.to_int()) {
        return false;
    }
    base::delete_reference(cx, T, id, name)
}
