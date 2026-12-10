//! includes/loop.php: `acf_loop`, the `have_rows()` loop stack.

use super::api::api_helpers::acf_get_array;
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, state};

/// `acf()->loop->loops`.
#[derive(Debug, Default)]
pub struct Loops {
    pub loops: Vec<Value>,
}

fn get_i(loops: &Loops, i: &Value) -> i64 {
    let mut n = match i {
        Value::String(b) if b == b"active" => -1,
        Value::String(b) if b == b"previous" => -2,
        other => other.to_int(),
    };
    if n < 0 {
        n += loops.loops.len() as i64;
    }
    n
}

fn index(loops: &Loops, i: &Value) -> Option<usize> {
    let n = get_i(loops, i);
    (n >= 0 && (n as usize) < loops.loops.len()).then_some(n as usize)
}

/// `acf_add_loop( $loop )`.
pub fn acf_add_loop<C: ScfContext>(cx: &mut C, l: &Value) -> Value {
    let defaults = php::as_array(&php::assoc([
        ("selector", s("")),
        ("name", s("")),
        ("value", Value::Bool(false)),
        ("field", Value::Bool(false)),
        ("i", Value::Int(-1)),
        ("post_id", Value::Int(0)),
        ("key", s("")),
    ]));
    let mut l = php::wp_parse_args(l, &defaults);
    let mut value = acf_get_array(&php::at(&l, "value"), "");
    if php::at(&l, "i").loose_eq(&Value::Int(-1)) {
        value = php::array_values(&value);
    }
    php::set(&mut l, "value", value);
    state::get::<C, Loops>(cx).loops.push(l.clone());
    l
}

/// `acf_update_loop( $i, $key, $value )`.
pub fn acf_update_loop<C: ScfContext>(cx: &mut C, i: &Value, key: &str, value: Value) -> bool {
    let loops = state::get::<C, Loops>(cx);
    let Some(n) = index(loops, i) else {
        return false;
    };
    php::set(&mut loops.loops[n], key, value);
    true
}

/// `acf_get_loop( $i, $key )`: `false` when there is no such loop.
pub fn acf_get_loop<C: ScfContext>(cx: &mut C, i: &Value, key: Option<&str>) -> Value {
    let loops = state::get::<C, Loops>(cx);
    let Some(n) = index(loops, i) else {
        return Value::Bool(false);
    };
    let l = &loops.loops[n];
    match key {
        Some(k) => php::at(l, k),
        None => l.clone(),
    }
}

/// `acf_remove_loop( $i )`.
pub fn acf_remove_loop<C: ScfContext>(cx: &mut C, i: &Value) -> bool {
    let loops = state::get::<C, Loops>(cx);
    let Some(n) = index(loops, i) else {
        return false;
    };
    loops.loops.remove(n);
    true
}
