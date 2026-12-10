//! Calls for the core lane: field groups, fields, local fields, values, the
//! template API, the basic field types, and the WordPress fixtures cases use.

use super::{CallFn, ParityCtx, arg};
use crate::includes::acf_field_functions as f;
use crate::includes::acf_field_group_functions as g;
use crate::includes::acf_meta_functions as m;
use crate::includes::acf_value_functions as v;
use crate::includes::api::api_helpers as h;
use crate::includes::api::api_template as t;
use crate::includes::fields::acf_get_field_type;
use crate::includes::local_fields as l;
use crate::wp::meta::{self, MetaType};
use crate::wp::php::{self, Value, s};

fn b(v: bool) -> Value {
    Value::Bool(v)
}

fn post_id(a: &[Value], i: usize) -> Value {
    arg(a, i, Value::Bool(false))
}

fn meta_type(v: &Value) -> MetaType {
    MetaType::from_name(&php::str_of(v)).expect("meta type")
}

macro_rules! field_type_call {
    ($name:expr, $ty:expr, $method:ident, |$cx:ident, $t:ident, $a:ident| $body:expr) => {
        (concat!("type:", $ty, "->", $name), {
            fn call($cx: &mut ParityCtx, $a: &[Value]) -> Value {
                let $t = acf_get_field_type($cx, $ty).expect("field type");
                $body
            }
            call as CallFn
        })
    };
}

macro_rules! type_calls {
    ($($ty:expr),*) => {
        vec![$(vec![
            field_type_call!("format_value", $ty, format_value, |cx, t, a| t.format_value(
                cx, arg(a, 0, Value::Null), &arg(a, 1, Value::Null), &arg(a, 2, Value::Null), arg(a, 3, b(false)).to_bool())),
            field_type_call!("update_value", $ty, update_value, |cx, t, a| t.update_value(
                cx, arg(a, 0, Value::Null), &arg(a, 1, Value::Null), &arg(a, 2, Value::Null))),
            field_type_call!("load_value", $ty, load_value, |cx, t, a| t.load_value(
                cx, arg(a, 0, Value::Null), &arg(a, 1, Value::Null), &arg(a, 2, Value::Null))),
            field_type_call!("validate_value", $ty, validate_value, |cx, t, a| t.validate_value(
                cx, arg(a, 0, Value::Null), &arg(a, 1, Value::Null), &arg(a, 2, Value::Null), &arg(a, 3, Value::Null))),
            field_type_call!("update_field", $ty, update_field, |cx, t, a| t.update_field(cx, arg(a, 0, Value::Null))),
            field_type_call!("validate_field", $ty, validate_field, |cx, t, a| t.validate_field(cx, arg(a, 0, Value::Null))),
        ]),*].into_iter().flatten().collect::<Vec<_>>()
    };
}

#[rustfmt::skip]
pub fn calls() -> Vec<(&'static str, CallFn)> {
    let mut c: Vec<(&'static str, CallFn)> = vec![
        // WordPress fixtures.
        ("wp_insert_post", |cx, a| Value::Int(crate::wp::post::wp_insert_post(cx, &arg(a, 0, Value::Null)))),
        ("update_post_meta", |cx, a| meta::update_metadata(cx, MetaType::Post, arg(a, 0, Value::Null).to_int(), &php::str_of(&arg(a, 1, s(""))), arg(a, 2, Value::Null), arg(a, 3, s("")))),
        ("add_post_meta", |cx, a| Value::Int(meta::add_metadata(cx, MetaType::Post, arg(a, 0, Value::Null).to_int(), &php::str_of(&arg(a, 1, s(""))), arg(a, 2, Value::Null), arg(a, 3, b(false)).to_bool()))),
        ("get_post_meta", |cx, a| meta::get_metadata(cx, MetaType::Post, arg(a, 0, Value::Null).to_int(), &php::str_of(&arg(a, 1, s(""))), arg(a, 2, b(false)).to_bool())),
        ("update_metadata", |cx, a| meta::update_metadata(cx, meta_type(&a[0]), arg(a, 1, Value::Null).to_int(), &php::str_of(&arg(a, 2, s(""))), arg(a, 3, Value::Null), arg(a, 4, s("")))),
        // query_posts( $args ): the main query get_queried_object() reads.
        ("query_posts", |cx, a| {
            let mut query = wprs_sdk::query::wp_query::WpQuery::default();
            let posts = query.query(cx, php::as_array(&arg(a, 0, php::empty_array())));
            cx.feed.wp_query = Some(std::sync::Arc::new(query));
            b(posts.is_ok())
        }),
        ("get_queried_object_id", |cx, _a| Value::Int(wprs_sdk::PluginHost::host_get_queried_object_id(cx))),
        // run-case.php's scf_parity_kses_acf_filter() fixture.
        ("scf_parity_kses_acf_filter", |cx, _a| {
            let cb = wprs_hooks::Callback {
                function: std::sync::Arc::new(|_cx: &mut ParityCtx, args: &[Value]| {
                    let mut tags = arg(args, 0, Value::Null);
                    if matches!(args.get(1), Some(Value::String(c)) if c == b"acf") {
                        php::unset(&mut tags, "b");
                    }
                    tags
                }),
                accepted_args: 2,
            };
            wprs_hooks::HookContext::hooks(cx).add("wp_kses_allowed_html", "scf_parity_kses_acf_filter", 10, cb);
            b(true)
        }),
        ("post_type_exists", |cx, a| b(crate::wp::post::post_type_exists(cx, &php::str_of(&arg(a, 0, s("")))))),
        ("get_post_types", |cx, a| crate::wp::post::get_post_types(cx, &arg(a, 0, php::empty_array()), &php::str_of(&arg(a, 1, s("names"))), &php::str_of(&arg(a, 2, s("and"))))),
        ("taxonomy_exists", |cx, a| b(crate::wp::taxonomy::taxonomy_exists(cx, &php::str_of(&arg(a, 0, s("")))))),
        ("get_taxonomies", |cx, a| crate::wp::taxonomy::get_taxonomies(cx, &arg(a, 0, php::empty_array()), &php::str_of(&arg(a, 1, s("names"))), &php::str_of(&arg(a, 2, s("and"))))),
        ("get_option", |cx, a| crate::wp::options::get_option(cx, &php::str_of(&arg(a, 0, s(""))), arg(a, 1, b(false)))),
        ("update_option", |cx, a| b(crate::wp::options::update_option(cx, &php::str_of(&arg(a, 0, s(""))), arg(a, 1, Value::Null), arg(a, 2, Value::Null)))),
        // acf-field-group-functions.php
        ("acf_get_field_group", |cx, a| g::acf_get_field_group(cx, &arg(a, 0, Value::Int(0)))),
        ("acf_get_raw_field_group", |cx, a| g::acf_get_raw_field_group(cx, &arg(a, 0, Value::Int(0)))),
        ("acf_is_field_group_key", |cx, a| b(g::acf_is_field_group_key(cx, &arg(a, 0, s(""))))),
        ("acf_validate_field_group", |cx, a| g::acf_validate_field_group(cx, arg(a, 0, php::empty_array()))),
        ("acf_get_field_groups", |cx, a| g::acf_get_field_groups(cx, &arg(a, 0, php::empty_array()))),
        ("acf_get_raw_field_groups", |cx, _a| g::acf_get_raw_field_groups(cx)),
        ("acf_filter_field_groups", |cx, a| g::acf_filter_field_groups(cx, &arg(a, 0, php::empty_array()), &arg(a, 1, php::empty_array()))),
        ("acf_get_field_group_visibility", |cx, a| b(g::acf_get_field_group_visibility(cx, &arg(a, 0, Value::Null), &arg(a, 1, php::empty_array())))),
        ("acf_update_field_group", |cx, a| g::acf_update_field_group(cx, arg(a, 0, Value::Null))),
        ("acf_delete_field_group", |cx, a| b(g::acf_delete_field_group(cx, &arg(a, 0, Value::Int(0))))),
        ("acf_trash_field_group", |cx, a| b(g::acf_trash_field_group(cx, &arg(a, 0, Value::Int(0))))),
        ("acf_untrash_field_group", |cx, a| b(g::acf_untrash_field_group(cx, &arg(a, 0, Value::Int(0))))),
        ("acf_is_field_group", |_cx, a| b(g::acf_is_field_group(&arg(a, 0, b(false))))),
        ("acf_update_field_group_active_status", |cx, a| b(g::acf_update_field_group_active_status(cx, &arg(a, 0, Value::Null), arg(a, 1, b(true)).to_bool()))),
        ("acf_get_field_group_style", |cx, a| g::acf_get_field_group_style(cx, &arg(a, 0, Value::Null))),
        ("acf_prepare_field_group_for_export", |cx, a| g::acf_prepare_field_group_for_export(cx, arg(a, 0, php::empty_array()))),
        ("acf_prepare_field_group_for_import", |cx, a| g::acf_prepare_field_group_for_import(cx, arg(a, 0, Value::Null))),
        ("acf_import_field_group", |cx, a| g::acf_import_field_group(cx, arg(a, 0, Value::Null))),
        ("acf_field_group_has_location_type", |cx, a| b(g::acf_field_group_has_location_type(cx, arg(a, 0, Value::Int(0)).to_int(), &php::str_of(&arg(a, 1, s("")))))),
        ("acf_get_field_group_title", |cx, a| g::acf_get_field_group_title(cx, &arg(a, 0, Value::Null))),
        // acf-field-functions.php
        ("acf_get_field", |cx, a| f::acf_get_field(cx, &arg(a, 0, Value::Int(0)))),
        ("acf_get_raw_field", |cx, a| f::acf_get_raw_field(cx, &arg(a, 0, Value::Int(0)))),
        ("acf_is_field_key", |cx, a| b(f::acf_is_field_key(cx, &arg(a, 0, s(""))))),
        ("acf_validate_field", |cx, a| f::acf_validate_field(cx, arg(a, 0, php::empty_array()))),
        ("acf_get_fields", |cx, a| f::acf_get_fields(cx, &arg(a, 0, Value::Null))),
        ("acf_get_raw_fields", |cx, a| f::acf_get_raw_fields(cx, &arg(a, 0, Value::Int(0)))),
        ("acf_get_field_count", |cx, a| f::acf_get_field_count(cx, &arg(a, 0, Value::Null))),
        ("acf_clone_field", |cx, a| f::acf_clone_field(cx, arg(a, 0, Value::Null), &arg(a, 1, Value::Null))),
        ("acf_prepare_field", |cx, a| f::acf_prepare_field(cx, arg(a, 0, Value::Null))),
        ("acf_update_field", |cx, a| {
            let specific: Vec<String> = php::values(&arg(a, 1, php::empty_array())).iter().map(php::str_of).collect();
            f::acf_update_field(cx, arg(a, 0, Value::Null), &specific)
        }),
        ("acf_delete_field", |cx, a| b(f::acf_delete_field(cx, &arg(a, 0, Value::Int(0))))),
        ("acf_trash_field", |cx, a| b(f::acf_trash_field(cx, &arg(a, 0, Value::Int(0))))),
        ("acf_untrash_field", |cx, a| b(f::acf_untrash_field(cx, &arg(a, 0, Value::Int(0))))),
        ("acf_get_sub_field", |cx, a| f::acf_get_sub_field(cx, &arg(a, 0, Value::Null), &arg(a, 1, Value::Null))),
        ("acf_search_fields", |_cx, a| f::acf_search_fields(&arg(a, 0, Value::Null), &arg(a, 1, Value::Null))),
        ("acf_is_field", |_cx, a| b(f::acf_is_field(&arg(a, 0, b(false))))),
        ("acf_get_field_ancestors", |cx, a| f::acf_get_field_ancestors(cx, &arg(a, 0, Value::Null))),
        ("acf_prepare_fields_for_export", |cx, a| f::acf_prepare_fields_for_export(cx, &arg(a, 0, php::empty_array()))),
        ("acf_prepare_field_for_export", |cx, a| f::acf_prepare_field_for_export(cx, arg(a, 0, Value::Null))),
        ("acf_prepare_fields_for_import", |cx, a| f::acf_prepare_fields_for_import(cx, &arg(a, 0, php::empty_array()))),
        ("acf_get_field_label", |cx, a| f::acf_get_field_label(cx, &arg(a, 0, Value::Null), &php::str_of(&arg(a, 1, s(""))))),
        // local-fields.php
        ("acf_add_local_field_group", |cx, a| b(l::acf_add_local_field_group(cx, &arg(a, 0, Value::Null)))),
        ("acf_get_local_field_group", |cx, a| l::acf_get_local_field_group(cx, &arg(a, 0, s("")))),
        ("acf_get_local_field_groups", |cx, _a| l::acf_get_local_field_groups(cx)),
        ("acf_is_local_field_group", |cx, a| b(l::acf_is_local_field_group(cx, &arg(a, 0, s(""))))),
        ("acf_get_local_fields", |cx, a| l::acf_get_local_fields(cx, &arg(a, 0, s("")))),
        ("acf_get_local_field", |cx, a| l::acf_get_local_field(cx, &arg(a, 0, s("")))),
        ("acf_add_local_field", |cx, a| { l::acf_add_local_field(cx, &arg(a, 0, Value::Null), arg(a, 1, b(false)).to_bool()); Value::Null }),
        ("acf_is_local_field", |cx, a| b(l::acf_is_local_field(cx, &arg(a, 0, s(""))))),
        ("acf_count_local_field_groups", |cx, _a| Value::Int(l::acf_count_local_field_groups(cx) as i64)),
        ("acf_remove_local_field_group", |cx, a| { l::acf_remove_local_field_group(cx, &arg(a, 0, s(""))); Value::Null }),
        ("acf_slugify", |cx, a| s(&crate::includes::acf_helper_functions::acf_slugify(cx, &php::str_of(&arg(a, 0, s(""))), &php::str_of(&arg(a, 1, s("-")))))),
        // api-helpers.php / acf-wp-functions.php
        ("acf_get_valid_post_id", |cx, a| h::acf_get_valid_post_id(cx, arg(a, 0, Value::Int(0)))),
        ("acf_decode_post_id", |cx, a| crate::includes::acf_wp_functions::acf_decode_post_id(cx, &arg(a, 0, Value::Int(0)))),
        ("acf_parse_types", |_cx, a| h::acf_parse_types(&arg(a, 0, php::empty_array()))),
        ("acf_esc_html", |cx, a| crate::includes::acf_input_functions::acf_esc_html(cx, &arg(a, 0, s("")))),
        ("acf_get_url", |cx, a| s(&crate::includes::acf_utility_functions::acf_get_url(cx, &php::str_of(&arg(a, 0, s("")))))),
        ("acf_get_setting", |cx, a| h::acf_get_setting(cx, &php::str_of(&arg(a, 0, s(""))), arg(a, 1, Value::Null))),
        ("acf_idify", |_cx, a| s(&h::acf_idify(&php::str_of(&arg(a, 0, s("")))))),
        ("acf_get_array", |_cx, a| h::acf_get_array(&arg(a, 0, b(false)), &php::str_of(&arg(a, 1, s(""))))),
        ("acf_get_numeric", |_cx, a| h::acf_get_numeric(&arg(a, 0, s("")))),
        ("acf_numval", |_cx, a| h::acf_numval(&arg(a, 0, Value::Null))),
        ("acf_decode_choices", |_cx, a| crate::includes::fields::class_acf_field_select::acf_decode_choices(&arg(a, 0, s("")), arg(a, 1, b(false)).to_bool())),
        // acf-meta-functions.php / acf-value-functions.php
        ("acf_get_meta", |cx, a| m::acf_get_meta(cx, &arg(a, 0, Value::Int(0)))),
        ("acf_get_metadata", |cx, a| m::acf_get_metadata(cx, &arg(a, 0, Value::Int(0)), &php::str_of(&arg(a, 1, s(""))), arg(a, 2, b(false)).to_bool())),
        ("acf_update_metadata", |cx, a| m::acf_update_metadata(cx, &arg(a, 0, Value::Int(0)), &php::str_of(&arg(a, 1, s(""))), arg(a, 2, s("")), arg(a, 3, b(false)).to_bool())),
        ("acf_delete_metadata", |cx, a| m::acf_delete_metadata(cx, &arg(a, 0, Value::Int(0)), &php::str_of(&arg(a, 1, s(""))), arg(a, 2, b(false)).to_bool())),
        ("acf_get_option_meta", |cx, a| m::acf_get_option_meta(cx, &php::str_of(&arg(a, 0, s(""))))),
        ("acf_copy_metadata", |cx, a| { m::acf_copy_metadata(cx, &arg(a, 0, Value::Int(0)), &arg(a, 1, Value::Int(0))); Value::Null }),
        ("acf_get_meta_field", |cx, a| m::acf_get_meta_field(cx, &arg(a, 0, Value::Int(0)), &arg(a, 1, Value::Int(0)))),
        ("acf_get_reference", |cx, a| v::acf_get_reference(cx, &php::str_of(&arg(a, 0, s(""))), &arg(a, 1, Value::Int(0)))),
        ("acf_get_value", |cx, a| v::acf_get_value(cx, &arg(a, 0, Value::Int(0)), &arg(a, 1, Value::Null))),
        ("acf_format_value", |cx, a| v::acf_format_value(cx, arg(a, 0, Value::Null), &arg(a, 1, Value::Int(0)), &arg(a, 2, Value::Null), arg(a, 3, b(false)).to_bool())),
        ("acf_update_value", |cx, a| v::acf_update_value(cx, arg(a, 0, Value::Null), &arg(a, 1, Value::Int(0)), &arg(a, 2, Value::Null))),
        ("acf_update_values", |cx, a| { v::acf_update_values(cx, &arg(a, 0, php::empty_array()), &arg(a, 1, Value::Int(0))); Value::Null }),
        ("acf_delete_value", |cx, a| v::acf_delete_value(cx, &arg(a, 0, Value::Int(0)), &arg(a, 1, Value::Null))),
        // api-template.php
        ("get_field", |cx, a| t::get_field(cx, &arg(a, 0, s("")), post_id(a, 1), arg(a, 2, b(true)).to_bool(), arg(a, 3, b(false)).to_bool())),
        ("the_field", |cx, a| { t::the_field(cx, &arg(a, 0, s("")), post_id(a, 1), arg(a, 2, b(true)).to_bool()); Value::Null }),
        ("get_field_object", |cx, a| t::get_field_object(cx, &arg(a, 0, s("")), post_id(a, 1), arg(a, 2, b(true)).to_bool(), arg(a, 3, b(true)).to_bool(), arg(a, 4, b(false)).to_bool())),
        ("get_fields", |cx, a| t::get_fields(cx, post_id(a, 0), arg(a, 1, b(true)).to_bool(), arg(a, 2, b(false)).to_bool())),
        ("get_field_objects", |cx, a| t::get_field_objects(cx, post_id(a, 0), arg(a, 1, b(true)).to_bool(), arg(a, 2, b(true)).to_bool(), arg(a, 3, b(false)).to_bool())),
        ("update_field", |cx, a| t::update_field(cx, &arg(a, 0, s("")), arg(a, 1, Value::Null), post_id(a, 2))),
        ("delete_field", |cx, a| t::delete_field(cx, &arg(a, 0, s("")), post_id(a, 1))),
        ("acf_maybe_get_field", |cx, a| t::acf_maybe_get_field(cx, &arg(a, 0, s("")), post_id(a, 1), arg(a, 2, b(true)).to_bool())),
        ("have_rows", |cx, a| b(t::have_rows(cx, &arg(a, 0, s("")), post_id(a, 1)))),
        ("the_row", |cx, a| t::the_row(cx, arg(a, 0, b(false)).to_bool())),
        ("get_row", |cx, a| t::get_row(cx, arg(a, 0, b(false)).to_bool())),
        ("get_row_index", |cx, _a| Value::Int(t::get_row_index(cx))),
        ("get_sub_field", |cx, a| t::get_sub_field(cx, &arg(a, 0, s("")), arg(a, 1, b(true)).to_bool(), arg(a, 2, b(false)).to_bool())),
        ("the_sub_field", |cx, a| { t::the_sub_field(cx, &arg(a, 0, s("")), arg(a, 1, b(true)).to_bool()); Value::Null }),
        ("get_sub_field_object", |cx, a| t::get_sub_field_object(cx, &arg(a, 0, s("")), arg(a, 1, b(true)).to_bool(), arg(a, 2, b(true)).to_bool(), arg(a, 3, b(false)).to_bool())),
        ("get_row_layout", |cx, _a| t::get_row_layout(cx)),
        ("reset_rows", |cx, _a| b(t::reset_rows(cx))),
        // local-meta.php
        ("acf_setup_meta", |cx, a| {
            crate::includes::local_meta::acf_setup_meta(
                cx,
                arg(a, 0, php::empty_array()),
                arg(a, 1, Value::Int(0)),
                arg(a, 2, b(false)).to_bool(),
            )
        }),
        ("acf_reset_meta", |cx, a| {
            crate::includes::local_meta::acf_reset_meta(cx, arg(a, 0, Value::Int(0)));
            Value::Null
        }),
        // validation.php
        ("acf_add_validation_error", |cx, a| {
            crate::includes::validation::acf_add_validation_error(
                cx,
                arg(a, 0, s("")),
                &php::str_of(&arg(a, 1, s(""))),
            );
            Value::Null
        }),
        ("acf_get_validation_errors", |cx, _a| {
            crate::includes::validation::acf_get_validation_errors(cx)
        }),
        ("acf_get_validation_error", |cx, a| {
            crate::includes::validation::acf_get_validation_error(cx, &arg(a, 0, s("")))
        }),
        ("acf_reset_validation_errors", |cx, _a| {
            crate::includes::validation::acf_reset_validation_errors(cx);
            Value::Null
        }),
        ("acf_validate_save_post", |cx, a| {
            b(crate::includes::validation::acf_validate_save_post(
                cx,
                arg(a, 0, b(false)).to_bool(),
            ))
        }),
        ("acf_validate_values", |cx, a| {
            crate::includes::validation::acf_validate_values(
                cx,
                &arg(a, 0, php::empty_array()),
                &php::str_of(&arg(a, 1, s(""))),
            );
            Value::Null
        }),
        ("acf_validate_value", |cx, a| {
            b(crate::includes::validation::acf_validate_value(
                cx,
                &arg(a, 0, Value::Null),
                &arg(a, 1, php::empty_array()),
                &arg(a, 2, s("")),
            ))
        }),
        // local-json.php
        ("acf_get_local_json_files", |cx, a| {
            crate::includes::local_json::acf_get_local_json_files(
                cx,
                &php::str_of(&arg(a, 0, s("acf-field-group"))),
            )
        }),
        ("acf_json_encode", |_cx, a| {
            s(&h::acf_json_encode(&arg(a, 0, php::empty_array())))
        }),
        ("acf_update_setting", |cx, a| {
            h::acf_update_setting(
                cx,
                &php::str_of(&arg(a, 0, s(""))),
                arg(a, 1, Value::Null),
            )
        }),
    ];
    c.extend(type_calls!(
        "text", "textarea", "number", "range", "email", "url", "password", "select", "checkbox",
        "radio", "button_group", "true_false"
    ));
    c
}
