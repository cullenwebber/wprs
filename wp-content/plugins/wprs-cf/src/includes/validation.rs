//! includes/validation.php: `acf_validation`, `acf_validate_value()`, `acf_validate_values()`,
//! `acf_validate_save_post()`, and validation error helpers.

use std::sync::Arc;

use super::acf_field_functions::acf_get_field;
use crate::wp::php::{self, Key, Value, s};
use crate::wp::{ScfContext, state};

/// Per-request state for `acf_validation`.
#[derive(Debug, Default)]
pub struct ValidationState {
    pub errors: Vec<Value>,
}

fn val_state<C: ScfContext>(cx: &mut C) -> &mut ValidationState {
    state::get::<C, ValidationState>(cx)
}

/// `acf_validation::__construct()`: hooks `acf/validate_save_post` (priority 5).
pub fn register<C: ScfContext>(cx: &mut C) {
    let cb = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, _args: &[Value]| {
            acf_validate_save_post_hook(cx);
            Value::Null
        }),
        accepted_args: 0,
    };
    cx.hooks().add(
        "acf/validate_save_post",
        "acf_validation::acf_validate_save_post",
        5,
        cb,
    );
}

/// `acf_validation::add_error( $input, $message )`.
pub fn add_error<C: ScfContext>(cx: &mut C, input: Value, message: &str) {
    val_state(cx)
        .errors
        .push(php::assoc([("input", input), ("message", s(message))]));
}

/// `acf_validation::get_error( $input )`.
pub fn get_error<C: ScfContext>(cx: &mut C, input: &Value) -> Value {
    let st = val_state(cx);
    if st.errors.is_empty() {
        return Value::Bool(false);
    }
    for err in &st.errors {
        if php::identical(&php::at(err, "input"), input) {
            return err.clone();
        }
    }
    Value::Bool(false)
}

/// `acf_validation::get_errors()`.
pub fn get_errors<C: ScfContext>(cx: &mut C) -> Value {
    let st = val_state(cx);
    if st.errors.is_empty() {
        return Value::Bool(false);
    }
    php::list(st.errors.clone())
}

/// `acf_validation::reset_errors()`.
pub fn reset_errors<C: ScfContext>(cx: &mut C) {
    val_state(cx).errors.clear();
}

/// `acf_validation::acf_validate_save_post()`.
pub fn acf_validate_save_post_hook<C: ScfContext>(_cx: &mut C) {
    // In HTTP POST / AJAX flows, form handlers pass $_POST['acf'] into `acf_validate_values()`.
}

/// `acf_add_validation_error( $input, $message = '' )`.
pub fn acf_add_validation_error<C: ScfContext>(cx: &mut C, input: Value, message: &str) {
    add_error(cx, input, message);
}

/// `acf_get_validation_errors()`.
pub fn acf_get_validation_errors<C: ScfContext>(cx: &mut C) -> Value {
    get_errors(cx)
}

/// `acf_get_validation_error( $input )`.
pub fn acf_get_validation_error<C: ScfContext>(cx: &mut C, input: &Value) -> Value {
    get_error(cx, input)
}

/// `acf_reset_validation_errors()`.
pub fn acf_reset_validation_errors<C: ScfContext>(cx: &mut C) {
    reset_errors(cx);
}

/// `acf_validate_save_post( $show_errors = false )`.
pub fn acf_validate_save_post<C: ScfContext>(cx: &mut C, _show_errors: bool) -> bool {
    wprs_hooks::do_action(cx, "acf/validate_save_post", &[]);
    let errors = acf_get_validation_errors(cx);
    !errors.to_bool()
}

/// `acf_validate_values( $values, $input_prefix = '' )`.
pub fn acf_validate_values<C: ScfContext>(cx: &mut C, values: &Value, input_prefix: &str) {
    if php::empty(values) {
        return;
    }
    let Value::Array(arr) = values else {
        return;
    };
    let items: Vec<(Key, Value)> = arr.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (k, value) in items {
        let key_str = match &k {
            Key::Int(n) => n.to_string(),
            Key::String(b) => String::from_utf8_lossy(b).into_owned(),
        };
        let key_val = match k {
            Key::Int(n) => Value::Int(n),
            Key::String(b) => Value::String(b),
        };
        let field = acf_get_field(cx, &key_val);
        if !field.to_bool() {
            continue;
        }
        let input = s(&format!("{input_prefix}[{key_str}]"));
        acf_validate_value(cx, &value, &field, &input);
    }
}

/// `acf_validate_value( $value, $field, $input )`.
pub fn acf_validate_value<C: ScfContext>(
    cx: &mut C,
    value: &Value,
    field: &Value,
    input: &Value,
) -> bool {
    let mut valid = Value::Bool(true);
    let label = php::at_str(field, "label");
    let mut message = format!("{label} value is required");

    if !php::empty_at(field, "required") && php::empty(value) && !php::is_numeric(value) {
        valid = Value::Bool(false);
    }

    let field_type = php::at_str(field, "type");
    let field_name = php::at_str(field, "_name");
    let field_key = php::at_str(field, "key");
    let extra = [value.clone(), field.clone(), input.clone()];
    let full_args = [valid.clone(), value.clone(), field.clone(), input.clone()];
    if let Some(out) = super::fields::class_acf_field::dispatch_method(
        cx,
        "acf/validate_value",
        &field_type,
        &full_args,
    ) {
        valid = out;
    }

    valid = wprs_hooks::apply_filters(
        cx,
        &format!("acf/validate_value/type={field_type}"),
        valid,
        &extra,
    );
    valid = wprs_hooks::apply_filters(
        cx,
        &format!("acf/validate_value/name={field_name}"),
        valid,
        &extra,
    );
    valid = wprs_hooks::apply_filters(
        cx,
        &format!("acf/validate_value/key={field_key}"),
        valid,
        &extra,
    );
    valid = wprs_hooks::apply_filters(cx, "acf/validate_value", valid, &extra);

    if !php::empty(&valid) && php::is_string(&valid) {
        message = php::str_of(&valid);
        valid = Value::Bool(false);
    }

    if !valid.to_bool() {
        acf_add_validation_error(cx, input.clone(), &message);
        return false;
    }

    true
}
