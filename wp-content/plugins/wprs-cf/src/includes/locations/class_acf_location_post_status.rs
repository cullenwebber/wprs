//! includes/locations/class-acf-location-post-status.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, post};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "post_status",
        label: "Post Status",
        category: "post",
        object_type: "post",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Post_Status::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, _group: &Value) -> bool {
    let mut post_status = if php::isset(screen, "post_status") {
        php::at(screen, "post_status")
    } else if php::isset(screen, "post_id") {
        let id = php::at(screen, "post_id").to_int();
        post::get_post(cx, id).map_or(Value::Bool(false), |p| s(&p.post_status))
    } else {
        return false;
    };
    if php::identical(&post_status, &s("auto-draft")) {
        post_status = s("draft");
    }
    compare_to_rule(&post_status, rule)
}
