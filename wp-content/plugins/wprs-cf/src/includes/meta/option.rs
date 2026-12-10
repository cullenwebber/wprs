//! includes/Meta/Option.php: `SCF\Meta\Option`.

use crate::includes::acf_meta_functions::acf_get_option_meta;
use crate::includes::api::api_helpers::acf_get_setting;
use crate::wp::ScfContext;
use crate::wp::options::{delete_option, get_option, update_option};
use crate::wp::php::{self, PhpArray, Value, s};

const REFERENCE_PREFIX: &str = "_";

fn autoload<C: ScfContext>(cx: &mut C) -> Value {
    Value::Bool(acf_get_setting(cx, "autoload", Value::Null).to_bool())
}

/// `get_meta( $object_id )`.
pub fn get_meta<C: ScfContext>(cx: &mut C, id: &Value) -> Value {
    let all = acf_get_option_meta(cx, &php::str_of(id));
    let mut out = PhpArray::new();
    if let Value::Array(a) = &all {
        for (k, v) in a.iter() {
            let name = match k {
                php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                php::Key::Int(n) => n.to_string(),
            };
            let reference = format!("{REFERENCE_PREFIX}{name}");
            if let Some(r) = a.get_bytes(reference.as_bytes())
                && !matches!(r, Value::Null)
            {
                out.insert(
                    k.clone(),
                    php::get_key(v, &php::Key::Int(0))
                        .cloned()
                        .unwrap_or(Value::Null),
                );
                out.insert(
                    php::key(&reference),
                    php::get_key(r, &php::Key::Int(0))
                        .cloned()
                        .unwrap_or(Value::Null),
                );
            }
        }
    }
    Value::Array(out)
}

/// `get_value( $object_id, $field )`.
pub fn get_value<C: ScfContext>(cx: &mut C, id: &Value, field: &Value) -> Value {
    let name = format!("{}_{}", php::str_of(id), php::at_str(field, "name"));
    get_option(cx, &name, Value::Null)
}

/// `get_reference( $object_id, $field_name )`.
pub fn get_reference<C: ScfContext>(cx: &mut C, id: &Value, field_name: &str) -> Value {
    let name = format!("{REFERENCE_PREFIX}{}_{field_name}", php::str_of(id));
    get_option(cx, &name, Value::Null)
}

/// `update_meta( $object_id, $meta )`.
pub fn update_meta<C: ScfContext>(cx: &mut C, id: &Value, values: &Value) {
    let al = autoload(cx);
    if let Value::Array(a) = values {
        for (k, v) in a.iter() {
            let key = match k {
                php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                php::Key::Int(n) => n.to_string(),
            };
            let v = php::wp_unslash(v.clone());
            update_option(cx, &format!("{}_{key}", php::str_of(id)), v, al.clone());
        }
    }
}

/// `update_value( $object_id, $field, $value )`.
pub fn update_value<C: ScfContext>(cx: &mut C, id: &Value, field: &Value, value: Value) -> Value {
    let value = php::wp_unslash(value);
    let al = autoload(cx);
    let name = format!("{}_{}", php::str_of(id), php::at_str(field, "name"));
    Value::Bool(update_option(cx, &name, value, al))
}

/// `update_reference( $object_id, $field_name, $value )`.
pub fn update_reference<C: ScfContext>(
    cx: &mut C,
    id: &Value,
    field_name: &str,
    value: &str,
) -> Value {
    let al = autoload(cx);
    let name = format!("{REFERENCE_PREFIX}{}_{field_name}", php::str_of(id));
    Value::Bool(update_option(cx, &name, s(value), al))
}

/// `delete_value( $object_id, $field )`.
pub fn delete_value<C: ScfContext>(cx: &mut C, id: &Value, field: &Value) -> bool {
    delete_option(
        cx,
        &format!("{}_{}", php::str_of(id), php::at_str(field, "name")),
    )
}

/// `delete_reference( $object_id, $field_name )`.
pub fn delete_reference<C: ScfContext>(cx: &mut C, id: &Value, field_name: &str) -> bool {
    delete_option(
        cx,
        &format!("{REFERENCE_PREFIX}{}_{field_name}", php::str_of(id)),
    )
}
