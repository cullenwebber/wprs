//! includes/locations/class-acf-location-page-parent.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use crate::wp::php::{self, Value};
use crate::wp::{ScfContext, post};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "page_parent",
        label: "Page Parent",
        category: "page",
        object_type: "post",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Page_Parent::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, _group: &Value) -> bool {
    let page_parent = if php::isset(screen, "page_parent") {
        php::at(screen, "page_parent")
    } else if php::isset(screen, "post_id") {
        let id = php::at(screen, "post_id").to_int();
        post::get_post(cx, id).map_or(Value::Bool(false), |p| Value::Int(p.post_parent))
    } else {
        return false;
    };
    compare_to_rule(&page_parent, rule)
}
