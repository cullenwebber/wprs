//! includes/Meta/MetaLocation.php (+ Post.php, Term.php, Comment.php).

use crate::wp::ScfContext;
use crate::wp::meta::{self, MetaType};
use crate::wp::php::{self, PhpArray, Value, s};

const REFERENCE_PREFIX: &str = "_";

/// `get_meta( $object_id )`.
pub fn get_meta<C: ScfContext>(cx: &mut C, ty: MetaType, id: &Value) -> Value {
    let mut out = PhpArray::new();
    let all = meta::get_metadata(cx, ty, id.to_int(), "", false);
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
                out.insert(k.clone(), first(v));
                out.insert(php::key(&reference), first(r));
            }
        }
    }
    let mut mapped = PhpArray::new();
    for (k, v) in out.iter() {
        // acf_maybe_unserialize() of the raw stored form (SPEC §5.3).
        let decoded = match v {
            Value::String(b) => php::store_decode(b),
            other => other.clone(),
        };
        mapped.insert(k.clone(), decoded);
    }
    Value::Array(mapped)
}

fn first(v: &Value) -> Value {
    php::get_key(v, &php::Key::Int(0))
        .cloned()
        .unwrap_or(Value::Null)
}

/// `get_value( $object_id, $field )`.
pub fn get_value<C: ScfContext>(cx: &mut C, ty: MetaType, id: &Value, field: &Value) -> Value {
    let m = meta::get_metadata(cx, ty, id.to_int(), &php::at_str(field, "name"), false);
    first(&m)
}

/// `get_reference( $object_id, $field_name )`.
pub fn get_reference<C: ScfContext>(cx: &mut C, ty: MetaType, id: &Value, name: &str) -> Value {
    let m = meta::get_metadata(
        cx,
        ty,
        id.to_int(),
        &format!("{REFERENCE_PREFIX}{name}"),
        false,
    );
    first(&m)
}

/// `update_meta( $object_id, $meta )`.
pub fn update_meta<C: ScfContext>(cx: &mut C, ty: MetaType, id: &Value, values: &Value) {
    let values = php::wp_slash(values.clone());
    if let Value::Array(a) = &values {
        for (k, v) in a.iter() {
            let name = match k {
                php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                php::Key::Int(n) => n.to_string(),
            };
            meta::update_metadata(cx, ty, id.to_int(), &name, v.clone(), s(""));
        }
    }
}

/// `update_value( $object_id, $field, $value )`.
pub fn update_value<C: ScfContext>(
    cx: &mut C,
    ty: MetaType,
    id: &Value,
    field: &Value,
    value: Value,
) -> Value {
    meta::update_metadata(
        cx,
        ty,
        id.to_int(),
        &php::at_str(field, "name"),
        value,
        s(""),
    )
}

/// `update_reference( $object_id, $field_name, $value )`.
pub fn update_reference<C: ScfContext>(
    cx: &mut C,
    ty: MetaType,
    id: &Value,
    name: &str,
    value: &str,
) -> Value {
    meta::update_metadata(
        cx,
        ty,
        id.to_int(),
        &format!("{REFERENCE_PREFIX}{name}"),
        s(value),
        s(""),
    )
}

/// `delete_value( $object_id, $field )`.
pub fn delete_value<C: ScfContext>(cx: &mut C, ty: MetaType, id: &Value, field: &Value) -> bool {
    meta::delete_metadata(
        cx,
        ty,
        id.to_int(),
        &php::at_str(field, "name"),
        s(""),
        false,
    )
}

/// `delete_reference( $object_id, $field_name )`.
pub fn delete_reference<C: ScfContext>(cx: &mut C, ty: MetaType, id: &Value, name: &str) -> bool {
    meta::delete_metadata(
        cx,
        ty,
        id.to_int(),
        &format!("{REFERENCE_PREFIX}{name}"),
        s(""),
        false,
    )
}
