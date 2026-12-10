//! includes/acf-internal-post-type-functions.php.
//!
//! `acf_get_internal_post_type_instance()` looks a post type up in
//! [`INTERNAL_POST_TYPES`]; each lane porting a subclass adds its one line.

use super::class_acf_internal_post_type::{self as base, PostTypeDef};
use super::post_types::{
    class_acf_field_group, class_acf_post_type, class_acf_taxonomy, class_acf_ui_options_page,
};
use crate::wp::ScfContext;
use crate::wp::php::Value;

/// Registered `ACF_Internal_Post_Type` subclasses.
pub static INTERNAL_POST_TYPES: &[&PostTypeDef] = &[
    &class_acf_field_group::DEF,
    &class_acf_post_type::DEF,
    &class_acf_taxonomy::DEF,
    &class_acf_ui_options_page::DEF,
];

/// `acf_get_internal_post_type_instance( $post_type )`.
pub fn instance(post_type: &str) -> Option<&'static PostTypeDef> {
    INTERNAL_POST_TYPES
        .iter()
        .copied()
        .find(|d| d.post_type == post_type)
}

/// `acf_get_internal_post_type( $id, $post_type )`.
pub fn acf_get_internal_post_type<C: ScfContext>(cx: &mut C, id: &Value, post_type: &str) -> Value {
    instance(post_type).map_or(Value::Bool(false), |d| base::get_post(cx, d, id))
}

/// `acf_get_raw_internal_post_type( $id, $post_type )`.
pub fn acf_get_raw_internal_post_type<C: ScfContext>(
    cx: &mut C,
    id: &Value,
    post_type: &str,
) -> Value {
    instance(post_type).map_or(Value::Bool(false), |d| base::get_raw_post(cx, d, id))
}

/// `acf_is_internal_post_type_key( $id, $post_type )`.
pub fn acf_is_internal_post_type_key<C: ScfContext>(
    cx: &mut C,
    id: &Value,
    post_type: &str,
) -> bool {
    instance(post_type).is_some_and(|d| base::is_post_key(cx, d, id))
}

/// `acf_validate_internal_post_type( $post, $post_type )`.
pub fn acf_validate_internal_post_type<C: ScfContext>(
    cx: &mut C,
    post: Value,
    post_type: &str,
) -> Value {
    instance(post_type).map_or(Value::Bool(false), |d| base::validate_post(cx, d, post))
}

/// `acf_translate_internal_post_type( $post, $post_type )`.
pub fn acf_translate_internal_post_type<C: ScfContext>(
    cx: &mut C,
    post: Value,
    post_type: &str,
) -> Value {
    match instance(post_type) {
        Some(d) => base::translate_post(cx, d, post),
        None => post,
    }
}

/// `acf_get_internal_post_type_posts( $post_type, $filter )`.
pub fn acf_get_internal_post_type_posts<C: ScfContext>(
    cx: &mut C,
    post_type: &str,
    filter: &Value,
) -> Value {
    instance(post_type).map_or_else(crate::wp::php::empty_array, |d| {
        base::get_posts(cx, d, filter)
    })
}

/// `acf_get_raw_internal_post_type_posts( $post_type )`.
pub fn acf_get_raw_internal_post_type_posts<C: ScfContext>(cx: &mut C, post_type: &str) -> Value {
    instance(post_type).map_or_else(crate::wp::php::empty_array, |d| base::get_raw_posts(cx, d))
}

/// `acf_filter_internal_post_type_posts( $posts, $args, $post_type )`.
pub fn acf_filter_internal_post_type_posts<C: ScfContext>(
    cx: &mut C,
    posts: &Value,
    args: &Value,
    post_type: &str,
) -> Value {
    instance(post_type).map_or_else(crate::wp::php::empty_array, |d| {
        base::filter_posts(cx, d, posts, args)
    })
}

/// `acf_update_internal_post_type( $post, $post_type )`.
pub fn acf_update_internal_post_type<C: ScfContext>(
    cx: &mut C,
    post: Value,
    post_type: &str,
) -> Value {
    match instance(post_type) {
        Some(d) => base::update_post(cx, d, post),
        None => post,
    }
}

/// `acf_flush_internal_post_type_cache( $post, $post_type )`.
pub fn acf_flush_internal_post_type_cache<C: ScfContext>(
    cx: &mut C,
    post: &Value,
    post_type: &str,
) {
    if let Some(d) = instance(post_type) {
        base::flush_post_cache(cx, d, post);
    }
}

/// `acf_delete_internal_post_type( $id, $post_type )`.
pub fn acf_delete_internal_post_type<C: ScfContext>(
    cx: &mut C,
    id: &Value,
    post_type: &str,
) -> bool {
    instance(post_type).is_some_and(|d| base::delete_post(cx, d, id))
}

/// `acf_trash_internal_post_type( $id, $post_type )`.
pub fn acf_trash_internal_post_type<C: ScfContext>(
    cx: &mut C,
    id: &Value,
    post_type: &str,
) -> bool {
    instance(post_type).is_some_and(|d| base::trash_post(cx, d, id))
}

/// `acf_untrash_internal_post_type( $id, $post_type )`.
pub fn acf_untrash_internal_post_type<C: ScfContext>(
    cx: &mut C,
    id: &Value,
    post_type: &str,
) -> bool {
    instance(post_type).is_some_and(|d| base::untrash_post(cx, d, id))
}

/// `acf_is_internal_post_type( $post, $post_type )`.
pub fn acf_is_internal_post_type(post: &Value, post_type: &str) -> bool {
    instance(post_type).is_some() && base::is_post(post)
}

/// `acf_duplicate_internal_post_type( $id, $new_post_id, $post_type )`.
pub fn acf_duplicate_internal_post_type<C: ScfContext>(
    cx: &mut C,
    id: &Value,
    new_post_id: i64,
    post_type: &str,
) -> Value {
    let Some(d) = instance(post_type) else {
        return Value::Bool(false);
    };
    super::acf_wp_functions::acf_skip_internal_post_sanitization(cx, |cx| {
        base::duplicate_post(cx, d, id, new_post_id)
    })
}

/// `acf_update_internal_post_type_active_status( $id, $activate, $post_type )`.
pub fn acf_update_internal_post_type_active_status<C: ScfContext>(
    cx: &mut C,
    id: &Value,
    activate: bool,
    post_type: &str,
) -> bool {
    let Some(d) = instance(post_type) else {
        return false;
    };
    super::acf_wp_functions::acf_skip_internal_post_sanitization(cx, |cx| {
        base::update_post_active_status(cx, d, id, activate)
    })
}

/// `acf_get_internal_post_type_edit_link( $post_id, $post_type )`.
pub fn acf_get_internal_post_type_edit_link<C: ScfContext>(
    cx: &mut C,
    post_id: &Value,
    post_type: &str,
) -> String {
    if instance(post_type).is_some() {
        base::get_post_edit_link(cx, post_id)
    } else {
        String::new()
    }
}

/// `acf_prepare_internal_post_type_for_export( $post, $post_type )`.
pub fn acf_prepare_internal_post_type_for_export<C: ScfContext>(
    cx: &mut C,
    post: Value,
    post_type: &str,
) -> Value {
    match instance(post_type) {
        Some(d) => base::prepare_post_for_export(cx, d, post),
        None => post,
    }
}

/// `acf_prepare_internal_post_type_for_import( $post, $post_type )`.
pub fn acf_prepare_internal_post_type_for_import<C: ScfContext>(
    cx: &mut C,
    post: Value,
    post_type: &str,
) -> Value {
    match instance(post_type) {
        Some(d) => base::prepare_post_for_import(cx, d, post),
        None => post,
    }
}

/// `acf_import_internal_post_type( $post, $post_type )`.
pub fn acf_import_internal_post_type<C: ScfContext>(
    cx: &mut C,
    post: Value,
    post_type: &str,
) -> Value {
    match instance(post_type) {
        Some(d) => base::import_post(cx, d, post),
        None => post,
    }
}

/// `acf_determine_internal_post_type( $key )`.
pub fn acf_determine_internal_post_type<C: ScfContext>(
    cx: &mut C,
    key: &Value,
) -> Option<&'static str> {
    let registered = super::acf_wp_functions::acf_get_internal_post_types(cx);
    registered
        .iter()
        .filter_map(|t| instance(t))
        .find(|d| base::is_post_key(cx, d, key))
        .map(|d| d.post_type)
}
