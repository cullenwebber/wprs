//! includes/locations/abstract-acf-location.php: `ACF_Location`.

use crate::wp::php::{self, Value};

/// `compare_to_rule( $value, $rule )`.
pub fn compare_to_rule(value: &Value, rule: &Value) -> bool {
    let rule_value = php::get(rule, "value")
        .cloned()
        .unwrap_or(Value::String(Vec::new()));
    let mut result = value.loose_eq(&rule_value);
    if php::identical(&rule_value, &php::s("all")) {
        result = true;
    }
    if php::at_str(rule, "operator") == "!=" {
        return !result;
    }
    result
}
