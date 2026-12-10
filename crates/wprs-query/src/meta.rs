//! wp-includes/meta.php read functions over the request's meta cache:
//! `get_metadata_raw`, `get_metadata`, `get_metadata_default` and
//! `metadata_exists`. Writes are `wprs_model::meta`. Stored values decode
//! with the SPEC §5.3 reader (`decode_stored`), wprs's `maybe_unserialize`.
//! The registered-meta default (`filter_default_metadata`) is not hooked:
//! wprs has no `register_meta` defaults yet.

use crate::cache::{MetaGroup, get_meta_all, update_meta_cache};
use crate::{QueryContext, QueryError};
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value, decode_stored};

/// The meta cache group of a core meta type (`post`, `comment`, `term`,
/// `user`); other types have no table in wprs.
pub fn meta_group(meta_type: &str) -> Option<MetaGroup> {
    Some(match meta_type {
        "post" => MetaGroup::Post,
        "comment" => MetaGroup::Comment,
        "term" => MetaGroup::Term,
        "user" => MetaGroup::User,
        _ => return None,
    })
}

fn short_circuit<C: QueryContext>(
    ctx: &mut C,
    meta_type: &str,
    object_id: i64,
    meta_key: &str,
    single: bool,
) -> Value {
    apply_filters(
        ctx,
        &format!("get_{meta_type}_metadata"),
        Value::Null,
        &[
            Value::Int(object_id),
            Value::String(meta_key.as_bytes().to_vec()),
            Value::Bool(single),
            Value::String(meta_type.as_bytes().to_vec()),
        ],
    )
}

/// `get_metadata_raw( $meta_type, $object_id, $meta_key, $single )`: false
/// for an invalid object ID, null when the key has no rows. With an empty
/// key it returns every key's raw (still stored) values.
pub fn get_metadata_raw<C: QueryContext>(
    ctx: &mut C,
    meta_type: &str,
    object_id: i64,
    meta_key: &str,
    single: bool,
) -> Result<Value, QueryError> {
    if meta_type.is_empty() || object_id <= 0 {
        return Ok(Value::Bool(false));
    }
    let check = short_circuit(ctx, meta_type, object_id, meta_key, single);
    if !matches!(check, Value::Null) {
        // `if ( $single && is_array( $check ) ) return $check[0];`
        if single && let Value::Array(list) = &check {
            return Ok(list.get(&Key::Int(0)).cloned().unwrap_or(Value::Null));
        }
        return Ok(check);
    }
    let Some(group) = meta_group(meta_type) else {
        return Ok(Value::Null);
    };
    let entries = get_meta_all(ctx, group, object_id)?;
    if meta_key.is_empty() {
        let mut all = PhpArray::new();
        for (key, value) in entries {
            let key = Key::from_bytes(key);
            let mut list = match all.get(&key) {
                Some(Value::Array(list)) => list.clone(),
                _ => PhpArray::new(),
            };
            list.insert(Key::Int(list.len() as i64), Value::String(value));
            all.insert(key, Value::Array(list));
        }
        return Ok(Value::Array(all));
    }
    let mut values = entries
        .into_iter()
        .filter(|(key, _)| key.as_slice() == meta_key.as_bytes())
        .map(|(_, value)| decode_stored(&value))
        .peekable();
    if values.peek().is_none() {
        return Ok(Value::Null);
    }
    if single {
        return Ok(values.next().unwrap_or(Value::Null));
    }
    let mut list = PhpArray::new();
    for value in values {
        list.insert(Key::Int(list.len() as i64), value);
    }
    Ok(Value::Array(list))
}

/// `get_metadata_default( $meta_type, $object_id, $meta_key, $single )`.
pub fn get_metadata_default<C: QueryContext>(
    ctx: &mut C,
    meta_type: &str,
    object_id: i64,
    meta_key: &str,
    single: bool,
) -> Value {
    let value = if single {
        Value::String(Vec::new())
    } else {
        Value::Array(PhpArray::new())
    };
    let value = apply_filters(
        ctx,
        &format!("default_{meta_type}_metadata"),
        value,
        &[
            Value::Int(object_id),
            Value::String(meta_key.as_bytes().to_vec()),
            Value::Bool(single),
            Value::String(meta_type.as_bytes().to_vec()),
        ],
    );
    // `if ( ! $single && ! wp_is_numeric_array( $value ) ) $value = array( $value );`
    let numeric =
        matches!(&value, Value::Array(list) if list.iter().all(|(k, _)| matches!(k, Key::Int(_))));
    if !single && !numeric {
        let mut list = PhpArray::new();
        list.insert(Key::Int(list.len() as i64), value);
        return Value::Array(list);
    }
    value
}

/// `get_metadata( $meta_type, $object_id, $meta_key, $single )`.
pub fn get_metadata<C: QueryContext>(
    ctx: &mut C,
    meta_type: &str,
    object_id: i64,
    meta_key: &str,
    single: bool,
) -> Result<Value, QueryError> {
    let value = get_metadata_raw(ctx, meta_type, object_id, meta_key, single)?;
    if !matches!(value, Value::Null) {
        return Ok(value);
    }
    Ok(get_metadata_default(
        ctx, meta_type, object_id, meta_key, single,
    ))
}

/// `metadata_exists( $meta_type, $object_id, $meta_key )`.
pub fn metadata_exists<C: QueryContext>(
    ctx: &mut C,
    meta_type: &str,
    object_id: i64,
    meta_key: &str,
) -> Result<bool, QueryError> {
    if meta_type.is_empty() || object_id <= 0 {
        return Ok(false);
    }
    let check = short_circuit(ctx, meta_type, object_id, meta_key, true);
    if !matches!(check, Value::Null) {
        return Ok(check.to_bool());
    }
    let Some(group) = meta_group(meta_type) else {
        return Ok(false);
    };
    update_meta_cache(ctx, group, &[object_id])?;
    Ok(get_meta_all(ctx, group, object_id)?
        .iter()
        .any(|(key, _)| key.as_slice() == meta_key.as_bytes()))
}
