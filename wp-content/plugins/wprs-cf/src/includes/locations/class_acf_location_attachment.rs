//! includes/locations/class-acf-location-attachment.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, post};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "attachment",
        label: "Attachment",
        category: "forms",
        object_type: "attachment",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Attachment::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, _group: &Value) -> bool {
    let attachment = if php::isset(screen, "attachment") {
        php::at(screen, "attachment").to_int()
    } else {
        return false;
    };
    let mut mime_type = post::get_post(cx, attachment)
        .map(|p| p.post_mime_type)
        .unwrap_or_default();
    let rule_value = php::at_str(rule, "value");
    if !rule_value.is_empty() && !rule_value.contains('/') {
        let first = mime_type.split('/').next().unwrap_or("");
        if first == rule_value {
            mime_type = rule_value;
        }
    }
    compare_to_rule(&s(&mime_type), rule)
}
