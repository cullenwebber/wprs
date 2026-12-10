//! includes/locations/class-acf-location-post-category.php.

use super::LocationType;
use super::class_acf_location_post_taxonomy;
use crate::wp::ScfContext;
use crate::wp::php::Value;

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "post_category",
        label: "Post Category",
        category: "post",
        object_type: "post",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Post_Category::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, group: &Value) -> bool {
    class_acf_location_post_taxonomy::match_rule(cx, rule, screen, group)
}
