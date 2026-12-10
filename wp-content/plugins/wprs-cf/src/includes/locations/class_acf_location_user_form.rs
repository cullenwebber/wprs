//! includes/locations/class-acf-location-user-form.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "user_form",
        label: "User Form",
        category: "user",
        object_type: "user",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_User_Form::match()`.
pub fn match_rule<C: ScfContext>(
    _cx: &mut C,
    rule: &Value,
    screen: &Value,
    _group: &Value,
) -> bool {
    if !php::empty_at(screen, "rest") {
        return true;
    }
    if !php::isset(screen, "user_form") {
        return false;
    }
    let mut user_form = php::at_str(screen, "user_form");
    if php::at_str(rule, "value") == "edit" && user_form == "add" {
        user_form = "edit".into();
    }
    compare_to_rule(&s(&user_form), rule)
}
