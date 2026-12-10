//! includes/locations/class-acf-location-post-type.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, post};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "post_type",
        label: "Post Type",
        category: "post",
        object_type: "post",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Post_Type::match()`.
fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, _group: &Value) -> bool {
    let post_type = if php::isset(screen, "post_type") {
        php::at(screen, "post_type")
    } else if php::isset(screen, "post_id") {
        let id = php::at(screen, "post_id").to_int();
        post::get_post_type(cx, id).map_or(Value::Bool(false), |t| s(&t))
    } else {
        return false;
    };
    compare_to_rule(&post_type, rule)
}
