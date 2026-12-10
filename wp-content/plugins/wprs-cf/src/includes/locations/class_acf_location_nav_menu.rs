//! includes/locations/class-acf-location-nav-menu.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, options};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "nav_menu",
        label: "Menu",
        category: "forms",
        object_type: "menu",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Nav_Menu::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, _group: &Value) -> bool {
    if !php::isset(screen, "nav_menu") {
        return false;
    }
    let nav_menu = php::at(screen, "nav_menu");
    let mut rule = rule.clone();
    let rule_val = php::at_str(&rule, "value");
    if let Some(location) = rule_val.strip_prefix("location/") {
        let stylesheet = php::str_of(&options::get_option(cx, "stylesheet", s("")));
        let mods = options::get_option(cx, &format!("theme_mods_{stylesheet}"), php::empty_array());
        let locations = php::at(&mods, "nav_menu_locations");
        if php::isset(&locations, location) {
            php::set(&mut rule, "value", php::at(&locations, location));
        }
    }
    compare_to_rule(&nav_menu, &rule)
}
