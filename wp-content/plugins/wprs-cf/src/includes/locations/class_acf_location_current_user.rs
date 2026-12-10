//! includes/locations/class-acf-location-current-user.php.

use super::LocationType;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "current_user",
        label: "Current User",
        category: "user",
        object_type: "",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Current_User::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, _group: &Value) -> bool {
    let is_admin = php::get(screen, "is_admin").is_some_and(Value::to_bool);
    let result = match php::at_str(rule, "value").as_str() {
        "logged_in" => cx.host_current_user_id() > 0,
        "viewing_front" => !is_admin,
        "viewing_back" => is_admin,
        _ => false,
    };
    if php::at_str(rule, "operator") == "!=" {
        !result
    } else {
        result
    }
}
