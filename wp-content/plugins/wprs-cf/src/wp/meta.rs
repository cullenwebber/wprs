//! The `wp-includes/meta.php` functions SCF calls: `get_metadata`,
//! `get_metadata_raw`, `metadata_exists`, `add_metadata`, `update_metadata`
//! and `delete_metadata` for posts, terms, users and comments. Each is the
//! runtime's core port, reached through the plugin host (`PluginHost`), with
//! core's short-circuit filters, actions, unslashing, stored form and cache.

use super::ScfContext;
use super::php::{self, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetaType {
    Post,
    Term,
    User,
    Comment,
}

impl MetaType {
    pub fn name(self) -> &'static str {
        match self {
            Self::Post => "post",
            Self::Term => "term",
            Self::User => "user",
            Self::Comment => "comment",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "post" => Self::Post,
            "term" => Self::Term,
            "user" => Self::User,
            "comment" => Self::Comment,
            _ => return None,
        })
    }
}

/// `get_metadata_raw( $type, $id, $key, $single )`: `None` for PHP `null`.
pub fn get_metadata_raw<C: ScfContext>(
    cx: &mut C,
    ty: MetaType,
    id: i64,
    meta_key: &str,
    single: bool,
) -> Option<Value> {
    match cx.host_get_metadata_raw(ty.name(), id, meta_key, single) {
        Value::Null => None,
        value => Some(value),
    }
}

/// `get_metadata( $type, $id, $key, $single )`.
pub fn get_metadata<C: ScfContext>(
    cx: &mut C,
    ty: MetaType,
    id: i64,
    meta_key: &str,
    single: bool,
) -> Value {
    cx.host_get_metadata(ty.name(), id, meta_key, single)
}

/// `metadata_exists( $type, $id, $key )`.
pub fn metadata_exists<C: ScfContext>(cx: &mut C, ty: MetaType, id: i64, meta_key: &str) -> bool {
    cx.host_metadata_exists(ty.name(), id, meta_key)
}

/// `add_metadata()`. Returns the new meta ID, or 0 for PHP `false`.
pub fn add_metadata<C: ScfContext>(
    cx: &mut C,
    ty: MetaType,
    id: i64,
    meta_key: &str,
    meta_value: Value,
    unique: bool,
) -> i64 {
    match cx.host_add_metadata(ty.name(), id, meta_key, &meta_value, unique) {
        Value::Int(meta_id) => meta_id,
        other => php::intval(&other),
    }
}

/// `update_metadata()`. Returns the meta ID when it added a row, `true` when it
/// updated, `false` when nothing changed (PHP's `int|bool`).
pub fn update_metadata<C: ScfContext>(
    cx: &mut C,
    ty: MetaType,
    id: i64,
    meta_key: &str,
    meta_value: Value,
    prev_value: Value,
) -> Value {
    cx.host_update_metadata(ty.name(), id, meta_key, &meta_value, &prev_value)
}

/// `delete_metadata( $type, $id, $key, $value, $delete_all )`.
pub fn delete_metadata<C: ScfContext>(
    cx: &mut C,
    ty: MetaType,
    id: i64,
    meta_key: &str,
    meta_value: Value,
    delete_all: bool,
) -> bool {
    cx.host_delete_metadata(ty.name(), id, meta_key, &meta_value, delete_all)
}
