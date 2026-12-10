//! includes/locations/class-acf-location-nav-menu-item.php.

use super::LocationType;
use super::class_acf_location_nav_menu;
use crate::includes::api::api_helpers::acf_get_data;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "nav_menu_item",
        label: "Menu Item",
        category: "forms",
        object_type: "menu_item",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Nav_Menu_Item::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, group: &Value) -> bool {
    if !php::isset(screen, "nav_menu_item") {
        return false;
    }
    let mut screen = screen.clone();
    if !php::isset(&screen, "nav_menu") {
        let nav_menu_id = acf_get_data(cx, "nav_menu_id");
        php::set(&mut screen, "nav_menu", nav_menu_id);
    }
    class_acf_location_nav_menu::match_rule(cx, rule, &screen, group)
}
