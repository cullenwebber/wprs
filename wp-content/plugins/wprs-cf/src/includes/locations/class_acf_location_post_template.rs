//! includes/locations/class-acf-location-post-template.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use crate::wp::meta::{MetaType, get_metadata};
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, post};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "post_template",
        label: "Post Template",
        category: "post",
        object_type: "post",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Post_Template::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, _group: &Value) -> bool {
    let post_type = if php::isset(screen, "post_type") {
        php::at_str(screen, "post_type")
    } else if php::isset(screen, "post_id") {
        let id = php::at(screen, "post_id").to_int();
        post::get_post_type(cx, id).unwrap_or_default()
    } else {
        return false;
    };
    if post_type.is_empty() {
        return false;
    }

    // Core block themes (e.g., Twenty Twenty-Five) expose templates for `page` and `post`.
    let has_templates =
        matches!(post_type.as_str(), "page" | "post") || php::isset(screen, "page_template");
    if !has_templates {
        return false;
    }

    let mut page_template = if php::isset(screen, "page_template") {
        php::at_str(screen, "page_template")
    } else if php::isset(screen, "post_id") {
        let id = php::at(screen, "post_id").to_int();
        php::str_of(&get_metadata(
            cx,
            MetaType::Post,
            id,
            "_wp_page_template",
            true,
        ))
    } else {
        String::new()
    };

    if page_template.is_empty() {
        page_template = "default".into();
    }

    compare_to_rule(&s(&page_template), rule)
}
