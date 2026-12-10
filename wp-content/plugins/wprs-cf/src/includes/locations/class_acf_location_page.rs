//! includes/locations/class-acf-location-page.php.

use super::LocationType;
use super::class_acf_location_post;
use crate::wp::ScfContext;
use crate::wp::php::Value;

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "page",
        label: "Page",
        category: "page",
        object_type: "post",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Page::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, group: &Value) -> bool {
    class_acf_location_post::match_rule(cx, rule, screen, group)
}
