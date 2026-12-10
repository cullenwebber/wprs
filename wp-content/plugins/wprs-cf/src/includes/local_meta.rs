//! includes/local-meta.php: `ACF_Local_Meta`, `acf_setup_meta()`, `acf_reset_meta()`.

use std::sync::Arc;

use super::acf_field_functions::acf_is_field_key;
use super::acf_value_functions::acf_update_values_unchecked;
use crate::wp::php::{self, Key, PhpArray, Value, s};
use crate::wp::{ScfContext, state};

/// Per-request state for `ACF_Local_Meta`.
#[derive(Debug)]
pub struct LocalMetaState {
    pub meta: PhpArray,
    pub post_id: Value,
}

impl Default for LocalMetaState {
    fn default() -> Self {
        Self {
            meta: PhpArray::new(),
            post_id: Value::Int(0),
        }
    }
}

fn lm_state<C: ScfContext>(cx: &mut C) -> &mut LocalMetaState {
    state::get::<C, LocalMetaState>(cx)
}

fn post_id_key(post_id: &Value) -> Key {
    match post_id {
        Value::Null => Key::String(Vec::new()),
        Value::Bool(b) => Key::Int(i64::from(*b)),
        Value::Int(i) => Key::Int(*i),
        Value::Float(f) => Key::Int(*f as i64),
        Value::String(b) => Key::from_bytes(b.clone()),
        other => Key::from_bytes(other.to_string_bytes()),
    }
}

fn normalize_post_id(post_id: Value) -> Value {
    if matches!(post_id, Value::Null) {
        s("")
    } else {
        post_id
    }
}

/// `ACF_Local_Meta::__construct()`: hooks `acf/pre_load_post_id`, `acf/pre_load_meta`,
/// and `acf/pre_load_metadata`.
pub fn register<C: ScfContext>(cx: &mut C) {
    let cb_post_id = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, args: &[Value]| {
            let null = args.first().cloned().unwrap_or(Value::Null);
            let post_id = args.get(1).cloned().unwrap_or(Value::Null);
            pre_load_post_id(cx, null, &post_id)
        }),
        accepted_args: 2,
    };
    cx.hooks().add(
        "acf/pre_load_post_id",
        "ACF_Local_Meta::pre_load_post_id",
        1,
        cb_post_id,
    );

    let cb_meta = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, args: &[Value]| {
            let null = args.first().cloned().unwrap_or(Value::Null);
            let post_id = args.get(1).cloned().unwrap_or(Value::Null);
            pre_load_meta(cx, null, &post_id)
        }),
        accepted_args: 2,
    };
    cx.hooks().add(
        "acf/pre_load_meta",
        "ACF_Local_Meta::pre_load_meta",
        1,
        cb_meta,
    );

    let cb_metadata = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, args: &[Value]| {
            let null = args.first().cloned().unwrap_or(Value::Null);
            let post_id = args.get(1).cloned().unwrap_or(Value::Null);
            let name = args.get(2).map(php::str_of).unwrap_or_default();
            let hidden = args.get(3).is_some_and(Value::to_bool);
            pre_load_metadata(cx, null, &post_id, &name, hidden)
        }),
        accepted_args: 4,
    };
    cx.hooks().add(
        "acf/pre_load_metadata",
        "ACF_Local_Meta::pre_load_metadata",
        1,
        cb_metadata,
    );
}

/// `ACF_Local_Meta::add( $meta = array(), $post_id = 0, $is_main = false )`.
pub fn add<C: ScfContext>(cx: &mut C, meta: Value, post_id: Value, is_main: bool) -> Value {
    let post_id = normalize_post_id(post_id);
    let meta = if is_request(cx, &meta) {
        capture(cx, &meta, &post_id)
    } else {
        meta
    };
    let key = post_id_key(&post_id);
    let st = lm_state(cx);
    st.meta.insert(key, meta.clone());
    if is_main {
        st.post_id = post_id;
    }
    meta
}

/// `ACF_Local_Meta::is_request( $meta = array() )`.
pub fn is_request<C: ScfContext>(cx: &mut C, meta: &Value) -> bool {
    if php::empty(meta) || !php::is_array(meta) {
        return false;
    }
    let Value::Array(arr) = meta else {
        return false;
    };
    let Some((first_key, _)) = arr.iter().next() else {
        return false;
    };
    let key_val = match first_key {
        Key::Int(n) => Value::Int(*n),
        Key::String(b) => Value::String(b.clone()),
    };
    acf_is_field_key(cx, &key_val)
}

/// `ACF_Local_Meta::capture( $values = array(), $post_id = 0 )`.
pub fn capture<C: ScfContext>(cx: &mut C, values: &Value, post_id: &Value) -> Value {
    let key = post_id_key(post_id);
    lm_state(cx).meta.insert(key.clone(), php::empty_array());

    let cb = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, args: &[Value]| {
            let null = args.first().cloned().unwrap_or(Value::Null);
            let pid = args.get(1).cloned().unwrap_or(Value::Null);
            let name = args.get(2).map(php::str_of).unwrap_or_default();
            let value = args.get(3).cloned().unwrap_or(Value::Null);
            let hidden = args.get(4).is_some_and(Value::to_bool);
            capture_update_metadata(cx, null, &pid, &name, value, hidden)
        }),
        accepted_args: 5,
    };
    cx.hooks().add(
        "acf/pre_update_metadata",
        "ACF_Local_Meta::capture_update_metadata",
        1,
        cb,
    );

    if values.to_bool() {
        acf_update_values_unchecked(cx, values, post_id);
    }

    cx.hooks().remove(
        "acf/pre_update_metadata",
        "ACF_Local_Meta::capture_update_metadata",
        1,
    );

    lm_state(cx)
        .meta
        .get(&key)
        .cloned()
        .unwrap_or_else(php::empty_array)
}

/// `ACF_Local_Meta::capture_update_metadata( $null, $post_id, $name, $value, $hidden )`.
pub fn capture_update_metadata<C: ScfContext>(
    cx: &mut C,
    _null: Value,
    post_id: &Value,
    name: &str,
    value: Value,
    hidden: bool,
) -> Value {
    let full_name = if hidden {
        format!("_{name}")
    } else {
        name.to_string()
    };
    let pid_key = post_id_key(post_id);
    let st = lm_state(cx);
    let mut entry = st
        .meta
        .get(&pid_key)
        .cloned()
        .unwrap_or_else(php::empty_array);
    php::set(&mut entry, &full_name, value);
    st.meta.insert(pid_key, entry);
    Value::Bool(true)
}

/// `ACF_Local_Meta::remove( $post_id = 0 )`.
pub fn remove<C: ScfContext>(cx: &mut C, post_id: Value) {
    let post_id = normalize_post_id(post_id);
    let key = post_id_key(&post_id);
    let st = lm_state(cx);
    st.meta.remove(&key);
    if php::identical(&post_id, &st.post_id) {
        st.post_id = Value::Int(0);
    }
}

/// `ACF_Local_Meta::pre_load_meta( $null, $post_id )`.
pub fn pre_load_meta<C: ScfContext>(cx: &mut C, null: Value, post_id: &Value) -> Value {
    let post_id = normalize_post_id(post_id.clone());
    let key = post_id_key(&post_id);
    if let Some(m) = lm_state(cx).meta.get(&key)
        && !matches!(m, Value::Null)
    {
        return m.clone();
    }
    null
}

/// `ACF_Local_Meta::pre_load_metadata( $null, $post_id, $name, $hidden )`.
pub fn pre_load_metadata<C: ScfContext>(
    cx: &mut C,
    null: Value,
    post_id: &Value,
    name: &str,
    hidden: bool,
) -> Value {
    let full_name = if hidden {
        format!("_{name}")
    } else {
        name.to_string()
    };
    let post_id = normalize_post_id(post_id.clone());
    let key = post_id_key(&post_id);
    if let Some(m) = lm_state(cx).meta.get(&key)
        && !matches!(m, Value::Null)
    {
        if php::isset(m, &full_name) {
            return php::at(m, &full_name);
        }
        return s("__return_null");
    }
    null
}

/// `ACF_Local_Meta::pre_load_post_id( $null, $post_id )`.
pub fn pre_load_post_id<C: ScfContext>(cx: &mut C, null: Value, post_id: &Value) -> Value {
    let st = lm_state(cx);
    if !post_id.to_bool() && st.post_id.to_bool() {
        return st.post_id.clone();
    }
    null
}

/// `acf_setup_meta( $meta = array(), $post_id = 0, $is_main = false )`.
pub fn acf_setup_meta<C: ScfContext>(
    cx: &mut C,
    meta: Value,
    post_id: Value,
    is_main: bool,
) -> Value {
    add(cx, meta, post_id, is_main)
}

/// `acf_reset_meta( $post_id = 0 )`.
pub fn acf_reset_meta<C: ScfContext>(cx: &mut C, post_id: Value) {
    remove(cx, post_id);
}
