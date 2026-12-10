//! includes/api/api-template.php: the theme-facing API (`get_field()` and
//! friends). Row functions for repeater/flexible content (`add_row`,
//! `update_row`, ...) belong to the pro fields lane.

use super::super::acf_field_functions::{
    acf_get_field, acf_get_sub_field, acf_get_valid_field, acf_is_field_key,
};
use super::super::acf_meta_functions::{acf_get_meta, acf_get_meta_field};
use super::super::acf_value_functions::{
    acf_delete_value, acf_format_value, acf_get_value, acf_update_value,
};
use super::super::fields::{acf_field_type_supports, acf_get_field_type_have_rows};
use super::super::r#loop::{acf_add_loop, acf_get_loop, acf_remove_loop, acf_update_loop};
use super::api_helpers::{
    acf_extract_var, acf_get_data, acf_get_setting, acf_get_valid_post_id, acf_maybe_get,
    acf_set_data,
};
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, output};

fn active() -> Value {
    s("active")
}

pub use super::super::acf_input_functions::acf_esc_html;

/// `map_deep( $value, 'acf_esc_html' )`.
fn esc_deep<C: ScfContext>(cx: &mut C, value: &Value) -> Value {
    match value {
        Value::Array(a) => {
            let mut out = PhpArray::new();
            for (k, v) in a.iter() {
                out.insert(k.clone(), esc_deep(cx, v));
            }
            Value::Array(out)
        }
        other => acf_esc_html(cx, other),
    }
}

/// The shared "format, optionally escaped" step of the getters.
fn format_for_output<C: ScfContext>(
    cx: &mut C,
    value: Value,
    post_id: &Value,
    field: &Value,
    escape_html: bool,
) -> Value {
    if !escape_html {
        return acf_format_value(cx, value, post_id, field, false);
    }
    let ty = php::at_str(field, "type");
    if acf_field_type_supports(cx, &ty, "escaping_html", Value::Bool(false)).to_bool() {
        return acf_format_value(cx, value, post_id, field, true);
    }
    let new_value = acf_format_value(cx, value, post_id, field, false);
    esc_deep(cx, &new_value)
}

/// `get_field( $selector, $post_id, $format_value, $escape_html )`.
pub fn get_field<C: ScfContext>(
    cx: &mut C,
    selector: &Value,
    post_id: Value,
    format_value: bool,
    escape_html: bool,
) -> Value {
    let post_id = acf_get_valid_post_id(cx, post_id);
    let mut field = acf_maybe_get_field(cx, selector, post_id.clone(), true);
    let mut format_value = format_value;
    let mut dummy = false;
    if !field.to_bool() {
        field = acf_get_valid_field(
            cx,
            php::assoc([("name", selector.clone()), ("key", s("")), ("type", s(""))]),
        );
        format_value = false;
        dummy = true;
    }
    let mut value = acf_get_value(cx, &post_id, &field);
    if !dummy && !format_value && escape_html {
        // _doing_it_wrong(): returning escaped HTML needs format_value.
        return Value::Bool(false);
    }
    if format_value {
        value = format_for_output(cx, value, &post_id, &field, escape_html);
    }
    if dummy && escape_html {
        value = esc_deep(cx, &value);
    }
    value
}

/// `implode( ', ', $value )` for the_field()/the_sub_field().
fn implode(value: &Value) -> Value {
    let parts: Vec<String> = php::values(value).iter().map(php::str_of).collect();
    s(&parts.join(", "))
}

/// `the_field( $selector, $post_id, $format_value )`.
pub fn the_field<C: ScfContext>(cx: &mut C, selector: &Value, post_id: Value, format_value: bool) {
    let field = get_field_object(
        cx,
        selector,
        post_id.clone(),
        format_value,
        true,
        format_value,
    );
    let mut value = if field.to_bool() {
        php::at(&field, "value")
    } else {
        get_field(cx, selector, post_id.clone(), format_value, format_value)
    };
    if php::is_array(&value) {
        value = implode(&value);
    }
    if !php::is_scalar(&value) {
        return;
    }
    if !format_value {
        value = acf_esc_html(cx, &value);
    }
    let mut unescaped = get_field(cx, selector, post_id.clone(), format_value, false);
    if php::is_array(&unescaped) {
        unescaped = implode(&unescaped);
    }
    if !php::is_scalar(&unescaped) {
        unescaped = Value::Bool(false);
    }
    let field_type = if php::is_array(&field) && php::isset(&field, "type") {
        php::at(&field, "type")
    } else {
        s("text")
    };
    let allow = wprs_hooks::apply_filters(
        cx,
        "acf/the_field/allow_unsafe_html",
        Value::Bool(false),
        &[selector.clone(), post_id.clone(), field_type, field.clone()],
    );
    if allow.to_bool() {
        value = unescaped;
    } else if !php::identical(&unescaped, &Value::Bool(false))
        && value.to_string_bytes() != unescaped.to_string_bytes()
    {
        wprs_hooks::do_action(
            cx,
            "acf/removed_unsafe_html",
            &[s("the_field"), selector.clone(), field, post_id],
        );
    }
    output::echo(cx, &php::str_of(&value));
}

/// `get_field_object( $selector, $post_id, $format_value, $load_value, $escape_html )`.
pub fn get_field_object<C: ScfContext>(
    cx: &mut C,
    selector: &Value,
    post_id: Value,
    format_value: bool,
    load_value: bool,
    escape_html: bool,
) -> Value {
    let post_id = acf_get_valid_post_id(cx, post_id);
    let mut field = acf_maybe_get_field(cx, selector, post_id.clone(), true);
    if !field.to_bool() {
        return Value::Bool(false);
    }
    if load_value {
        let v = acf_get_value(cx, &post_id, &field);
        php::set(&mut field, "value", v);
    }
    if !format_value && escape_html {
        php::set(&mut field, "value", Value::Bool(false));
        return field;
    }
    if load_value && format_value {
        let v = php::at(&field, "value");
        let v = format_for_output(cx, v, &post_id, &field, escape_html);
        php::set(&mut field, "value", v);
    }
    field
}

/// `acf_maybe_get_field( $selector, $post_id, $strict )`.
pub fn acf_maybe_get_field<C: ScfContext>(
    cx: &mut C,
    selector: &Value,
    post_id: Value,
    strict: bool,
) -> Value {
    if acf_is_field_key(cx, selector) {
        return acf_get_field(cx, selector);
    }
    let post_id = acf_get_valid_post_id(cx, post_id);
    let field = acf_get_meta_field(cx, selector, &post_id);
    if field.to_bool() {
        return field;
    }
    if !strict {
        return acf_get_field(cx, selector);
    }
    Value::Bool(false)
}

/// `acf_maybe_get_sub_field( $selectors, $post_id, $strict )`.
pub fn acf_maybe_get_sub_field<C: ScfContext>(
    cx: &mut C,
    selectors: &Value,
    post_id: Value,
    strict: bool,
) -> Value {
    if !php::is_array(selectors) || php::count(selectors) < 3 {
        return Value::Bool(false);
    }
    let offset = acf_get_setting(cx, "row_index_offset", Value::Null).to_int();
    let mut selectors = selectors.clone();
    let selector = acf_extract_var(&mut selectors, "0", Value::Null);
    let selectors = php::values(&selectors);
    let mut field = acf_maybe_get_field(cx, &selector, post_id, strict);
    if !field.to_bool() {
        return Value::Bool(false);
    }
    let mut j = 0;
    while j < selectors.len() {
        let sub_i = selectors[j].to_int();
        let sub_s = selectors.get(j + 1).cloned().unwrap_or(Value::Null);
        let field_name = php::at_str(&field, "name");
        field = acf_get_sub_field(cx, &sub_s, &field);
        if !field.to_bool() {
            return Value::Bool(false);
        }
        let name = format!(
            "{field_name}_{}_{}",
            sub_i - offset,
            php::at_str(&field, "name")
        );
        php::set(&mut field, "name", s(&name));
        j += 2;
    }
    field
}

/// `get_fields( $post_id, $format_value, $escape_html )`.
pub fn get_fields<C: ScfContext>(
    cx: &mut C,
    post_id: Value,
    format_value: bool,
    escape_html: bool,
) -> Value {
    if !format_value && escape_html {
        return Value::Bool(false);
    }
    let fields = get_field_objects(cx, post_id, format_value, true, escape_html);
    if !fields.to_bool() {
        return Value::Bool(false);
    }
    let mut out = PhpArray::new();
    if let Value::Array(a) = &fields {
        for (k, f) in a.iter() {
            out.insert(k.clone(), php::at(f, "value"));
        }
    }
    Value::Array(out)
}

/// `get_field_objects( $post_id, $format_value, $load_value, $escape_html )`.
pub fn get_field_objects<C: ScfContext>(
    cx: &mut C,
    post_id: Value,
    format_value: bool,
    load_value: bool,
    escape_html: bool,
) -> Value {
    let post_id = acf_get_valid_post_id(cx, post_id);
    let meta = acf_get_meta(cx, &post_id);
    if php::empty(&meta) {
        return Value::Bool(false);
    }
    let mut fields = PhpArray::new();
    let entries: Vec<(php::Key, Value)> = php::as_array(&meta)
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (k, _) in entries {
        let key = match &k {
            php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            php::Key::Int(n) => n.to_string(),
        };
        let reference = php::at(&meta, &format!("_{key}"));
        if !php::isset(&meta, &format!("_{key}"))
            || (!php::is_string(&reference) && !php::is_numeric(&reference))
        {
            continue;
        }
        let mut field = acf_get_field(cx, &reference);
        let key_value = match &k {
            php::Key::String(b) => Value::String(b.clone()),
            php::Key::Int(n) => Value::Int(*n),
        };
        if !field.to_bool() || !php::identical(&php::at(&field, "name"), &key_value) {
            continue;
        }
        if load_value {
            let v = acf_get_value(cx, &post_id, &field);
            php::set(&mut field, "value", v);
        }
        if !format_value && escape_html {
            php::set(&mut field, "value", Value::Bool(false));
        }
        if load_value && format_value {
            let v = php::at(&field, "value");
            let v = format_for_output(cx, v, &post_id, &field, escape_html);
            php::set(&mut field, "value", v);
        }
        fields.insert(k, field);
    }
    if fields.is_empty() {
        return Value::Bool(false);
    }
    Value::Array(fields)
}

/// `have_rows( $selector, $post_id )`.
pub fn have_rows<C: ScfContext>(cx: &mut C, selector: &Value, post_id: Value) -> bool {
    let original = post_id.clone();
    let post_id = acf_get_valid_post_id(cx, post_id);
    let key = format!(
        "selector={}/post_id={}",
        php::str_of(selector),
        php::str_of(&post_id)
    );
    let mut active_loop = acf_get_loop(cx, &active(), None);
    let prev_loop = acf_get_loop(cx, &s("previous"), None);
    let mut new_loop = "";
    let mut sub_field = Value::Bool(false);
    if !active_loop.to_bool() {
        new_loop = "parent";
    } else if key != php::at_str(&active_loop, "key") {
        let mut sub_field_exists = false;
        sub_field = acf_get_sub_field(cx, selector, &php::at(&active_loop, "field"));
        if sub_field.to_bool() {
            let i = php::at(&active_loop, "i");
            let row = php::get_key(
                &php::at(&active_loop, "value"),
                &super::super::class_acf_data::key_of(&i),
            )
            .cloned()
            .unwrap_or(Value::Null);
            sub_field_exists = php::isset(&row, &php::at_str(&sub_field, "key"));
        }
        if !post_id.loose_eq(&php::at(&active_loop, "post_id")) {
            if php::empty(&original) && sub_field_exists {
                new_loop = "child";
            } else if prev_loop.to_bool() && php::at(&prev_loop, "post_id").loose_eq(&post_id) {
                acf_remove_loop(cx, &active());
                active_loop = prev_loop.clone();
            } else {
                new_loop = "parent";
            }
        } else if !selector.loose_eq(&php::at(&active_loop, "selector")) {
            if sub_field_exists {
                new_loop = "child";
            } else if prev_loop.to_bool()
                && php::at(&prev_loop, "selector").loose_eq(selector)
                && php::at(&prev_loop, "post_id").loose_eq(&post_id)
            {
                acf_remove_loop(cx, &active());
                active_loop = prev_loop.clone();
            } else {
                new_loop = "parent";
            }
        }
    }
    if !new_loop.is_empty() {
        let mut args = php::assoc([
            ("key", s(&key)),
            ("selector", selector.clone()),
            ("post_id", post_id.clone()),
            ("name", Value::Null),
            ("value", Value::Null),
            ("field", Value::Null),
            ("i", Value::Int(-1)),
        ]);
        if new_loop == "parent" {
            let field = get_field_object(cx, selector, post_id.clone(), false, true, false);
            if field.to_bool() {
                let mut f = field.clone();
                php::unset(&mut f, "value");
                php::set(&mut args, "field", f);
                php::set(&mut args, "value", php::at(&field, "value"));
                php::set(&mut args, "name", php::at(&field, "name"));
            }
        } else {
            let i = php::at(&active_loop, "i");
            let row = php::get_key(
                &php::at(&active_loop, "value"),
                &super::super::class_acf_data::key_of(&i),
            )
            .cloned()
            .unwrap_or(Value::Null);
            php::set(&mut args, "field", sub_field.clone());
            php::set(
                &mut args,
                "value",
                php::at(&row, &php::at_str(&sub_field, "key")),
            );
            let name = format!(
                "{}_{}_{}",
                php::at_str(&active_loop, "name"),
                php::str_of(&i),
                php::at_str(&sub_field, "name")
            );
            php::set(&mut args, "name", s(&name));
            php::set(&mut args, "post_id", php::at(&active_loop, "post_id"));
        }
        let value = php::at(&args, "value");
        if !value.to_bool() || !php::is_array(&value) {
            return false;
        }
        let ty = php::at_str(&php::at(&args, "field"), "type");
        if acf_get_field_type_have_rows(cx, &ty) == Some("single") {
            php::set(&mut args, "value", php::list([value]));
        }
        active_loop = acf_add_loop(cx, &args);
    }
    if active_loop.to_bool() {
        let next = php::at(&active_loop, "i").to_int() + 1;
        let value = php::at(&active_loop, "value");
        if php::get_key(&value, &php::Key::Int(next)).is_some_and(|v| !matches!(v, Value::Null)) {
            return true;
        }
    }
    acf_remove_loop(cx, &active());
    false
}

/// `the_row( $format )`.
pub fn the_row<C: ScfContext>(cx: &mut C, format: bool) -> Value {
    let i = acf_get_loop(cx, &active(), Some("i")).to_int() + 1;
    acf_update_loop(cx, &active(), "i", Value::Int(i));
    get_row(cx, format)
}

/// `get_row( $format )`.
pub fn get_row<C: ScfContext>(cx: &mut C, format: bool) -> Value {
    let l = acf_get_loop(cx, &active(), None);
    if !l.to_bool() {
        return Value::Bool(false);
    }
    let i = php::str_of(&php::at(&l, "i"));
    let mut value = acf_maybe_get(&php::at(&l, "value"), &i, Value::Null);
    if !value.to_bool() {
        return Value::Bool(false);
    }
    if format {
        let field = php::at(&l, "field");
        let post_id = php::at(&l, "post_id");
        let ty = php::at_str(&field, "type");
        if acf_get_field_type_have_rows(cx, &ty) == Some("single") {
            value = acf_format_value(cx, value, &post_id, &field, false);
        } else {
            let all = acf_format_value(cx, php::at(&l, "value"), &post_id, &field, false);
            value = acf_maybe_get(&all, &i, Value::Null);
        }
    }
    value
}

/// `get_row_index()`.
pub fn get_row_index<C: ScfContext>(cx: &mut C) -> i64 {
    let i = acf_get_loop(cx, &active(), Some("i")).to_int();
    let offset = acf_get_setting(cx, "row_index_offset", Value::Null).to_int();
    offset + i
}

/// `the_row_index()`.
pub fn the_row_index<C: ScfContext>(cx: &mut C) {
    let i = get_row_index(cx);
    output::echo(cx, &i.to_string());
}

/// `get_row_sub_field( $selector )`.
pub fn get_row_sub_field<C: ScfContext>(cx: &mut C, selector: &Value) -> Value {
    let row = acf_get_loop(cx, &active(), None);
    if !row.to_bool() {
        return Value::Bool(false);
    }
    let mut sub = acf_get_sub_field(cx, selector, &php::at(&row, "field"));
    if !sub.to_bool() {
        return Value::Bool(false);
    }
    let name = format!(
        "{}_{}_{}",
        php::at_str(&row, "name"),
        php::at_str(&row, "i"),
        php::at_str(&sub, "name")
    );
    php::set(&mut sub, "name", s(&name));
    sub
}

/// `get_row_sub_value( $selector )`.
pub fn get_row_sub_value<C: ScfContext>(cx: &mut C, selector: &str) -> Value {
    let row = acf_get_loop(cx, &active(), None);
    if !row.to_bool() {
        return Value::Null;
    }
    let i = php::at(&row, "i");
    let r = php::get_key(
        &php::at(&row, "value"),
        &super::super::class_acf_data::key_of(&i),
    )
    .cloned()
    .unwrap_or(Value::Null);
    if php::isset(&r, selector) {
        php::at(&r, selector)
    } else {
        Value::Null
    }
}

/// `reset_rows()`.
pub fn reset_rows<C: ScfContext>(cx: &mut C) -> bool {
    acf_remove_loop(cx, &active());
    true
}

/// `has_sub_field( $field_name, $post_id )` / `has_sub_fields()`.
pub fn has_sub_field<C: ScfContext>(cx: &mut C, field_name: &Value, post_id: Value) -> bool {
    let r = have_rows(cx, field_name, post_id);
    if r {
        the_row(cx, false);
    }
    r
}

/// `get_sub_field( $selector, $format_value, $escape_html )`.
pub fn get_sub_field<C: ScfContext>(
    cx: &mut C,
    selector: &Value,
    format_value: bool,
    escape_html: bool,
) -> Value {
    let sub = get_sub_field_object(cx, selector, format_value, true, escape_html);
    if !sub.to_bool() {
        return Value::Bool(false);
    }
    php::at(&sub, "value")
}

/// `the_sub_field( $field_name, $format_value )`.
pub fn the_sub_field<C: ScfContext>(cx: &mut C, field_name: &Value, format_value: bool) {
    let field = get_sub_field_object(cx, field_name, format_value, true, format_value);
    let mut value = if php::is_array(&field) && php::isset(&field, "value") {
        php::at(&field, "value")
    } else {
        Value::Bool(false)
    };
    if php::is_array(&value) {
        value = implode(&value);
    }
    if !php::is_scalar(&value) {
        return;
    }
    if !format_value {
        value = acf_esc_html(cx, &value);
    }
    let unescaped_field = get_sub_field_object(cx, field_name, format_value, true, false);
    let mut unescaped = if php::is_array(&unescaped_field) && php::isset(&unescaped_field, "value")
    {
        php::at(&unescaped_field, "value")
    } else {
        Value::Bool(false)
    };
    if php::is_array(&unescaped) {
        unescaped = implode(&unescaped);
    }
    if !php::is_scalar(&unescaped) {
        unescaped = Value::Bool(false);
    }
    let field_type = if php::is_array(&field) && php::isset(&field, "type") {
        php::at(&field, "type")
    } else {
        s("text")
    };
    let allow = wprs_hooks::apply_filters(
        cx,
        "acf/the_field/allow_unsafe_html",
        Value::Bool(false),
        &[
            field_name.clone(),
            s("sub_field"),
            field_type,
            field.clone(),
        ],
    );
    if allow.to_bool() {
        value = unescaped;
    } else if !php::identical(&unescaped, &Value::Bool(false))
        && value.to_string_bytes() != unescaped.to_string_bytes()
    {
        wprs_hooks::do_action(
            cx,
            "acf/removed_unsafe_html",
            &[
                s("the_sub_field"),
                field_name.clone(),
                field,
                Value::Bool(false),
            ],
        );
    }
    output::echo(cx, &php::str_of(&value));
}

/// `get_sub_field_object( $selector, $format_value, $load_value, $escape_html )`.
pub fn get_sub_field_object<C: ScfContext>(
    cx: &mut C,
    selector: &Value,
    format_value: bool,
    load_value: bool,
    escape_html: bool,
) -> Value {
    let row = acf_get_loop(cx, &active(), None);
    if !row.to_bool() {
        return Value::Bool(false);
    }
    let mut sub = get_row_sub_field(cx, selector);
    if !sub.to_bool() {
        return Value::Bool(false);
    }
    if load_value {
        let v = get_row_sub_value(cx, &php::at_str(&sub, "key"));
        php::set(&mut sub, "value", v);
    }
    if !format_value && escape_html {
        php::set(&mut sub, "value", Value::Bool(false));
    }
    if load_value && format_value {
        let post_id = php::at(&row, "post_id");
        let v = php::at(&sub, "value");
        let v = format_for_output(cx, v, &post_id, &sub, escape_html);
        php::set(&mut sub, "value", v);
    }
    sub
}

/// `get_row_layout()`.
pub fn get_row_layout<C: ScfContext>(cx: &mut C) -> Value {
    let row = get_row(cx, false);
    if php::isset(&row, "acf_fc_layout") {
        return php::at(&row, "acf_fc_layout");
    }
    Value::Bool(false)
}

/// `_acf_update_api_value( $value, $post_id, $field )`.
fn update_api_value<C: ScfContext>(
    cx: &mut C,
    value: Value,
    post_id: &Value,
    field: &Value,
) -> Value {
    let was = acf_get_data(cx, "acf_saving_submitted_values");
    acf_set_data(cx, "acf_saving_submitted_values", Value::Bool(false));
    let out = acf_update_value(cx, value, post_id, field);
    acf_set_data(cx, "acf_saving_submitted_values", was);
    out
}

/// `update_field( $selector, $value, $post_id )`.
pub fn update_field<C: ScfContext>(
    cx: &mut C,
    selector: &Value,
    value: Value,
    post_id: Value,
) -> Value {
    let post_id = acf_get_valid_post_id(cx, post_id);
    let mut field = acf_maybe_get_field(cx, selector, post_id.clone(), false);
    if !field.to_bool() {
        field = acf_get_valid_field(
            cx,
            php::assoc([("name", selector.clone()), ("key", s("")), ("type", s(""))]),
        );
    }
    update_api_value(cx, value, &post_id, &field)
}

/// `update_sub_field( $selector, $value, $post_id )`.
pub fn update_sub_field<C: ScfContext>(
    cx: &mut C,
    selector: &Value,
    value: Value,
    post_id: Value,
) -> Value {
    let (post_id, sub) = if php::is_array(selector) {
        let post_id = acf_get_valid_post_id(cx, post_id);
        let sub = acf_maybe_get_sub_field(cx, selector, post_id.clone(), false);
        (post_id, sub)
    } else {
        let post_id = acf_get_loop(cx, &active(), Some("post_id"));
        let sub = get_row_sub_field(cx, selector);
        (post_id, sub)
    };
    if !sub.to_bool() {
        return Value::Bool(false);
    }
    update_api_value(cx, value, &post_id, &sub)
}

/// `delete_field( $selector, $post_id )`.
pub fn delete_field<C: ScfContext>(cx: &mut C, selector: &Value, post_id: Value) -> Value {
    let post_id = acf_get_valid_post_id(cx, post_id);
    let field = acf_maybe_get_field(cx, selector, post_id.clone(), true);
    if field.to_bool() {
        acf_delete_value(cx, &post_id, &field)
    } else {
        Value::Bool(false)
    }
}

/// `delete_sub_field( $selector, $post_id )`.
pub fn delete_sub_field<C: ScfContext>(cx: &mut C, selector: &Value, post_id: Value) -> Value {
    update_sub_field(cx, selector, Value::Null, post_id)
}

/// `add_row( $selector, $row = false, $post_id = false )`.
pub fn add_row<C: ScfContext>(cx: &mut C, selector: &Value, row: Value, post_id: Value) -> Value {
    let post_id = acf_get_valid_post_id(cx, post_id);
    let field = acf_maybe_get_field(cx, selector, post_id.clone(), true);
    if !field.to_bool() {
        return Value::Bool(false);
    }
    let mut value = acf_get_value(cx, &post_id, &field);
    if !php::is_array(&value) {
        value = php::empty_array();
    }
    php::push_value(&mut value, row);
    let count = php::as_array(&value).len() as i64;
    update_api_value(cx, value, &post_id, &field);
    Value::Int(count)
}

/// `update_row( $selector, $i = 1, $row = false, $post_id = false )`.
pub fn update_row<C: ScfContext>(
    cx: &mut C,
    selector: &Value,
    i: i64,
    row: Value,
    post_id: Value,
) -> bool {
    let post_id = acf_get_valid_post_id(cx, post_id);
    let field = acf_maybe_get_field(cx, selector, post_id.clone(), true);
    if !field.to_bool() {
        return false;
    }
    let offset = acf_get_setting(cx, "row_index_offset", Value::Int(1)).to_int();
    let idx = i - offset;
    if idx < 0 {
        return false;
    }
    let mut value = acf_get_value(cx, &post_id, &field);
    if !php::is_array(&value) {
        return false;
    }
    if let Value::Array(ref mut arr) = value {
        if arr.get(&php::Key::Int(idx)).is_none() {
            return false;
        }
        arr.insert(php::Key::Int(idx), row);
    }
    update_api_value(cx, value, &post_id, &field);
    true
}

/// `delete_row( $selector, $i = 1, $post_id = false )`.
pub fn delete_row<C: ScfContext>(cx: &mut C, selector: &Value, i: i64, post_id: Value) -> bool {
    let post_id = acf_get_valid_post_id(cx, post_id);
    let field = acf_maybe_get_field(cx, selector, post_id.clone(), true);
    if !field.to_bool() {
        return false;
    }
    let offset = acf_get_setting(cx, "row_index_offset", Value::Int(1)).to_int();
    let idx = i - offset;
    if idx < 0 {
        return false;
    }
    let value = acf_get_value(cx, &post_id, &field);
    let Value::Array(arr) = value else {
        return false;
    };
    if arr.get(&php::Key::Int(idx)).is_none() {
        return false;
    }
    let mut remaining = Vec::new();
    for (k, v) in arr.iter() {
        if *k != php::Key::Int(idx) {
            remaining.push(v.clone());
        }
    }
    update_api_value(cx, php::list(remaining), &post_id, &field);
    true
}

/// `acf_bindings_should_reduce_user_data( $field, $post_id, $context )`.
pub fn acf_bindings_should_reduce_user_data<C: ScfContext>(
    cx: &mut C,
    field: &Value,
    post_id: &Value,
    context: &str,
) -> bool {
    if !php::is_array(field) || php::at_str(field, "type") != "user" {
        return false;
    }
    let allow = wprs_hooks::apply_filters(
        cx,
        "acf/bindings/allow_user_data",
        Value::Bool(false),
        &[field.clone(), post_id.clone(), s(context)],
    );
    !allow.to_bool()
}

/// `acf_bindings_reduce_user_value( $value, $field )`.
pub fn acf_bindings_reduce_user_value(value: Value, field: &Value) -> Value {
    let to_id = |u: Value| -> Value {
        if php::is_array(&u) || matches!(u, Value::Object { .. }) {
            let id = match &u {
                Value::Array(_) => php::get(&u, "ID")
                    .or_else(|| php::get(&u, "id"))
                    .map(Value::to_int)
                    .unwrap_or(0),
                Value::Object { properties, .. } => properties
                    .get_bytes(b"ID")
                    .or_else(|| properties.get_bytes(b"id"))
                    .map(Value::to_int)
                    .unwrap_or(0),
                _ => 0,
            };
            Value::Int(id)
        } else {
            u
        }
    };
    if !php::empty_at(field, "multiple")
        && let Value::Array(arr) = value
    {
        let mut out = PhpArray::new();
        for (k, v) in arr.iter() {
            out.insert(k.clone(), to_id(v.clone()));
        }
        return Value::Array(out);
    }
    if value.to_bool() { to_id(value) } else { value }
}

/// `acf_bindings_flatten_value( $value )`.
pub fn acf_bindings_flatten_value(value: Value) -> Value {
    if let Value::Array(arr) = value {
        let mut parts = Vec::new();
        for (_, item) in arr.iter() {
            if !matches!(item, Value::Null) && !php::is_scalar(item) {
                return Value::Null;
            }
            parts.push(php::str_of(item));
        }
        return s(&parts.join(", "));
    }
    if php::is_scalar(&value) {
        value
    } else {
        Value::Null
    }
}

fn wp_is_block_theme<C: ScfContext>(cx: &mut C) -> bool {
    let stylesheet = php::str_of(&crate::wp::options::get_option(cx, "stylesheet", s("")));
    if stylesheet.is_empty() {
        return false;
    }
    if let Some(root) = cx.host_install_root() {
        let base = root.join("wp-content/themes").join(&stylesheet);
        return base.join("templates/index.html").is_file()
            || base.join("block-templates/index.html").is_file();
    }
    matches!(
        stylesheet.as_str(),
        "twentytwentyfive" | "twentytwentyfour" | "twentytwentythree" | "twentytwentytwo"
    )
}

/// `acf_shortcode( $atts )`: `[acf field="..." post_id="..." format_value="..."]`.
pub fn acf_shortcode<C: ScfContext>(cx: &mut C, atts: &Value) -> Value {
    if !acf_get_setting(cx, "enable_shortcode", Value::Bool(true)).to_bool() {
        return Value::Null;
    }

    if wp_is_block_theme(cx)
        && !cx.hooks().doing_action(Some("the_content"))
        && !wprs_hooks::apply_filters(
            cx,
            "acf/shortcode/allow_in_block_themes_outside_content",
            Value::Bool(false),
            &[],
        )
        .to_bool()
    {
        return Value::Null;
    }

    let defaults = php::as_array(&php::assoc([
        ("field", s("")),
        ("post_id", Value::Bool(false)),
        ("format_value", Value::Bool(true)),
    ]));
    let atts = php::wp_parse_args(atts, &defaults);

    let field_selector = php::at(&atts, "field");
    let raw_post_id = php::at(&atts, "post_id");
    let format_value = wprs_php::wp_validate_boolean(&php::at(&atts, "format_value"));
    let post_id = acf_get_valid_post_id(cx, raw_post_id.clone());
    let decoded = crate::includes::acf_wp_functions::acf_decode_post_id(cx, &post_id);

    let access_already_prevented = wprs_hooks::apply_filters(
        cx,
        "acf/prevent_access_to_unknown_fields",
        Value::Bool(false),
        &[],
    )
    .to_bool();
    let mut filter_applied = false;
    if !access_already_prevented {
        filter_applied = true;
        let cb = wprs_hooks::Callback {
            function: std::sync::Arc::new(|_cx: &mut C, _args: &[Value]| Value::Bool(true)),
            accepted_args: 0,
        };
        cx.hooks().add(
            "acf/prevent_access_to_unknown_fields",
            "__return_true",
            10,
            cb,
        );
    }

    let field = get_field_object(
        cx,
        &field_selector,
        post_id.clone(),
        format_value,
        true,
        true,
    );
    let mut value = if field.to_bool() {
        php::at(&field, "value")
    } else {
        get_field(cx, &field_selector, post_id.clone(), format_value, true)
    };

    let field_type = if php::is_array(&field) && php::isset(&field, "type") {
        php::at_str(&field, "type")
    } else {
        "text".to_string()
    };

    if !crate::includes::fields::acf_field_type_supports(
        cx,
        &field_type,
        "bindings",
        Value::Bool(true),
    )
    .to_bool()
    {
        if filter_applied {
            cx.hooks()
                .remove("acf/prevent_access_to_unknown_fields", "__return_true", 10);
        }
        return Value::Null;
    }

    if php::isset(&field, "allow_in_bindings") && !php::at(&field, "allow_in_bindings").to_bool() {
        if filter_applied {
            cx.hooks()
                .remove("acf/prevent_access_to_unknown_fields", "__return_true", 10);
        }
        return Value::Null;
    }

    if !field.to_bool() {
        if filter_applied {
            cx.hooks()
                .remove("acf/prevent_access_to_unknown_fields", "__return_true", 10);
        }
        return Value::Null;
    }

    let mut prevented = wprs_hooks::apply_filters(
        cx,
        "acf/shortcode/prevent_access",
        Value::Bool(false),
        &[
            atts.clone(),
            php::at(&decoded, "id"),
            php::at(&decoded, "type"),
            s(&field_type),
            field.clone(),
        ],
    )
    .to_bool();
    if !prevented && !scf_can_read_target(cx, &decoded) {
        prevented = true;
    }
    if prevented {
        if filter_applied {
            cx.hooks()
                .remove("acf/prevent_access_to_unknown_fields", "__return_true", 10);
        }
        return Value::Null;
    }

    let mut unescaped_value = get_field(cx, &field_selector, post_id.clone(), format_value, false);

    if filter_applied {
        cx.hooks()
            .remove("acf/prevent_access_to_unknown_fields", "__return_true", 10);
    }

    if acf_bindings_should_reduce_user_data(cx, &field, &post_id, "shortcode") {
        unescaped_value = acf_bindings_reduce_user_value(unescaped_value, &field);
        if format_value {
            value = crate::includes::acf_input_functions::acf_esc_html(cx, &unescaped_value);
        }
    }

    let mut value = acf_bindings_flatten_value(value);
    let mut unescaped_value = acf_bindings_flatten_value(unescaped_value);
    if matches!(unescaped_value, Value::Null) {
        unescaped_value = Value::Bool(false);
    }

    let allow_unsafe = wprs_hooks::apply_filters(
        cx,
        "acf/shortcode/allow_unsafe_html",
        Value::Bool(false),
        &[atts, s(&field_type), field.clone()],
    )
    .to_bool();
    if allow_unsafe {
        value = unescaped_value;
    } else if !php::identical(&unescaped_value, &Value::Bool(false))
        && php::str_of(&value) != php::str_of(&unescaped_value)
    {
        wprs_hooks::do_action(
            cx,
            "acf/removed_unsafe_html",
            &[s("acf_shortcode"), field_selector, field, post_id],
        );
    }

    value
}

/// Authorize read access for `[acf]` shortcodes and `acf/field` block bindings
/// across every decoded `post_id` target type (`post`, `option`, `user`, `term`, etc.).
pub(crate) fn scf_can_read_target<C: ScfContext>(cx: &mut C, decoded: &Value) -> bool {
    let target_type = php::at_str(decoded, "type");
    match target_type.as_str() {
        "post" => {
            let target_id = php::at(decoded, "id").to_int();
            scf_can_read_post_depth(cx, target_id, 0)
        }
        "option" => cx.host_current_user_can("manage_options"),
        "user" => {
            let target_uid = php::at(decoded, "id").to_int();
            if target_uid <= 0 {
                return false;
            }
            let current_uid = cx.host_current_user_id();
            cx.host_current_user_can("list_users")
                || cx.host_current_user_can("edit_users")
                || (current_uid > 0 && current_uid as i64 == target_uid)
        }
        "term" => {
            let target_tid = php::at(decoded, "id").to_int();
            scf_can_read_term(cx, target_tid)
        }
        _ => cx.host_current_user_can("manage_options"),
    }
}

fn scf_can_read_post_depth<C: ScfContext>(cx: &mut C, target_id: i64, depth: u8) -> bool {
    if target_id <= 0 || depth > 4 {
        return false;
    }
    let Some(post) = crate::wp::post::get_post(cx, target_id) else {
        return false;
    };
    let is_page = post.post_type == "page";
    let current_uid = cx.host_current_user_id();
    let is_author = current_uid > 0
        && post
            .post_author
            .trim()
            .parse::<u64>()
            .ok()
            .is_some_and(|aid| aid == current_uid);
    let can_edit_others = cx.host_current_user_can(if is_page {
        "edit_others_pages"
    } else {
        "edit_others_posts"
    });
    let can_edit_own =
        is_author && cx.host_current_user_can(if is_page { "edit_pages" } else { "edit_posts" });
    let can_edit = can_edit_others || can_edit_own;

    // Revisions are never publicly readable; require edit capability on the parent post.
    if post.post_type == "revision" {
        if post.post_parent > 0
            && let Some(parent) = crate::wp::post::get_post(cx, post.post_parent)
        {
            let parent_is_page = parent.post_type == "page";
            let parent_author = current_uid > 0
                && parent
                    .post_author
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .is_some_and(|aid| aid == current_uid);
            return cx.host_current_user_can(if parent_is_page {
                "edit_others_pages"
            } else {
                "edit_others_posts"
            }) || (parent_author
                && cx.host_current_user_can(if parent_is_page {
                    "edit_pages"
                } else {
                    "edit_posts"
                }));
        }
        return can_edit;
    }

    // Password-protected posts are not readable without edit privileges.
    if !post.post_password.is_empty() && !can_edit {
        return false;
    }

    match post.post_status.as_str() {
        "publish" => true,
        "inherit" => {
            if post.post_type == "attachment" {
                if post.post_parent > 0 {
                    scf_can_read_post_depth(cx, post.post_parent, depth + 1)
                } else {
                    true
                }
            } else if post.post_parent > 0 {
                can_edit && scf_can_read_post_depth(cx, post.post_parent, depth + 1)
            } else {
                can_edit
            }
        }
        "private" => {
            can_edit
                || cx.host_current_user_can(if is_page {
                    "read_private_pages"
                } else {
                    "read_private_posts"
                })
        }
        _ => can_edit,
    }
}

fn scf_can_read_term<C: ScfContext>(cx: &mut C, term_id: i64) -> bool {
    if term_id <= 0 {
        return false;
    }
    let tt_table = crate::wp::db::table(cx, "term_taxonomy");
    let sql = format!("SELECT taxonomy FROM {tt_table} WHERE term_id = {term_id} LIMIT 1");
    let rows = crate::wp::db::rows(cx, &sql);
    let Some(row) = rows.first() else {
        return false;
    };
    let taxonomy = crate::wp::db::col(row, "taxonomy");
    if taxonomy.is_empty() {
        return false;
    }
    if let Some(tax_obj) = crate::wp::taxonomy::get_taxonomy(cx, &taxonomy)
        && php::at(&tax_obj, "public").to_bool()
    {
        return true;
    }
    cx.host_current_user_can("manage_categories") || cx.host_current_user_can("manage_options")
}
