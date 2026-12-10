//! Parity call table for Pro (Options Pages) & Internal Post Types (CPT/Taxonomy/UI Options Page).

use super::{CallFn, arg};
use crate::includes::acf_internal_post_type_functions as ipt;
use crate::pro::options_page;
use crate::wp::php::{self, Value, s};

pub fn calls() -> Vec<(&'static str, CallFn)> {
    vec![
        ("acf_validate_options_page", |cx, a| {
            options_page::acf_validate_options_page(cx, &arg(a, 0, s("")))
        }),
        ("acf_add_options_page", |cx, a| {
            options_page::acf_add_options_page(cx, &arg(a, 0, s("")))
        }),
        ("acf_add_options_sub_page", |cx, a| {
            options_page::acf_add_options_sub_page(cx, &arg(a, 0, s("")))
        }),
        ("acf_get_options_pages", |cx, _a| {
            options_page::acf_get_options_pages(cx)
        }),
        ("acf_get_options_page", |cx, a| {
            options_page::acf_get_options_page(cx, &php::str_of(&arg(a, 0, s(""))))
        }),
        ("acf_update_options_page", |cx, a| {
            options_page::acf_update_options_page(
                cx,
                &php::str_of(&arg(a, 0, s(""))),
                &arg(a, 1, php::empty_array()),
            )
        }),
        ("acf_update_internal_post_type", |cx, a| {
            ipt::acf_update_internal_post_type(
                cx,
                arg(a, 0, php::empty_array()),
                &php::str_of(&arg(a, 1, s("acf-field-group"))),
            )
        }),
        ("acf_get_internal_post_type", |cx, a| {
            ipt::acf_get_internal_post_type(
                cx,
                &arg(a, 0, Value::Int(0)),
                &php::str_of(&arg(a, 1, s("acf-field-group"))),
            )
        }),
        ("acf_get_internal_post_type_posts", |cx, a| {
            ipt::acf_get_internal_post_type_posts(
                cx,
                &php::str_of(&arg(a, 0, s("acf-field-group"))),
                &arg(a, 1, php::empty_array()),
            )
        }),
        ("acf_trash_internal_post_type", |cx, a| {
            Value::Bool(ipt::acf_trash_internal_post_type(
                cx,
                &arg(a, 0, Value::Int(0)),
                &php::str_of(&arg(a, 1, s("acf-field-group"))),
            ))
        }),
        ("acf_untrash_internal_post_type", |cx, a| {
            Value::Bool(ipt::acf_untrash_internal_post_type(
                cx,
                &arg(a, 0, Value::Int(0)),
                &php::str_of(&arg(a, 1, s("acf-field-group"))),
            ))
        }),
        ("acf_delete_internal_post_type", |cx, a| {
            Value::Bool(ipt::acf_delete_internal_post_type(
                cx,
                &arg(a, 0, Value::Int(0)),
                &php::str_of(&arg(a, 1, s("acf-field-group"))),
            ))
        }),
    ]
}
