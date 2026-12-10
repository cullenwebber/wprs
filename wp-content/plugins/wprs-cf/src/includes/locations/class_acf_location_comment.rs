//! includes/locations/class-acf-location-comment.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "comment",
        label: "Comment",
        category: "forms",
        object_type: "comment",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Comment::match()`.
pub fn match_rule<C: ScfContext>(
    _cx: &mut C,
    rule: &Value,
    screen: &Value,
    _group: &Value,
) -> bool {
    if !php::isset(screen, "comment") {
        return false;
    }
    compare_to_rule(&php::at(screen, "comment"), rule)
}
