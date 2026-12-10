//! `get_option` / `update_option` / `delete_option`.

use super::ScfContext;
use super::php::Value;

/// `get_option( $name, $default )`.
pub fn get_option<C: ScfContext>(cx: &mut C, name: &str, default: Value) -> Value {
    wprs_options::get(cx, name, Some(default.clone())).unwrap_or(default)
}

/// `update_option( $name, $value, $autoload )`; `autoload` is PHP's `null` by default.
pub fn update_option<C: ScfContext>(cx: &mut C, name: &str, value: Value, autoload: Value) -> bool {
    let changed = wprs_options::update(cx, name, value, &autoload).unwrap_or(false);
    if changed {
        crate::secure_custom_fields::invalidate_boot_probe(cx);
    }
    changed
}

/// `delete_option( $name )`.
pub fn delete_option<C: ScfContext>(cx: &mut C, name: &str) -> bool {
    let deleted = wprs_options::delete(cx, name).unwrap_or(false);
    if deleted {
        crate::secure_custom_fields::invalidate_boot_probe(cx);
    }
    deleted
}
