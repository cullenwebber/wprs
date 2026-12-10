//! includes/locations.php, and includes/locations/ as its submodules.
//!
//! `acf_get_location_type()` looks a rule up in [`location_types`]; all 23 SCF
//! `ACF_Location` subclasses are registered here.

pub mod abstract_acf_location;
pub mod class_acf_location_attachment;
pub mod class_acf_location_block;
pub mod class_acf_location_comment;
pub mod class_acf_location_current_user;
pub mod class_acf_location_current_user_role;
pub mod class_acf_location_nav_menu;
pub mod class_acf_location_nav_menu_item;
pub mod class_acf_location_options_page;
pub mod class_acf_location_page;
pub mod class_acf_location_page_parent;
pub mod class_acf_location_page_template;
pub mod class_acf_location_page_type;
pub mod class_acf_location_post;
pub mod class_acf_location_post_category;
pub mod class_acf_location_post_format;
pub mod class_acf_location_post_status;
pub mod class_acf_location_post_taxonomy;
pub mod class_acf_location_post_template;
pub mod class_acf_location_post_type;
pub mod class_acf_location_taxonomy;
pub mod class_acf_location_user_form;
pub mod class_acf_location_user_role;
pub mod class_acf_location_widget;

use crate::wp::ScfContext;
use crate::wp::php::{self, PhpArray, Value, s};

use super::api::api_helpers::acf_get_setting;

/// `acf_get_location_screen( $screen )`.
pub fn acf_get_location_screen<C: ScfContext>(cx: &mut C, screen: &Value) -> Value {
    let lang = acf_get_setting(cx, "current_language", Value::Null);
    let defaults = php::as_array(&php::assoc([("lang", lang), ("ajax", Value::Bool(false))]));
    let screen = php::wp_parse_args(screen, &defaults);
    wprs_hooks::apply_filters(cx, "acf/location/screen", screen, &[Value::Bool(false)])
}

/// `acf_validate_location_rule( $rule )`.
pub fn acf_validate_location_rule<C: ScfContext>(cx: &mut C, rule: &Value) -> Value {
    let defaults = php::as_array(&php::assoc([
        ("id", s("")),
        ("group", s("")),
        ("param", s("")),
        ("operator", s("==")),
        ("value", s("")),
    ]));
    let rule = php::wp_parse_args(rule, &defaults);
    let param = php::at_str(&rule, "param");
    let rule = wprs_hooks::apply_filters(
        cx,
        &format!("acf/location/validate_rule/type={param}"),
        rule,
        &[],
    );
    wprs_hooks::apply_filters(cx, "acf/location/validate_rule", rule, &[])
}

/// `acf_match_location_rule( $rule, $screen, $field_group )`.
pub fn acf_match_location_rule<C: ScfContext>(
    cx: &mut C,
    rule: &Value,
    screen: &Value,
    group: &Value,
) -> bool {
    let param = php::at_str(rule, "param");
    let mut result = Value::Bool(false);
    if let Some(t) = location_types::<C>().into_iter().find(|t| t.name == param) {
        result = Value::Bool((t.match_rule)(cx, rule, screen, group));
    }
    let extra = [rule.clone(), screen.clone(), group.clone()];
    for hook in [
        format!("acf/location/match_rule/type={param}"),
        "acf/location/match_rule".to_string(),
        format!("acf/location/rule_match/{param}"),
        "acf/location/rule_match".to_string(),
    ] {
        result = wprs_hooks::apply_filters(cx, &hook, result, &extra);
    }
    result.to_bool()
}

/// `acf_get_location_rule_types()`: grouped `[category_label => [param => label]]`.
pub fn acf_get_location_rule_types<C: ScfContext>(cx: &mut C) -> Value {
    let mut groups = PhpArray::new();
    let cat_label = |cat: &str| match cat {
        "post" => "Post",
        "page" => "Page",
        "user" => "User",
        "forms" => "Forms",
        _ => "Other",
    };
    for t in location_types::<C>() {
        let cl = cat_label(t.category);
        let mut entry = groups
            .get_bytes(cl.as_bytes())
            .cloned()
            .unwrap_or_else(php::empty_array);
        php::set(&mut entry, t.name, s(t.label));
        groups.insert(php::key(cl), entry);
    }
    wprs_hooks::apply_filters(cx, "acf/location/rule_types", Value::Array(groups), &[])
}

/// `acf_get_location_rule_operators( $rule )`.
pub fn acf_get_location_rule_operators<C: ScfContext>(cx: &mut C, rule: &Value) -> Value {
    let ops = php::assoc([("==", s("is equal to")), ("!=", s("is not equal to"))]);
    let param = php::at_str(rule, "param");
    let ops = wprs_hooks::apply_filters(
        cx,
        &format!("acf/location/rule_operators/type={param}"),
        ops,
        std::slice::from_ref(rule),
    );
    wprs_hooks::apply_filters(
        cx,
        "acf/location/rule_operators",
        ops,
        std::slice::from_ref(rule),
    )
}

/// One `ACF_Location` subclass: its `$name`, `$label`, `$category`, `$object_type`, and `match()`.
pub struct LocationType<C> {
    pub name: &'static str,
    pub label: &'static str,
    pub category: &'static str,
    pub object_type: &'static str,
    pub match_rule: fn(&mut C, &Value, &Value, &Value) -> bool,
}

/// Registered location types (`acf_register_location_type`), all 23 SCF rules.
pub fn location_types<C: ScfContext>() -> Vec<LocationType<C>> {
    vec![
        class_acf_location_post_type::location_type(),
        class_acf_location_post_template::location_type(),
        class_acf_location_post_status::location_type(),
        class_acf_location_post_format::location_type(),
        class_acf_location_post_category::location_type(),
        class_acf_location_post_taxonomy::location_type(),
        class_acf_location_post::location_type(),
        class_acf_location_page_template::location_type(),
        class_acf_location_page_type::location_type(),
        class_acf_location_page_parent::location_type(),
        class_acf_location_page::location_type(),
        class_acf_location_current_user::location_type(),
        class_acf_location_current_user_role::location_type(),
        class_acf_location_user_form::location_type(),
        class_acf_location_user_role::location_type(),
        class_acf_location_taxonomy::location_type(),
        class_acf_location_attachment::location_type(),
        class_acf_location_comment::location_type(),
        class_acf_location_widget::location_type(),
        class_acf_location_nav_menu::location_type(),
        class_acf_location_nav_menu_item::location_type(),
        class_acf_location_block::location_type(),
        class_acf_location_options_page::location_type(),
    ]
}
