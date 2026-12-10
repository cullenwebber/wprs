//! includes/locations/class-acf-location-widget.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "widget",
        label: "Widget",
        category: "forms",
        object_type: "widget",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Widget::match()`.
pub fn match_rule<C: ScfContext>(
    _cx: &mut C,
    rule: &Value,
    screen: &Value,
    _group: &Value,
) -> bool {
    if !php::isset(screen, "widget") {
        return false;
    }
    compare_to_rule(&php::at(screen, "widget"), rule)
}
