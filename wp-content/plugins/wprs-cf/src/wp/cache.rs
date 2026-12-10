//! `wp_cache_get` / `wp_cache_set` / `wp_cache_delete` on the host object cache.

use super::php::Value;
use wprs_options::OptionsContext;

/// `wp_cache_get( $key, $group )`: `None` when not found (PHP's `false` + `$found`).
pub fn get<C: OptionsContext>(cx: &mut C, key: &str, group: &str) -> Option<Value> {
    let k = Value::String(key.as_bytes().to_vec());
    match cx.cache().get(&k, group.as_bytes(), false) {
        Ok(lookup) if lookup.found => Some(lookup.value),
        _ => None,
    }
}

/// `wp_cache_set( $key, $data, $group )`.
pub fn set<C: OptionsContext>(cx: &mut C, key: &str, data: Value, group: &str) {
    let k = Value::String(key.as_bytes().to_vec());
    let _ = cx.cache().set(&k, data, group.as_bytes(), 0);
}

/// `wp_cache_delete( $key, $group )`.
pub fn delete<C: OptionsContext>(cx: &mut C, key: &str, group: &str) {
    let k = Value::String(key.as_bytes().to_vec());
    let _ = cx.cache().delete(&k, group.as_bytes());
}
