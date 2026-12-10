//! includes/acf-hook-functions.php: hook variations and deprecated hooks.

use std::sync::Arc;

use super::acf_utility_functions::store;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

/// `acf_add_filter_variations( $filter, $variations, $index )`.
pub fn acf_add_filter_variations<C: ScfContext>(
    cx: &mut C,
    filter: &str,
    variations: &[&str],
    index: usize,
) {
    add_variations(cx, filter, variations, index, "filter");
}

/// `acf_add_action_variations( $action, $variations, $index )`.
pub fn acf_add_action_variations<C: ScfContext>(
    cx: &mut C,
    action: &str,
    variations: &[&str],
    index: usize,
) {
    add_variations(cx, action, variations, index, "action");
}

fn add_variations<C: ScfContext>(
    cx: &mut C,
    hook: &str,
    variations: &[&str],
    index: usize,
    kind: &str,
) {
    let entry = php::assoc([
        ("type", s(kind)),
        ("variations", php::list(variations.iter().map(|v| s(v)))),
        ("index", Value::Int(index as i64)),
    ]);
    store(cx, "hook-variations").set(&s(hook), entry);
    let name = hook.to_string();
    let cb = wprs_hooks::Callback {
        function: Arc::new(move |cx: &mut C, args: &[Value]| {
            apply_hook_variations(cx, &name, args)
        }),
        accepted_args: 10,
    };
    cx.hooks().add(hook, "_acf_apply_hook_variations", 10, cb);
}

/// `_acf_apply_hook_variations()`.
fn apply_hook_variations<C: ScfContext>(cx: &mut C, filter: &str, args: &[Value]) -> Value {
    let mut args = args.to_vec();
    let entry = store(cx, "hook-variations").get(&s(filter));
    let index = php::intval(&php::at(&entry, "index")) as usize;
    let kind = php::at_str(&entry, "type");
    let field = args.get(index).cloned().unwrap_or(Value::Null);
    for variation in php::values(&php::at(&entry, "variations")) {
        let variation = php::str_of(&variation);
        let value = if php::isset(&field, &format!("_{variation}")) {
            php::at(&field, &format!("_{variation}"))
        } else if php::isset(&field, &variation) {
            php::at(&field, &variation)
        } else {
            continue;
        };
        let val_str = php::str_of(&value);
        if variation == "type"
            && let Some(out) =
                super::fields::class_acf_field::dispatch_method(cx, filter, &val_str, &args)
            && kind == "filter"
            && let Some(a0) = args.first_mut()
        {
            *a0 = out;
        }
        let hook = format!("{filter}/{variation}={val_str}");
        if kind == "filter" {
            let first = args.first().cloned().unwrap_or(Value::Null);
            let rest = args.get(1..).unwrap_or(&[]).to_vec();
            let out = wprs_hooks::apply_filters(cx, &hook, first, &rest);
            if let Some(a0) = args.first_mut() {
                *a0 = out;
            }
        } else {
            wprs_hooks::do_action(cx, &hook, &args);
        }
    }
    args.into_iter().next().unwrap_or(Value::Null)
}
