//! includes/acf-helper-functions.php (core paths).

use super::acf_utility_functions::store;
use crate::wp::ScfContext;
use crate::wp::php::{self, PhpArray, Value, s};

/// `acf_cache_key( $key )`.
pub fn acf_cache_key<C: ScfContext>(cx: &mut C, key: &str) -> String {
    php::str_of(&wprs_hooks::apply_filters(
        cx,
        "acf/get_cache_key",
        s(key),
        &[s(key)],
    ))
}

/// `acf_enable_filter( $name )`.
pub fn acf_enable_filter<C: ScfContext>(cx: &mut C, name: &str) {
    store(cx, "filters").set(&s(name), Value::Bool(true));
}

/// `acf_disable_filter( $name )`.
pub fn acf_disable_filter<C: ScfContext>(cx: &mut C, name: &str) {
    store(cx, "filters").set(&s(name), Value::Bool(false));
}

/// `acf_is_filter_enabled( $name )`.
pub fn acf_is_filter_enabled<C: ScfContext>(cx: &mut C, name: &str) -> bool {
    store(cx, "filters").get(&s(name)).to_bool()
}

/// `acf_get_filters()`.
pub fn acf_get_filters<C: ScfContext>(cx: &mut C) -> PhpArray {
    store(cx, "filters").data.clone()
}

/// `acf_set_filters( $filters )`.
pub fn acf_set_filters<C: ScfContext>(cx: &mut C, filters: &PhpArray) {
    store(cx, "filters").set_all(filters);
}

/// `acf_disable_filters()`: all false, returns the previous state.
pub fn acf_disable_filters<C: ScfContext>(cx: &mut C) -> PhpArray {
    let prev = acf_get_filters(cx);
    let mut off = PhpArray::new();
    for (k, _) in prev.iter() {
        off.insert(k.clone(), Value::Bool(false));
    }
    acf_set_filters(cx, &off);
    prev
}

/// `acf_enable_filters( $filters )`.
pub fn acf_enable_filters<C: ScfContext>(cx: &mut C, filters: &PhpArray) -> PhpArray {
    let prev = acf_get_filters(cx);
    if !filters.is_empty() {
        acf_set_filters(cx, filters);
    } else {
        let mut on = PhpArray::new();
        for (k, _) in prev.iter() {
            on.insert(k.clone(), Value::Bool(true));
        }
        acf_set_filters(cx, &on);
    }
    prev
}

/// `acf_maybe_unserialize( $data )`: unserialize only serialized strings,
/// with `allowed_classes => false`.
pub fn acf_maybe_unserialize(data: &Value) -> Value {
    if let Value::String(b) = data
        && wprs_php::storage::is_serialized(b, true)
    {
        return wprs_php::storage::php_unserialize(&php::trim(b)).unwrap_or(Value::Bool(false));
    }
    data.clone()
}

/// `acf_slugify( $str, $glue )`.
pub fn acf_slugify<C: ScfContext>(cx: &mut C, text: &str, glue: &str) -> String {
    let unaccented = wprs_formatting::accents::remove_accents(text.as_bytes(), "en_US");
    let lowered = String::from_utf8_lossy(&unaccented).to_ascii_lowercase();
    let mut slug = String::new();
    for ch in lowered.chars() {
        if matches!(ch, '_' | '-' | '/' | ' ') {
            slug.push_str(glue);
        } else {
            slug.push(ch);
        }
    }
    let slug: String = slug
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || glue.contains(*c))
        .collect();
    php::str_of(&wprs_hooks::apply_filters(
        cx,
        "acf/slugify",
        s(&slug),
        &[s(text), s(glue)],
    ))
}
