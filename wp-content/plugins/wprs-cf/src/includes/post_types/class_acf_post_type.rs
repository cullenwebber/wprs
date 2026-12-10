//! includes/post-types/class-acf-post-type.php: `ACF_Post_Type`.

use super::super::class_acf_internal_post_type::{self as base, PostTypeDef};
use crate::includes::api::api_helpers::acf_get_setting;
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, post};

fn settings() -> PhpArray {
    php::as_array(&php::assoc([
        ("ID", Value::Int(0)),
        ("key", s("")),
        ("title", s("")),
        ("menu_order", Value::Int(0)),
        ("active", Value::Bool(true)),
        ("post_type", s("")),
        ("advanced_configuration", Value::Bool(false)),
        ("import_source", s("")),
        ("import_date", s("")),
        ("enable_acf_abilities", Value::Bool(true)),
        ("ai_description", s("")),
        (
            "labels",
            php::assoc([
                ("name", s("")),
                ("singular_name", s("")),
                ("menu_name", s("")),
                ("all_items", s("")),
                ("add_new", s("")),
                ("add_new_item", s("")),
                ("edit_item", s("")),
                ("new_item", s("")),
                ("view_item", s("")),
                ("view_items", s("")),
                ("search_items", s("")),
                ("not_found", s("")),
                ("not_found_in_trash", s("")),
                ("parent_item_colon", s("")),
                ("archives", s("")),
                ("attributes", s("")),
                ("featured_image", s("")),
                ("set_featured_image", s("")),
                ("remove_featured_image", s("")),
                ("use_featured_image", s("")),
                ("insert_into_item", s("")),
                ("uploaded_to_this_item", s("")),
                ("filter_items_list", s("")),
                ("filter_by_date", s("")),
                ("items_list_navigation", s("")),
                ("items_list", s("")),
                ("item_published", s("")),
                ("item_published_privately", s("")),
                ("item_reverted_to_draft", s("")),
                ("item_scheduled", s("")),
                ("item_updated", s("")),
                ("item_link", s("")),
                ("item_link_description", s("")),
            ]),
        ),
        ("description", s("")),
        ("public", Value::Bool(true)),
        ("hierarchical", Value::Bool(false)),
        ("exclude_from_search", Value::Bool(false)),
        ("publicly_queryable", Value::Bool(true)),
        ("show_ui", Value::Bool(true)),
        ("show_in_menu", Value::Bool(true)),
        ("admin_menu_parent", s("")),
        ("show_in_admin_bar", Value::Bool(true)),
        ("show_in_nav_menus", Value::Bool(true)),
        ("show_in_rest", Value::Bool(true)),
        ("rest_base", s("")),
        ("rest_namespace", s("wp/v2")),
        ("rest_controller_class", s("WP_REST_Posts_Controller")),
        ("menu_position", Value::Null),
        ("menu_icon", s("")),
        ("rename_capabilities", Value::Bool(false)),
        ("singular_capability_name", s("post")),
        ("plural_capability_name", s("posts")),
        (
            "supports",
            php::list([s("title"), s("editor"), s("thumbnail"), s("custom-fields")]),
        ),
        ("taxonomies", php::empty_array()),
        ("has_archive", Value::Bool(false)),
        ("has_archive_slug", s("")),
        (
            "rewrite",
            php::assoc([
                ("permalink_rewrite", s("post_type_key")),
                ("slug", s("")),
                ("feeds", Value::Bool(false)),
                ("pages", Value::Bool(true)),
                ("with_front", Value::Bool(true)),
            ]),
        ),
        ("query_var", s("post_type_key")),
        ("query_var_name", s("")),
        ("can_export", Value::Bool(true)),
        ("delete_with_user", Value::Bool(false)),
        ("register_meta_box_cb", s("")),
        ("enter_title_here", s("")),
    ]))
}

pub static DEF: PostTypeDef = PostTypeDef {
    post_type: "acf-post-type",
    post_key_prefix: "post_type_",
    cache_key: "acf_get_post_type_post:key:",
    cache_key_plural: "acf_get_post_type_posts",
    hook_name: "post_type",
    hook_name_plural: "post_types",
    store: "post-types",
    settings,
};

/// `ACF_Post_Type::__construct()`.
pub fn construct<C: ScfContext>(cx: &mut C) {
    base::construct(cx, &DEF);
}

/// `ACF_Post_Type::register_post_type()`.
pub fn register_post_type<C: ScfContext>(cx: &mut C) {
    let cap = acf_get_setting(cx, "capability", Value::Null);
    let args = php::assoc([
        (
            "labels",
            php::assoc([
                ("name", s("Post Types")),
                ("singular_name", s("Post Type")),
                ("add_new", s("Add New")),
                ("add_new_item", s("Add New Post Type")),
                ("edit_item", s("Edit Post Type")),
                ("new_item", s("New Post Type")),
                ("view_item", s("View Post Type")),
                ("search_items", s("Search Post Types")),
                ("not_found", s("No Post Types found")),
                ("not_found_in_trash", s("No Post Types found in Trash")),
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
    post::register_post_type(cx, "acf-post-type", &args);
}

/// Register all active SCF-managed custom post types with WordPress.
pub fn register_custom_post_types<C: ScfContext>(cx: &mut C) -> usize {
    register_custom_post_types_collect(cx).len()
}

/// Register all active SCF-managed custom post types and return the registered `(slug, args)` list.
pub fn register_custom_post_types_collect<C: ScfContext>(cx: &mut C) -> Vec<(String, Value)> {
    let posts = base::get_posts(cx, &DEF, &php::assoc([("active", Value::Bool(true))]));
    let mut registered = Vec::new();
    for pt in php::values(&posts) {
        let slug = php::at_str(&pt, "post_type");
        if slug.is_empty() || post::post_type_exists(cx, &slug) {
            continue;
        }
        post::register_post_type(cx, &slug, &pt);
        registered.push((slug, pt));
    }
    registered
}
