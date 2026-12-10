//! includes/post-types/class-acf-taxonomy.php: `ACF_Taxonomy`.

use super::super::class_acf_internal_post_type::{self as base, PostTypeDef};
use crate::includes::api::api_helpers::acf_get_setting;
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, post, taxonomy};

fn settings() -> PhpArray {
    php::as_array(&php::assoc([
        ("ID", Value::Int(0)),
        ("key", s("")),
        ("title", s("")),
        ("menu_order", Value::Int(0)),
        ("active", Value::Bool(true)),
        ("taxonomy", s("")),
        ("object_type", php::empty_array()),
        ("advanced_configuration", Value::Int(0)),
        ("import_source", s("")),
        ("import_date", s("")),
        (
            "labels",
            php::assoc([
                ("singular_name", s("")),
                ("name", s("")),
                ("menu_name", s("")),
                ("search_items", s("")),
                ("popular_items", s("")),
                ("all_items", s("")),
                ("parent_item", s("")),
                ("parent_item_colon", s("")),
                ("name_field_description", s("")),
                ("slug_field_description", s("")),
                ("parent_field_description", s("")),
                ("desc_field_description", s("")),
                ("edit_item", s("")),
                ("view_item", s("")),
                ("update_item", s("")),
                ("add_new_item", s("")),
                ("new_item_name", s("")),
                ("separate_items_with_commas", s("")),
                ("add_or_remove_items", s("")),
                ("choose_from_most_used", s("")),
                ("not_found", s("")),
                ("no_terms", s("")),
                ("filter_by_item", s("")),
                ("items_list_navigation", s("")),
                ("items_list", s("")),
                ("most_used", s("")),
                ("back_to_items", s("")),
                ("item_link", s("")),
                ("item_link_description", s("")),
            ]),
        ),
        ("description", s("")),
        (
            "capabilities",
            php::assoc([
                ("manage_terms", s("manage_categories")),
                ("edit_terms", s("manage_categories")),
                ("delete_terms", s("manage_categories")),
                ("assign_terms", s("edit_posts")),
            ]),
        ),
        ("public", Value::Bool(true)),
        ("publicly_queryable", Value::Bool(true)),
        ("hierarchical", Value::Bool(false)),
        ("show_ui", Value::Bool(true)),
        ("show_in_menu", Value::Bool(true)),
        ("show_in_nav_menus", Value::Bool(true)),
        ("show_in_rest", Value::Bool(true)),
        ("rest_base", s("")),
        ("rest_namespace", s("wp/v2")),
        ("rest_controller_class", s("WP_REST_Terms_Controller")),
        ("show_tagcloud", Value::Bool(true)),
        ("show_in_quick_edit", Value::Bool(true)),
        ("show_admin_column", Value::Bool(false)),
        (
            "rewrite",
            php::assoc([
                ("permalink_rewrite", s("taxonomy_key")),
                ("slug", s("")),
                ("with_front", Value::Bool(true)),
                ("rewrite_hierarchical", Value::Bool(false)),
            ]),
        ),
        ("query_var", s("taxonomy_key")),
        ("query_var_name", s("")),
        (
            "default_term",
            php::assoc([
                ("default_term_enabled", Value::Bool(false)),
                ("default_term_name", s("")),
                ("default_term_slug", s("")),
                ("default_term_description", s("")),
            ]),
        ),
        ("sort", Value::Null),
        ("meta_box", s("default")),
        ("meta_box_cb", s("")),
        ("meta_box_sanitize_cb", s("")),
        ("enable_acf_abilities", Value::Bool(true)),
        ("ai_description", s("")),
    ]))
}

pub static DEF: PostTypeDef = PostTypeDef {
    post_type: "acf-taxonomy",
    post_key_prefix: "taxonomy_",
    cache_key: "acf_get_taxonomy_post:key:",
    cache_key_plural: "acf_get_taxonomy_posts",
    hook_name: "taxonomy",
    hook_name_plural: "taxonomies",
    store: "taxonomies",
    settings,
};

/// `ACF_Taxonomy::__construct()`.
pub fn construct<C: ScfContext>(cx: &mut C) {
    base::construct(cx, &DEF);
}

/// `ACF_Taxonomy::register_post_type()`.
pub fn register_post_type<C: ScfContext>(cx: &mut C) {
    let cap = acf_get_setting(cx, "capability", Value::Null);
    let args = php::assoc([
        (
            "labels",
            php::assoc([
                ("name", s("Taxonomies")),
                ("singular_name", s("Taxonomies")),
                ("add_new", s("Add New")),
                ("add_new_item", s("Add New Taxonomy")),
                ("edit_item", s("Edit Taxonomy")),
                ("new_item", s("New Taxonomy")),
                ("view_item", s("View Taxonomy")),
                ("search_items", s("Search Taxonomies")),
                ("not_found", s("No Taxonomies found")),
                ("not_found_in_trash", s("No Taxonomies found in Trash")),
            ]),
        ),
        ("public", Value::Bool(false)),
        ("hierarchical", Value::Bool(true)),
        ("show_ui", Value::Bool(true)),
        ("show_in_menu", Value::Bool(false)),
        ("_builtin", Value::Bool(false)),
        ("capability_type", s("post")),
        (
            "capabilities",
            php::assoc([
                ("edit_post", cap.clone()),
                ("delete_post", cap.clone()),
                ("edit_posts", cap.clone()),
                ("delete_posts", cap),
            ]),
        ),
        ("supports", Value::Bool(false)),
        ("rewrite", Value::Bool(false)),
        ("query_var", Value::Bool(false)),
    ]);
    post::register_post_type(cx, "acf-taxonomy", &args);
}

/// Register all active SCF-managed custom taxonomies with WordPress.
pub fn register_custom_taxonomies<C: ScfContext>(cx: &mut C) -> usize {
    register_custom_taxonomies_collect(cx).len()
}

/// Register all active SCF-managed custom taxonomies and return `(slug, object_type, args)` entries.
pub fn register_custom_taxonomies_collect<C: ScfContext>(
    cx: &mut C,
) -> Vec<(String, Value, Value)> {
    let taxes = base::get_posts(cx, &DEF, &php::assoc([("active", Value::Bool(true))]));
    let mut registered = Vec::new();
    for tax in php::values(&taxes) {
        let slug = php::at_str(&tax, "taxonomy");
        if slug.is_empty() || taxonomy::taxonomy_exists(cx, &slug) {
            continue;
        }
        let obj_types = php::at(&tax, "object_type");
        cx.host_register_taxonomy(&slug, &obj_types, &tax);
        registered.push((slug, obj_types, tax));
    }
    registered
}
