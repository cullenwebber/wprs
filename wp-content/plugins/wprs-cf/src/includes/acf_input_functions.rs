//! includes/acf-input-functions.php: `acf_esc_html()` and the
//! `_acf_kses_allowed_html` filter that gives the `acf` kses context
//! `$allowedposttags`. The rest of the file is the render lane's.

use std::sync::Arc;

use crate::wp::ScfContext;
use crate::wp::php::{self, Value};

/// `acf_esc_html( $string )`: `wp_kses( (string) $string, 'acf' )`, false
/// for a non-scalar. Filters on `wp_kses_allowed_html` see the `acf`
/// context, as in PHP.
pub fn acf_esc_html<C: ScfContext>(cx: &mut C, value: &Value) -> Value {
    if !php::is_scalar(value) {
        return Value::Bool(false);
    }
    let out = wprs_formatting::kses::kses_context(
        cx,
        &value.to_string_bytes(),
        &Value::String(b"acf".to_vec()),
    )
    .unwrap_or_default();
    Value::String(out)
}

/// `_acf_kses_allowed_html( $tags, $context )`.
pub fn _acf_kses_allowed_html(args: &[Value]) -> Value {
    let tags = args.first().cloned().unwrap_or(Value::Null);
    match args.get(1) {
        Some(Value::String(context)) if context == b"acf" => {
            Value::Array(wprs_formatting::kses::allowed_post_tags())
        }
        _ => tags,
    }
}

/// The file's top-level `add_filter()` calls.
pub fn register<C: ScfContext>(cx: &mut C) {
    let cb = wprs_hooks::Callback {
        function: Arc::new(|_cx: &mut C, args: &[Value]| _acf_kses_allowed_html(args)),
        accepted_args: 2,
    };
    cx.hooks()
        .add("wp_kses_allowed_html", "_acf_kses_allowed_html", 0, cb);
}
