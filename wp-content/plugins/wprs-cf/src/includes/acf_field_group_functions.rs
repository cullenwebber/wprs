//! includes/acf-field-group-functions.php.

use super::acf_internal_post_type_functions as ipt;
use super::locations::{acf_get_location_screen, acf_match_location_rule};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

const PT: &str = "acf-field-group";

/// `acf_get_field_group( $id )`.
pub fn acf_get_field_group<C: ScfContext>(cx: &mut C, id: &Value) -> Value {
    ipt::acf_get_internal_post_type(cx, id, PT)
}

/// `acf_get_raw_field_group( $id )`.
pub fn acf_get_raw_field_group<C: ScfContext>(cx: &mut C, id: &Value) -> Value {
    ipt::acf_get_raw_internal_post_type(cx, id, PT)
}

/// `acf_is_field_group_key( $id )`.
pub fn acf_is_field_group_key<C: ScfContext>(cx: &mut C, id: &Value) -> bool {
    ipt::acf_is_internal_post_type_key(cx, id, PT)
}

/// `acf_validate_field_group( $field_group )`.
pub fn acf_validate_field_group<C: ScfContext>(cx: &mut C, group: Value) -> Value {
    ipt::acf_validate_internal_post_type(cx, group, PT)
}

/// `acf_get_field_groups( $filter )`.
pub fn acf_get_field_groups<C: ScfContext>(cx: &mut C, filter: &Value) -> Value {
    ipt::acf_get_internal_post_type_posts(cx, PT, filter)
}

/// `acf_get_raw_field_groups()`.
pub fn acf_get_raw_field_groups<C: ScfContext>(cx: &mut C) -> Value {
    ipt::acf_get_raw_internal_post_type_posts(cx, PT)
}

/// `acf_filter_field_groups( $field_groups, $args )`.
pub fn acf_filter_field_groups<C: ScfContext>(cx: &mut C, groups: &Value, args: &Value) -> Value {
    ipt::acf_filter_internal_post_type_posts(cx, groups, args, PT)
}

/// `acf_get_field_group_visibility( $field_group, $args )`.
pub fn acf_get_field_group_visibility<C: ScfContext>(
    cx: &mut C,
    group: &Value,
    args: &Value,
) -> bool {
    if !php::at(group, "active").to_bool() {
        return false;
    }
    let location = php::at(group, "location");
    if location.to_bool() {
        let screen = acf_get_location_screen(cx, args);
        for rules in php::values(&location) {
            if php::empty(&rules) {
                continue;
            }
            let mut matched = true;
            for rule in php::values(&rules) {
                if !acf_match_location_rule(cx, &rule, &screen, group) {
                    matched = false;
                    break;
                }
            }
            if matched {
                return true;
            }
        }
    }
    false
}

/// `acf_update_field_group( $field_group )`.
pub fn acf_update_field_group<C: ScfContext>(cx: &mut C, group: Value) -> Value {
    ipt::acf_update_internal_post_type(cx, group, PT)
}

/// `acf_flush_field_group_cache( $field_group )`.
pub fn acf_flush_field_group_cache<C: ScfContext>(cx: &mut C, group: &Value) {
    ipt::acf_flush_internal_post_type_cache(cx, group, PT);
}

/// `acf_delete_field_group( $id )`.
pub fn acf_delete_field_group<C: ScfContext>(cx: &mut C, id: &Value) -> bool {
    ipt::acf_delete_internal_post_type(cx, id, PT)
}

/// `acf_trash_field_group( $id )`.
pub fn acf_trash_field_group<C: ScfContext>(cx: &mut C, id: &Value) -> bool {
    ipt::acf_trash_internal_post_type(cx, id, PT)
}

/// `acf_untrash_field_group( $id )`.
pub fn acf_untrash_field_group<C: ScfContext>(cx: &mut C, id: &Value) -> bool {
    ipt::acf_untrash_internal_post_type(cx, id, PT)
}

/// `acf_is_field_group( $field_group )`.
pub fn acf_is_field_group(group: &Value) -> bool {
    ipt::acf_is_internal_post_type(group, PT)
}

/// `acf_duplicate_field_group( $id, $new_post_id )`.
pub fn acf_duplicate_field_group<C: ScfContext>(cx: &mut C, id: &Value, new_post_id: i64) -> Value {
    ipt::acf_duplicate_internal_post_type(cx, id, new_post_id, PT)
}

/// `acf_update_field_group_active_status( $id, $activate )`.
pub fn acf_update_field_group_active_status<C: ScfContext>(
    cx: &mut C,
    id: &Value,
    activate: bool,
) -> bool {
    ipt::acf_update_internal_post_type_active_status(cx, id, activate, PT)
}

/// `acf_get_field_group_style( $field_group )`.
pub fn acf_get_field_group_style<C: ScfContext>(cx: &mut C, group: &Value) -> Value {
    const ELEMENTS: [(&str, &str); 15] = [
        ("permalink", "#edit-slug-box"),
        ("the_content", "#postdivrich"),
        ("excerpt", "#postexcerpt"),
        ("custom_fields", "#postcustom"),
        ("discussion", "#commentstatusdiv"),
        ("comments", "#commentsdiv"),
        ("slug", "#slugdiv"),
        ("author", "#authordiv"),
        ("format", "#formatdiv"),
        ("page_attributes", "#pageparentdiv"),
        ("featured_image", "#postimagediv"),
        ("revisions", "#revisionsdiv"),
        ("categories", "#categorydiv"),
        ("tags", "#tagsdiv-post_tag"),
        ("send-trackbacks", "#trackbacksdiv"),
    ];
    let mut style = String::new();
    let hide_on_screen = php::at(group, "hide_on_screen");
    if php::is_array(&hide_on_screen) {
        let mut hide = Vec::new();
        for k in php::values(&hide_on_screen) {
            let k = php::str_of(&k);
            if let Some((_, id)) = ELEMENTS.iter().find(|(name, _)| *name == k) {
                hide.push(id.to_string());
                hide.push(format!("#screen-meta label[for={}-hide]", &id[1..]));
            }
        }
        style = format!("{} {{display: none;}}", hide.join(", "));
    }
    wprs_hooks::apply_filters(
        cx,
        "acf/get_field_group_style",
        s(&style),
        std::slice::from_ref(group),
    )
}

/// `acf_get_field_group_edit_link( $post_id )`.
pub fn acf_get_field_group_edit_link<C: ScfContext>(cx: &mut C, post_id: &Value) -> String {
    ipt::acf_get_internal_post_type_edit_link(cx, post_id, PT)
}

/// `acf_prepare_field_group_for_export( $field_group )`.
pub fn acf_prepare_field_group_for_export<C: ScfContext>(cx: &mut C, group: Value) -> Value {
    ipt::acf_prepare_internal_post_type_for_export(cx, group, PT)
}

/// `acf_prepare_field_group_for_import( $field_group )`.
pub fn acf_prepare_field_group_for_import<C: ScfContext>(cx: &mut C, group: Value) -> Value {
    ipt::acf_prepare_internal_post_type_for_import(cx, group, PT)
}

/// `acf_import_field_group( $field_group )`.
pub fn acf_import_field_group<C: ScfContext>(cx: &mut C, group: Value) -> Value {
    ipt::acf_import_internal_post_type(cx, group, PT)
}

/// `acf_field_group_has_location_type( $post_id, $location )`.
pub fn acf_field_group_has_location_type<C: ScfContext>(
    cx: &mut C,
    post_id: i64,
    location: &str,
) -> bool {
    if post_id == 0 || location.is_empty() {
        return false;
    }
    let group = acf_get_field_group(cx, &Value::Int(post_id));
    if php::empty_at(&group, "location") {
        return false;
    }
    php::values(&php::at(&group, "location"))
        .iter()
        .any(|rules| {
            php::values(rules)
                .iter()
                .any(|r| php::identical(&php::at(r, "param"), &s(location)))
        })
}

/// `acf_get_field_group_title( $field_group )`.
pub fn acf_get_field_group_title<C: ScfContext>(cx: &mut C, group: &Value) -> Value {
    let group = if php::is_numeric(group) {
        acf_get_field_group(cx, group)
    } else {
        group.clone()
    };
    let mut title = String::new();
    for k in ["title", "display_title"] {
        let v = php::at(&group, k);
        if v.to_bool() && php::is_string(&v) {
            title = php::str_of(&v);
        }
    }
    let escaped = wprs_formatting::escaping::esc_html(cx, title.as_bytes())
        .map(|v| php::str_of(&v))
        .unwrap_or(title);
    wprs_hooks::apply_filters(cx, "acf/get_field_group_title", s(&escaped), &[group])
}
