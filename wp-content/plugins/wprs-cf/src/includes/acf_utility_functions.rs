//! includes/acf-utility-functions.php: stores and `acf_include`.

use std::collections::HashMap;

use super::class_acf_data::AcfData;
use crate::wp::{ScfContext, state};

/// `global $acf_stores`.
#[derive(Debug, Default)]
pub struct Stores {
    pub stores: HashMap<String, AcfData>,
}

/// `acf_register_store( $name )` (replaces an existing store, as PHP does).
pub fn acf_register_store<'a, C: ScfContext>(cx: &'a mut C, name: &str) -> &'a mut AcfData {
    let stores = &mut state::get::<C, Stores>(cx).stores;
    stores.insert(name.to_string(), AcfData::default());
    stores.get_mut(name).expect("just inserted")
}

/// `acf_get_store( $name )`.
pub fn acf_get_store<'a, C: ScfContext>(cx: &'a mut C, name: &str) -> Option<&'a mut AcfData> {
    state::get::<C, Stores>(cx).stores.get_mut(name)
}

/// `acf_get_store( $name )` for a store SCF always registers at load; an
/// unregistered name gets a fresh store rather than PHP's fatal error.
pub fn store<'a, C: ScfContext>(cx: &'a mut C, name: &str) -> &'a mut AcfData {
    state::get::<C, Stores>(cx)
        .stores
        .entry(name.to_string())
        .or_default()
}

/// `acf_uniqid( $prefix )`: `uniqid()`'s hex time format.
pub fn uniqid<C: ScfContext>(cx: &mut C, prefix: &str) -> String {
    #[derive(Default)]
    struct Last(u64);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0);
    let last = state::get::<C, Last>(cx);
    let t = now.max(last.0 + 1);
    last.0 = t;
    format!("{prefix}{:08x}{:05x}", t / 1_000_000, t % 1_000_000)
}

/// `acf_get_url( $filename )`.
pub fn acf_get_url<C: ScfContext>(cx: &mut C, filename: &str) -> String {
    let base = crate::wp::php::str_of(&super::api::api_helpers::acf_get_setting(
        cx,
        "url",
        crate::wp::php::Value::Null,
    ));
    format!("{base}{}", filename.trim_start_matches('/'))
}
