//! includes/locations/class-acf-location-user-role.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use super::class_acf_location_current_user_role::user_roles;
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, options};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "user_role",
        label: "User Role",
        category: "user",
        object_type: "user",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_User_Role::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, _group: &Value) -> bool {
    let user_role = if php::isset(screen, "user_role") {
        php::at(screen, "user_role")
    } else if php::isset(screen, "user_id") {
        let uid_val = php::at(screen, "user_id");
        if php::identical(&uid_val, &s("new")) {
            options::get_option(cx, "default_role", s("subscriber"))
        } else {
            let uid = uid_val.to_int().max(0) as u64;
            let rule_val = php::at_str(rule, "value");
            let roles = user_roles(cx, uid);
            if !rule_val.is_empty() && roles.iter().any(|r| r == &rule_val) {
                s(&rule_val)
            } else {
                s("")
            }
        }
    } else {
        return false;
    };
    compare_to_rule(&user_role, rule)
}
