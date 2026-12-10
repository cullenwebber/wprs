//! Parity call table for the `fields` lane: all 27 additional SCF field types + row APIs.

use crate::includes::api::api_helpers::acf_format_date;
use crate::includes::api::api_template;
use crate::includes::fields::acf_get_field_type;
use crate::wp::php::{self, Value, s};

use super::{CallFn, ParityCtx, arg};

fn call_type(cx: &mut ParityCtx, name: &str, method: &str, args: &[Value]) -> Value {
    let ty =
        acf_get_field_type(cx, name).unwrap_or_else(|| panic!("field type {name} not registered"));
    match method {
        "load_value" => {
            let f = ty.validate_field(cx, arg(args, 2, php::empty_array()));
            ty.load_value(
                cx,
                arg(args, 0, Value::Null),
                &arg(args, 1, Value::Int(0)),
                &f,
            )
        }
        "update_value" => {
            let f = ty.validate_field(cx, arg(args, 2, php::empty_array()));
            ty.update_value(
                cx,
                arg(args, 0, Value::Null),
                &arg(args, 1, Value::Int(0)),
                &f,
            )
        }
        "format_value" => {
            let f = ty.validate_field(cx, arg(args, 2, php::empty_array()));
            ty.format_value(
                cx,
                arg(args, 0, Value::Null),
                &arg(args, 1, Value::Int(0)),
                &f,
                arg(args, 3, Value::Bool(false)).to_bool(),
            )
        }
        "validate_value" => {
            let f = ty.validate_field(cx, arg(args, 2, php::empty_array()));
            ty.validate_value(
                cx,
                arg(args, 0, Value::Bool(true)),
                &arg(args, 1, Value::Null),
                &f,
                &arg(args, 3, s("")),
            )
        }
        "load_field" => ty.load_field(cx, arg(args, 0, php::empty_array())),
        "prepare_field" => ty.prepare_field(cx, arg(args, 0, php::empty_array())),
        _ => panic!("unknown field method {name}->{method}"),
    }
}

macro_rules! extra_type_calls {
    ($($name:literal),* $(,)?) => {{
        let mut v: Vec<(&'static str, CallFn)> = Vec::new();
        $(
            v.push((concat!("type:", $name, "->load_value"), |cx, a| call_type(cx, $name, "load_value", a)));
            v.push((concat!("type:", $name, "->update_value"), |cx, a| call_type(cx, $name, "update_value", a)));
            v.push((concat!("type:", $name, "->format_value"), |cx, a| call_type(cx, $name, "format_value", a)));
            v.push((concat!("type:", $name, "->validate_value"), |cx, a| call_type(cx, $name, "validate_value", a)));
            v.push((concat!("type:", $name, "->load_field"), |cx, a| call_type(cx, $name, "load_field", a)));
            v.push((concat!("type:", $name, "->prepare_field"), |cx, a| call_type(cx, $name, "prepare_field", a)));
        )*
        v
    }};
}

pub fn calls() -> Vec<(&'static str, CallFn)> {
    let mut c: Vec<(&'static str, CallFn)> = vec![
        ("acf_format_date", |cx, a| {
            acf_format_date(cx, &arg(a, 0, s("")), &php::str_of(&arg(a, 1, s("d/m/Y"))))
        }),
        ("add_row", |cx, a| {
            api_template::add_row(
                cx,
                &arg(a, 0, s("")),
                arg(a, 1, Value::Bool(false)),
                arg(a, 2, Value::Bool(false)),
            )
        }),
        ("update_row", |cx, a| {
            Value::Bool(api_template::update_row(
                cx,
                &arg(a, 0, s("")),
                arg(a, 1, Value::Int(1)).to_int(),
                arg(a, 2, Value::Bool(false)),
                arg(a, 3, Value::Bool(false)),
            ))
        }),
        ("delete_row", |cx, a| {
            Value::Bool(api_template::delete_row(
                cx,
                &arg(a, 0, s("")),
                arg(a, 1, Value::Int(1)).to_int(),
                arg(a, 2, Value::Bool(false)),
            ))
        }),
    ];
    c.extend(extra_type_calls!(
        "wysiwyg",
        "oembed",
        "image",
        "file",
        "gallery",
        "link",
        "post_object",
        "page_link",
        "relationship",
        "taxonomy",
        "user",
        "nav_menu",
        "google_map",
        "date_picker",
        "date_time_picker",
        "time_picker",
        "color_picker",
        "icon_picker",
        "message",
        "accordion",
        "tab",
        "separator",
        "output",
        "group",
        "repeater",
        "flexible_content",
        "clone"
    ));
    c
}
