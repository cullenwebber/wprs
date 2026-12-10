//! includes/locations/class-acf-location-current-user-role.php.

use super::LocationType;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "current_user_role",
        label: "Current User Role",
        category: "user",
        object_type: "",
        match_rule: match_rule::<C>,
    }
}

/// Helper: resolve roles of a user ID from usermeta `{prefix}capabilities`.
pub(crate) fn user_roles<C: ScfContext>(cx: &mut C, user_id: u64) -> Vec<String> {
    if user_id == 0 {
        return Vec::new();
    }
    let cap_key = format!("{}capabilities", cx.host_table_prefix());
    let val = crate::wp::meta::get_metadata(
        cx,
        crate::wp::meta::MetaType::User,
        user_id as i64,
        &cap_key,
        true,
    );
    let mut roles = Vec::new();
    if let Value::Array(arr) = val {
        for (k, v) in arr.iter() {
            if v.to_bool() {
                let role = match k {
                    php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    php::Key::Int(n) => n.to_string(),
                };
                roles.push(role);
            }
        }
    }
    roles
}

/// `ACF_Location_Current_User_Role::match()`.
pub fn match_rule<C: ScfContext>(
    cx: &mut C,
    rule: &Value,
    _screen: &Value,
    _group: &Value,
) -> bool {
    let uid = cx.host_current_user_id();
    let roles = user_roles(cx, uid);
    let rule_value = php::at_str(rule, "value");
    let result = if rule_value == "super_admin" {
        uid > 0 && cx.host_current_user_can("manage_options")
    } else {
        roles.iter().any(|r| r == &rule_value)
    };
    if php::at_str(rule, "operator") == "!=" {
        !result
    } else {
        result
    }
}
