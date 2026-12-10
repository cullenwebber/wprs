//! includes/locations/class-acf-location-page-template.php.

use super::LocationType;
use super::class_acf_location_post_template;
use crate::wp::php::{self, Value};
use crate::wp::{ScfContext, post};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "page_template",
        label: "Page Template",
        category: "page",
        object_type: "post",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Page_Template::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, group: &Value) -> bool {
    let post_type = if php::isset(screen, "post_type") {
        php::at_str(screen, "post_type")
    } else if php::isset(screen, "post_id") {
        let id = php::at(screen, "post_id").to_int();
        post::get_post_type(cx, id).unwrap_or_default()
    } else {
        return false;
    };
    if php::at_str(rule, "value") == "default" && post_type != "page" {
        return false;
    }
    class_acf_location_post_template::match_rule(cx, rule, screen, group)
}
