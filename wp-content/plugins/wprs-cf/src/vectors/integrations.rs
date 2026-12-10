//! Parity call table for the `integrations` lane: Block Bindings, Shortcode, REST API.

use crate::includes::api::api_template;
use crate::includes::rest_api::acf_rest_api_functions;
use crate::wp::php::{self, Value, s};

use super::{CallFn, arg};

pub fn calls() -> Vec<(&'static str, CallFn)> {
    vec![
        ("acf_shortcode", |cx, a| {
            api_template::acf_shortcode(cx, &arg(a, 0, php::empty_array()))
        }),
        ("acf_bindings_flatten_value", |_cx, a| {
            api_template::acf_bindings_flatten_value(arg(a, 0, Value::Null))
        }),
        ("acf_bindings_should_reduce_user_data", |cx, a| {
            Value::Bool(api_template::acf_bindings_should_reduce_user_data(
                cx,
                &arg(a, 0, php::empty_array()),
                &arg(a, 1, Value::Int(0)),
                &php::str_of(&arg(a, 2, s(""))),
            ))
        }),
        ("acf_bindings_reduce_user_value", |_cx, a| {
            api_template::acf_bindings_reduce_user_value(
                arg(a, 0, Value::Null),
                &arg(a, 1, php::empty_array()),
            )
        }),
        ("acf_format_value_for_rest", |cx, a| {
            acf_rest_api_functions::acf_format_value_for_rest(
                cx,
                arg(a, 0, Value::Null),
                &arg(a, 1, Value::Int(0)),
                &arg(a, 2, php::empty_array()),
                &php::str_of(&arg(a, 3, s("light"))),
            )
        }),
        ("scf_rest_format_standard_value", |cx, a| {
            acf_rest_api_functions::scf_rest_format_standard_value(
                cx,
                arg(a, 0, Value::Null),
                &arg(a, 1, Value::Int(0)),
                &arg(a, 2, php::empty_array()),
            )
        }),
    ]
}
