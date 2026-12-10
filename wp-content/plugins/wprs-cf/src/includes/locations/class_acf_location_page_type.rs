//! includes/locations/class-acf-location-page-type.php.

use super::LocationType;
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, options, post};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "page_type",
        label: "Page Type",
        category: "page",
        object_type: "post",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Page_Type::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, _group: &Value) -> bool {
    if !php::isset(screen, "post_id") {
        return false;
    }
    let post_id = php::at(screen, "post_id").to_int();
    let Some(p) = post::get_post(cx, post_id) else {
        return false;
    };
    let page_parent = if php::isset(screen, "page_parent") {
        php::at(screen, "page_parent").to_int()
    } else {
        p.post_parent
    };
    let result = match php::at_str(rule, "value").as_str() {
        "front_page" => options::get_option(cx, "page_on_front", Value::Int(0)).to_int() == p.id,
        "posts_page" => options::get_option(cx, "page_for_posts", Value::Int(0)).to_int() == p.id,
        "top_level" => page_parent == 0,
        "parent" => {
            let children = post::get_posts(
                cx,
                &php::assoc([
                    ("post_type", s(&p.post_type)),
                    ("post_parent", Value::Int(p.id)),
                    ("posts_per_page", Value::Int(1)),
                    ("fields", s("ids")),
                ]),
            );
            !children.is_empty()
        }
        "child" => page_parent != 0,
        _ => return false,
    };
    if php::at_str(rule, "operator") == "!=" {
        !result
    } else {
        result
    }
}
