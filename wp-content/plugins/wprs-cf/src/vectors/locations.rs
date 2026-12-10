//! Parity call table for the `locations` lane: all 23 SCF location rules.

use crate::includes::locations;
use crate::wp::php::{self, Value};

use super::{CallFn, arg};

pub fn calls() -> Vec<(&'static str, CallFn)> {
    vec![
        ("acf_match_location_rule", |cx, a| {
            Value::Bool(locations::acf_match_location_rule(
                cx,
                &arg(a, 0, php::empty_array()),
                &arg(a, 1, php::empty_array()),
                &arg(a, 2, php::empty_array()),
            ))
        }),
        ("acf_validate_location_rule", |cx, a| {
            locations::acf_validate_location_rule(cx, &arg(a, 0, php::empty_array()))
        }),
        ("acf_get_location_rule_types", |cx, _a| {
            locations::acf_get_location_rule_types(cx)
        }),
        ("acf_get_location_rule_operators", |cx, a| {
            locations::acf_get_location_rule_operators(cx, &arg(a, 0, php::empty_array()))
        }),
    ]
}
