//! includes/post-types/class-acf-ui-options-page.php: `ACF_UI_Options_Page`.

use super::super::class_acf_internal_post_type::{self as base, PostTypeDef};
use crate::includes::api::api_helpers::acf_get_setting;
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, post};

fn settings() -> PhpArray {
    php::as_array(&php::assoc([
        ("ID", Value::Int(0)),
        ("key", s("")),
        ("title", s("")),
        ("active", Value::Bool(true)),
        ("menu_order", Value::Int(0)),
        ("page_title", s("")),
        ("menu_slug", s("")),
        ("parent_slug", s("")),
        ("advanced_configuration", Value::Bool(false)),
        ("icon_url", s("")),
        ("menu_title", s("")),
        ("position", Value::Null),
        ("redirect", Value::Bool(false)),
        ("description", s("")),
        ("menu_icon", php::empty_array()),
        ("update_button", s("Update")),
        ("updated_message", s("Options Updated")),
        ("capability", s("edit_posts")),
        ("data_storage", s("options")),
        ("post_id", s("")),
        ("autoload", Value::Bool(false)),
    ]))
}

pub static DEF: PostTypeDef = PostTypeDef {
    post_type: "acf-ui-options-page",
    post_key_prefix: "ui_options_page_",
    cache_key: "acf_get_ui_options_page_post:key:",
    cache_key_plural: "acf_get_ui_options_page_posts",
    hook_name: "ui_options_page",
    hook_name_plural: "ui_options_pages",
    store: "ui-options-pages",
    settings,
};

/// `ACF_UI_Options_Page::__construct()`.
pub fn construct<C: ScfContext>(cx: &mut C) {
    base::construct(cx, &DEF);
}

/// `ACF_UI_Options_Page::register_post_type()`.
pub fn register_post_type<C: ScfContext>(cx: &mut C) {
    let cap = acf_get_setting(cx, "capability", Value::Null);
    let args = php::assoc([
        (
            "labels",
            php::assoc([
                ("name", s("Options Pages")),
                ("singular_name", s("Options Pages")),
                ("add_new", s("Add New")),
                ("add_new_item", s("Add New Options Page")),
                ("edit_item", s("Edit Options Page")),
                ("new_item", s("New Options Page")),
                ("view_item", s("View Options Page")),
                ("search_items", s("Search Options Pages")),
                ("not_found", s("No Options Pages found")),
                ("not_found_in_trash", s("No Options Pages found in Trash")),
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
    post::register_post_type(cx, "acf-ui-options-page", &args);
}

/// Register all active UI Options Pages with `acf_add_options_page()`.
pub fn register_ui_options_pages<C: ScfContext>(cx: &mut C) -> usize {
    let pages = base::get_posts(cx, &DEF, &php::assoc([("active", Value::Bool(true))]));
    let mut count = 0;
    for page in php::values(&pages) {
        let slug = php::at_str(&page, "menu_slug");
        if slug.is_empty() {
            continue;
        }
        crate::pro::options_page::acf_add_options_page(cx, &page);
        count += 1;
    }
    count
}
