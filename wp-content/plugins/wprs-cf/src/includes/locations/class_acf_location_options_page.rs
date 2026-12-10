//! includes/locations/class-acf-location-options-page.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "options_page",
        label: "Options Page",
        category: "forms",
        object_type: "option",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Options_Page::match()`.
pub fn match_rule<C: ScfContext>(
    _cx: &mut C,
    rule: &Value,
    screen: &Value,
    _group: &Value,
) -> bool {
    if !php::isset(screen, "options_page") {
        return false;
    }
    compare_to_rule(&php::at(screen, "options_page"), rule)
}
