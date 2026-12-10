//! Core REST Meta Fields classes from pinned `wp-includes/rest-api/fields/`:
//! - `WP_REST_Meta_Fields` (`class-wp-rest-meta-fields.php`)
//! - `WP_REST_Comment_Meta_Fields` (`class-wp-rest-comment-meta-fields.php`)
//! - `WP_REST_Post_Meta_Fields` (`class-wp-rest-post-meta-fields.php`)
//! - `WP_REST_Term_Meta_Fields` (`class-wp-rest-term-meta-fields.php`)
//! - `WP_REST_User_Meta_Fields` (`class-wp-rest-user-meta-fields.php`)

use crate::request::WpRestRequest;
use crate::schema::{WpError, rest_sanitize_value_from_schema, rest_validate_value_from_schema};
use indexmap::IndexMap;
use wprs_formatting::deep::wp_slash;
use wprs_formatting::escaping::EscapeContext;
use wprs_formatting::url::UrlContext;
use wprs_hooks::deprecated_function;
use wprs_model::meta_api::{
    MetaApiContext, add_metadata, delete_metadata, get_metadata, get_metadata_raw,
    get_object_subtype, get_registered_meta_keys, sanitize_meta, update_metadata,
};
use wprs_model::rest_schema::{register_rest_field, rest_default_additional_properties_to_false};
use wprs_php::functions_php::{maybe_serialize, maybe_unserialize};
use wprs_php::{Key, PhpArray, Value};

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn is_php_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Int(n) => *n == 0,
        Value::Float(f) => *f == 0.0,
        Value::String(bytes) => bytes.is_empty() || bytes == b"0",
        Value::Array(arr) => arr.is_empty(),
        Value::Object { .. } => false,
    }
}

fn php_to_string_bytes(value: &Value) -> Vec<u8> {
    match value {
        Value::Null | Value::Bool(false) => Vec::new(),
        Value::Bool(true) => b"1".to_vec(),
        Value::Int(n) => n.to_string().into_bytes(),
        Value::Float(f) => f.to_string().into_bytes(),
        Value::String(b) => b.clone(),
        Value::Array(_) => b"Array".to_vec(),
        Value::Object { .. } => Vec::new(),
    }
}

fn array_merge(a: &PhpArray, b: &PhpArray) -> PhpArray {
    let mut out = PhpArray::new();
    let mut next = 0i64;
    for part in [a, b] {
        for (k, v) in part.iter() {
            match k {
                Key::Int(_) => {
                    out.insert(Key::Int(next), v.clone());
                    next += 1;
                }
                Key::String(_) => out.insert(k.clone(), v.clone()),
            }
        }
    }
    out
}

/// Multi-error `WP_Error` bag matching `wp-includes/class-wp-error.php`
/// (`add`, `add_data`, `get_all_error_data`, `merge_from`, `has_errors`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WpErrorBag {
    pub errors: IndexMap<String, Vec<Vec<u8>>>,
    pub error_data: IndexMap<String, Value>,
    pub additional_data: IndexMap<String, Vec<Value>>,
}

impl WpErrorBag {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_error(code: &str, message: Vec<u8>, data: Value) -> Self {
        let mut bag = Self::new();
        bag.add(code, message, data);
        bag
    }

    pub fn from_schema_error(err: WpError) -> Self {
        Self::with_error(&err.code, err.message, err.data)
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub fn get_error_code(&self) -> String {
        self.errors.keys().next().cloned().unwrap_or_default()
    }

    pub fn add(&mut self, code: &str, message: Vec<u8>, data: Value) {
        self.errors
            .entry(code.to_owned())
            .or_default()
            .push(message);
        if !is_php_empty(&data) {
            self.add_data(data, code);
        }
    }

    pub fn add_data(&mut self, data: Value, code: &str) {
        let resolved = if code.is_empty() {
            self.get_error_code()
        } else {
            code.to_owned()
        };
        if let Some(prev) = self.error_data.get(&resolved)
            && !matches!(prev, Value::Null)
        {
            self.additional_data
                .entry(resolved.clone())
                .or_default()
                .push(prev.clone());
        }
        self.error_data.insert(resolved, data);
    }

    pub fn get_all_error_data(&self, code: &str) -> Vec<Value> {
        let resolved = if code.is_empty() {
            self.get_error_code()
        } else {
            code.to_owned()
        };
        let mut out = self
            .additional_data
            .get(&resolved)
            .cloned()
            .unwrap_or_default();
        if let Some(d) = self.error_data.get(&resolved)
            && !matches!(d, Value::Null)
        {
            out.push(d.clone());
        }
        out
    }

    pub fn merge_from(&mut self, other: &WpErrorBag) {
        for (code, messages) in &other.errors {
            for msg in messages {
                self.add(code, msg.clone(), Value::Null);
            }
            for data in other.get_all_error_data(code) {
                self.add_data(data, code);
            }
        }
    }

    /// Detailed wire value mirroring PHP `WP_Error` codes, messages, error_data,
    /// and additional_data.
    pub fn to_wire_value(&self) -> Value {
        let mut errors_arr = PhpArray::new();
        let mut data_arr = PhpArray::new();
        let mut all_data_arr = PhpArray::new();
        for (code, msgs) in &self.errors {
            let mut m_arr = PhpArray::new();
            for (i, m) in msgs.iter().enumerate() {
                m_arr.insert(Key::Int(i as i64), Value::String(m.clone()));
            }
            errors_arr.insert(key(code), Value::Array(m_arr));
            let d = self.error_data.get(code).cloned().unwrap_or(Value::Null);
            if !matches!(d, Value::Null) {
                data_arr.insert(key(code), d);
            }
            let all = self.get_all_error_data(code);
            if !all.is_empty() {
                let mut a_arr = PhpArray::new();
                for (i, item) in all.into_iter().enumerate() {
                    a_arr.insert(Key::Int(i as i64), item);
                }
                all_data_arr.insert(key(code), Value::Array(a_arr));
            }
        }
        let mut inner = PhpArray::new();
        inner.insert(key("errors"), Value::Array(errors_arr));
        inner.insert(key("error_data"), Value::Array(data_arr));
        inner.insert(key("all_error_data"), Value::Array(all_data_arr));
        let mut outer = PhpArray::new();
        outer.insert(key("__wp_error"), Value::Array(inner));
        Value::Array(outer)
    }
}

/// Environment context required by `WP_REST_Meta_Fields` and its subclasses.
pub trait RestMetaFieldsContext: MetaApiContext + EscapeContext + UrlContext {
    /// Checks `current_user_can( $cap, $object_id, $meta_key )`.
    fn current_user_can_meta(&mut self, cap: &str, object_id: i64, meta_key: &str) -> bool;

    /// Returns `is_user_logged_in()` for `rest_authorization_required_code()`.
    fn is_user_logged_in(&self) -> bool;

    /// Invokes a custom `prepare_callback` configured via `show_in_rest['prepare_callback']`.
    fn call_meta_prepare_callback(
        &mut self,
        _callback: &Value,
        value: Value,
        _request: &WpRestRequest,
        _args: &PhpArray,
    ) -> Value {
        value
    }
}

fn rest_authorization_required_code<C: RestMetaFieldsContext>(ctx: &C) -> i64 {
    if ctx.is_user_logged_in() { 403 } else { 401 }
}

const VALID_META_TYPES: [&[u8]; 6] = [
    b"string", b"boolean", b"integer", b"number", b"array", b"object",
];

const SCALAR_META_TYPES: [&[u8]; 4] = [b"string", b"number", b"integer", b"boolean"];

const EMPTY_VALUE_TYPES: [&[u8]; 3] = [b"boolean", b"integer", b"number"];

/// Port of abstract `WP_REST_Meta_Fields` from
/// `wp-includes/rest-api/fields/class-wp-rest-meta-fields.php`.
pub trait WpRestMetaFields {
    /// PHP class name for callback markers (`[$this, 'method']`).
    fn php_class_name(&self) -> &str;

    /// `WP_REST_Meta_Fields::get_meta_type()`.
    fn get_meta_type(&self) -> &str;

    /// `WP_REST_Meta_Fields::get_meta_subtype()`.
    fn get_meta_subtype(&self) -> &str {
        ""
    }

    /// `WP_REST_Meta_Fields::get_rest_field_type()`.
    fn get_rest_field_type(&self) -> &str;

    /// Object marker matching PHP `$this` in callable arrays.
    fn instance_marker(&self) -> Value {
        Value::Object {
            class: self.php_class_name().into(),
            properties: PhpArray::new(),
        }
    }

    /// `WP_REST_Meta_Fields::register_field()`.
    fn register_field<C: RestMetaFieldsContext>(
        &self,
        ctx: &mut C,
        additional_fields: &mut PhpArray,
    ) {
        deprecated_function(
            ctx,
            b"WP_REST_Meta_Fields::register_field",
            b"5.6.0",
            b"",
            ctx.wp_debug(),
        );

        let mut get_cb = PhpArray::new();
        get_cb.insert(Key::Int(0), self.instance_marker());
        get_cb.insert(Key::Int(1), text("get_value"));

        let mut update_cb = PhpArray::new();
        update_cb.insert(Key::Int(0), self.instance_marker());
        update_cb.insert(Key::Int(1), text("update_value"));

        let mut args = PhpArray::new();
        args.insert(key("get_callback"), Value::Array(get_cb));
        args.insert(key("update_callback"), Value::Array(update_cb));
        args.insert(key("schema"), Value::Array(self.get_field_schema(ctx)));

        register_rest_field(
            ctx,
            additional_fields,
            &text(self.get_rest_field_type()),
            &text("meta"),
            &Value::Array(args),
        );
    }

    /// `WP_REST_Meta_Fields::get_value( $object_id, $request )`.
    fn get_value<C: RestMetaFieldsContext>(
        &self,
        ctx: &mut C,
        object_id: i64,
        request: &WpRestRequest,
    ) -> PhpArray {
        let fields = self.get_registered_fields(ctx);
        let mut response = PhpArray::new();

        for (meta_key_k, args_v) in fields.iter() {
            let Value::Array(args) = args_v else {
                continue;
            };
            let meta_key = match meta_key_k {
                Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                Key::Int(n) => n.to_string(),
            };
            let name = args
                .get_bytes(b"name")
                .map(php_to_string_bytes)
                .unwrap_or_else(|| meta_key.as_bytes().to_vec());
            let all_values = get_metadata(
                ctx,
                &text(self.get_meta_type()),
                &Value::Int(object_id),
                &meta_key,
                false,
            );
            let single = args.get_bytes(b"single").is_some_and(Value::to_bool);

            let value = if single {
                let raw = if is_php_empty(&all_values) {
                    args.get_bytes(b"schema")
                        .and_then(|s| match s {
                            Value::Array(a) => a.get_bytes(b"default").cloned(),
                            _ => None,
                        })
                        .unwrap_or(Value::Null)
                } else if let Value::Array(ref arr) = all_values {
                    arr.get(&Key::Int(0)).cloned().unwrap_or(Value::Null)
                } else {
                    Value::Null
                };
                self.prepare_value_for_response(ctx, raw, request, args)
            } else {
                let mut out = PhpArray::new();
                if let Value::Array(ref arr) = all_values {
                    for (idx, (_, row)) in arr.iter().enumerate() {
                        let prepared =
                            self.prepare_value_for_response(ctx, row.clone(), request, args);
                        out.insert(Key::Int(idx as i64), prepared);
                    }
                }
                Value::Array(out)
            };

            response.insert(Key::from_bytes(name), value);
        }

        response
    }

    /// `WP_REST_Meta_Fields::prepare_value_for_response( $value, $request, $args )`.
    fn prepare_value_for_response<C: RestMetaFieldsContext>(
        &self,
        ctx: &mut C,
        value: Value,
        request: &WpRestRequest,
        args: &PhpArray,
    ) -> Value {
        let Some(cb) = args.get_bytes(b"prepare_callback") else {
            return value;
        };
        if is_php_empty(cb) {
            return value;
        }
        let is_default_prepare = matches!(
            cb,
            Value::Array(a)
                if matches!(a.get(&Key::Int(0)), Some(Value::Object { .. }))
                    && matches!(a.get(&Key::Int(1)), Some(Value::String(m)) if m == b"prepare_value")
        );
        if is_default_prepare {
            Self::prepare_value(ctx, value, request, args)
        } else {
            ctx.call_meta_prepare_callback(cb, value, request, args)
        }
    }

    /// `WP_REST_Meta_Fields::update_value( $meta, $object_id )`.
    fn update_value<C: RestMetaFieldsContext>(
        &self,
        ctx: &mut C,
        meta: &PhpArray,
        object_id: i64,
    ) -> Option<WpErrorBag> {
        let fields = self.get_registered_fields(ctx);
        let mut error = WpErrorBag::new();

        for (meta_key_k, args_v) in fields.iter() {
            let Value::Array(args) = args_v else {
                continue;
            };
            let meta_key = match meta_key_k {
                Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                Key::Int(n) => n.to_string(),
            };
            let name_bytes = args
                .get_bytes(b"name")
                .map(php_to_string_bytes)
                .unwrap_or_else(|| meta_key.as_bytes().to_vec());
            let name = String::from_utf8_lossy(&name_bytes).into_owned();
            let name_key = Key::from_bytes(name_bytes.clone());

            let Some(value) = meta.get(&name_key) else {
                continue;
            };

            let single = args.get_bytes(b"single").is_some_and(Value::to_bool);
            let is_empty_array = matches!(value, Value::Array(a) if a.is_empty());

            if matches!(value, Value::Null) || (is_empty_array && !single) {
                let refreshed = self.get_registered_fields(ctx);
                let field_args = match refreshed.get_bytes(meta_key.as_bytes()) {
                    Some(Value::Array(a)) => a.clone(),
                    _ => args.clone(),
                };
                let refreshed_single = field_args.get_bytes(b"single").is_some_and(Value::to_bool);

                if refreshed_single {
                    let current = get_metadata(
                        ctx,
                        &text(self.get_meta_type()),
                        &Value::Int(object_id),
                        &meta_key,
                        true,
                    );
                    let schema = match field_args.get_bytes(b"schema") {
                        Some(Value::Array(s)) => s,
                        _ => &PhpArray::new(),
                    };
                    if rest_validate_value_from_schema(ctx, &current, schema, b"").is_err() {
                        let mut data = PhpArray::new();
                        data.insert(key("status"), Value::Int(500));
                        error.add(
                            "rest_invalid_stored_value",
                            format!(
                                "The {name} property has an invalid stored value, and cannot be updated to null."
                            )
                            .into_bytes(),
                            Value::Array(data),
                        );
                        continue;
                    }
                }

                if let Err(err) = self.delete_meta_value(ctx, object_id, &meta_key, &name) {
                    error.merge_from(&err);
                }
                continue;
            }

            if !single
                && let Value::Array(arr) = value
                && arr.iter().any(|(_, item)| matches!(item, Value::Null))
            {
                let mut data = PhpArray::new();
                data.insert(key("status"), Value::Int(500));
                error.add(
                    "rest_invalid_stored_value",
                    format!(
                        "The {name} property has an invalid stored value, and cannot be updated to null."
                    )
                    .into_bytes(),
                    Value::Array(data),
                );
                continue;
            }

            let schema = match args.get_bytes(b"schema") {
                Some(Value::Array(s)) => s,
                _ => &PhpArray::new(),
            };
            let param = format!("meta.{name}");
            if let Err(validation_err) =
                rest_validate_value_from_schema(ctx, value, schema, param.as_bytes())
            {
                let mut bag = WpErrorBag::from_schema_error(validation_err);
                let mut status_data = PhpArray::new();
                status_data.insert(key("status"), Value::Int(400));
                bag.add_data(Value::Array(status_data), "");
                error.merge_from(&bag);
                continue;
            }

            let sanitized = rest_sanitize_value_from_schema(ctx, value, schema, b"");

            let result = if single {
                self.update_meta_value(ctx, object_id, &meta_key, &name, sanitized)
            } else {
                let values_arr = match sanitized {
                    Value::Array(a) => a,
                    _ => PhpArray::new(),
                };
                self.update_multi_meta_value(ctx, object_id, &meta_key, &name, &values_arr)
            };

            if let Err(err) = result {
                error.merge_from(&err);
            }
        }

        if error.has_errors() {
            Some(error)
        } else {
            None
        }
    }

    /// `WP_REST_Meta_Fields::delete_meta_value( $object_id, $meta_key, $name )`.
    fn delete_meta_value<C: RestMetaFieldsContext>(
        &self,
        ctx: &mut C,
        object_id: i64,
        meta_key: &str,
        name: &str,
    ) -> Result<bool, Box<WpErrorBag>> {
        let meta_type = self.get_meta_type();
        let cap = format!("delete_{meta_type}_meta");

        if !ctx.current_user_can_meta(&cap, object_id, meta_key) {
            let mut data = PhpArray::new();
            data.insert(key("key"), text(name));
            data.insert(
                key("status"),
                Value::Int(rest_authorization_required_code(ctx)),
            );
            return Err(Box::new(WpErrorBag::with_error(
                "rest_cannot_delete",
                format!("Sorry, you are not allowed to edit the {name} custom field.").into_bytes(),
                Value::Array(data),
            )));
        }

        let slashed_key_val = wp_slash(text(meta_key));
        let slashed_key_str =
            String::from_utf8_lossy(&php_to_string_bytes(&slashed_key_val)).into_owned();
        if matches!(
            get_metadata_raw(
                ctx,
                &text(meta_type),
                &Value::Int(object_id),
                &slashed_key_str,
                false,
            ),
            Value::Null
        ) {
            return Ok(true);
        }

        if !delete_metadata(
            ctx,
            &text(meta_type),
            &Value::Int(object_id),
            &slashed_key_val,
            text(""),
            false,
        ) {
            let mut data = PhpArray::new();
            data.insert(key("key"), text(name));
            data.insert(key("status"), Value::Int(500));
            return Err(Box::new(WpErrorBag::with_error(
                "rest_meta_database_error",
                b"Could not delete meta value from database.".to_vec(),
                Value::Array(data),
            )));
        }

        Ok(true)
    }

    /// `WP_REST_Meta_Fields::update_multi_meta_value( $object_id, $meta_key, $name, $values )`.
    fn update_multi_meta_value<C: RestMetaFieldsContext>(
        &self,
        ctx: &mut C,
        object_id: i64,
        meta_key: &str,
        name: &str,
        values: &PhpArray,
    ) -> Result<bool, Box<WpErrorBag>> {
        let meta_type = self.get_meta_type();
        let cap = format!("edit_{meta_type}_meta");

        if !ctx.current_user_can_meta(&cap, object_id, meta_key) {
            let mut data = PhpArray::new();
            data.insert(key("key"), text(name));
            data.insert(
                key("status"),
                Value::Int(rest_authorization_required_code(ctx)),
            );
            return Err(Box::new(WpErrorBag::with_error(
                "rest_cannot_update",
                format!("Sorry, you are not allowed to edit the {name} custom field.").into_bytes(),
                Value::Array(data),
            )));
        }

        let current_raw = get_metadata_raw(
            ctx,
            &text(meta_type),
            &Value::Int(object_id),
            meta_key,
            false,
        );
        let subtype = get_object_subtype(ctx, meta_type, object_id);

        let current_values: Vec<(Key, Value)> = match current_raw {
            Value::Array(a) => a.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            _ => Vec::new(),
        };

        let mut to_remove: IndexMap<Key, Value> = current_values.iter().cloned().collect();
        let mut to_add: IndexMap<Key, Value> =
            values.iter().map(|(k, v)| (k.clone(), v.clone())).collect();

        let add_snapshot: Vec<(Key, Value)> =
            to_add.iter().map(|(k, v)| (k.clone(), v.clone())).collect();

        for (add_key, value) in add_snapshot {
            let mut remove_keys: Vec<Key> = Vec::new();
            for (cur_k, stored_value) in &current_values {
                if self.is_meta_value_same_as_stored_value(
                    ctx,
                    meta_key,
                    &subtype,
                    stored_value,
                    &value,
                ) {
                    remove_keys.push(cur_k.clone());
                }
            }

            if remove_keys.is_empty() || remove_keys.len() > 1 {
                continue;
            }

            let remove_key = &remove_keys[0];
            to_remove.shift_remove(remove_key);
            to_add.shift_remove(&add_key);
        }

        // Deduplicate `$to_remove` the same way as PHP:
        // `array_map('maybe_unserialize', array_unique(array_map('maybe_serialize', $to_remove)))`.
        let mut seen_serialized: Vec<Vec<u8>> = Vec::new();
        let mut dedup_remove: Vec<Value> = Vec::new();
        for (_, val) in to_remove {
            let ser = maybe_serialize(&val);
            let ser_str = php_to_string_bytes(&ser);
            if !seen_serialized.contains(&ser_str) {
                seen_serialized.push(ser_str);
                dedup_remove.push(maybe_unserialize(&ser));
            }
        }

        let slashed_key = wp_slash(text(meta_key));
        for val in dedup_remove {
            if !delete_metadata(
                ctx,
                &text(meta_type),
                &Value::Int(object_id),
                &slashed_key,
                wp_slash(val),
                false,
            ) {
                let mut data = PhpArray::new();
                data.insert(key("key"), text(name));
                data.insert(key("status"), Value::Int(500));
                return Err(Box::new(WpErrorBag::with_error(
                    "rest_meta_database_error",
                    format!("Could not update the meta value of {meta_key} in database.")
                        .into_bytes(),
                    Value::Array(data),
                )));
            }
        }

        for (_, val) in to_add {
            let added = add_metadata(
                ctx,
                &text(meta_type),
                &Value::Int(object_id),
                &slashed_key,
                wp_slash(val),
                false,
            );
            if is_php_empty(&added) {
                let mut data = PhpArray::new();
                data.insert(key("key"), text(name));
                data.insert(key("status"), Value::Int(500));
                return Err(Box::new(WpErrorBag::with_error(
                    "rest_meta_database_error",
                    format!("Could not update the meta value of {meta_key} in database.")
                        .into_bytes(),
                    Value::Array(data),
                )));
            }
        }

        Ok(true)
    }

    /// `WP_REST_Meta_Fields::update_meta_value( $object_id, $meta_key, $name, $value )`.
    fn update_meta_value<C: RestMetaFieldsContext>(
        &self,
        ctx: &mut C,
        object_id: i64,
        meta_key: &str,
        name: &str,
        value: Value,
    ) -> Result<bool, Box<WpErrorBag>> {
        let meta_type = self.get_meta_type();
        let old_value = get_metadata_raw(
            ctx,
            &text(meta_type),
            &Value::Int(object_id),
            meta_key,
            false,
        );
        let subtype = get_object_subtype(ctx, meta_type, object_id);

        if let Value::Array(ref old_arr) = old_value
            && old_arr.iter().count() == 1
            && let Some(first) = old_arr.get(&Key::Int(0))
            && self.is_meta_value_same_as_stored_value(ctx, meta_key, &subtype, first, &value)
        {
            return Ok(true);
        }

        let cap = format!("edit_{meta_type}_meta");
        if !ctx.current_user_can_meta(&cap, object_id, meta_key) {
            let mut data = PhpArray::new();
            data.insert(key("key"), text(name));
            data.insert(
                key("status"),
                Value::Int(rest_authorization_required_code(ctx)),
            );
            return Err(Box::new(WpErrorBag::with_error(
                "rest_cannot_update",
                format!("Sorry, you are not allowed to edit the {name} custom field.").into_bytes(),
                Value::Array(data),
            )));
        }

        let updated = update_metadata(
            ctx,
            &text(meta_type),
            &Value::Int(object_id),
            &wp_slash(text(meta_key)),
            wp_slash(value),
            text(""),
        );
        if is_php_empty(&updated) {
            let mut data = PhpArray::new();
            data.insert(key("key"), text(name));
            data.insert(key("status"), Value::Int(500));
            return Err(Box::new(WpErrorBag::with_error(
                "rest_meta_database_error",
                format!("Could not update the meta value of {meta_key} in database.").into_bytes(),
                Value::Array(data),
            )));
        }

        Ok(true)
    }

    /// `WP_REST_Meta_Fields::is_meta_value_same_as_stored_value( $meta_key, $subtype, $stored_value, $user_value )`.
    fn is_meta_value_same_as_stored_value<C: RestMetaFieldsContext>(
        &self,
        ctx: &mut C,
        meta_key: &str,
        subtype: &str,
        stored_value: &Value,
        user_value: &Value,
    ) -> bool {
        let fields = self.get_registered_fields(ctx);
        let field_type = match fields.get_bytes(meta_key.as_bytes()) {
            Some(Value::Array(a)) => a.get_bytes(b"type").cloned(),
            _ => None,
        };

        let mut sanitized = sanitize_meta(
            ctx,
            meta_key.as_bytes(),
            user_value.clone(),
            self.get_meta_type(),
            subtype,
        );

        if let Some(Value::String(ref t)) = field_type
            && SCALAR_META_TYPES.contains(&t.as_slice())
        {
            sanitized = Value::String(php_to_string_bytes(&sanitized));
        }

        &sanitized == stored_value
    }

    /// `WP_REST_Meta_Fields::get_registered_fields()`.
    fn get_registered_fields<C: RestMetaFieldsContext>(&self, ctx: &mut C) -> PhpArray {
        let mut registered = PhpArray::new();

        let meta_type = self.get_meta_type();
        let meta_subtype = self.get_meta_subtype();

        let mut meta_keys = get_registered_meta_keys(ctx, meta_type, "");
        if !meta_subtype.is_empty() && meta_subtype != "0" {
            let sub_keys = get_registered_meta_keys(ctx, meta_type, meta_subtype);
            meta_keys = array_merge(&meta_keys, &sub_keys);
        }

        for (name_k, args_v) in meta_keys.iter() {
            let Value::Array(args) = args_v else {
                continue;
            };
            let Some(show_in_rest) = args.get_bytes(b"show_in_rest") else {
                continue;
            };
            if is_php_empty(show_in_rest) {
                continue;
            }

            let name_val = match name_k {
                Key::String(b) => Value::String(b.clone()),
                Key::Int(n) => Value::Int(*n),
            };

            let raw_rest_args = match show_in_rest {
                Value::Array(a) => a.clone(),
                _ => PhpArray::new(),
            };

            let arg_type = match args.get_bytes(b"type") {
                Some(v) if !is_php_empty(v) => v.clone(),
                _ => Value::Null,
            };
            let single = args
                .get_bytes(b"single")
                .cloned()
                .unwrap_or(Value::Bool(false));

            let mut default_prepare_cb = PhpArray::new();
            default_prepare_cb.insert(Key::Int(0), self.instance_marker());
            default_prepare_cb.insert(Key::Int(1), text("prepare_value"));

            let mut default_args = PhpArray::new();
            default_args.insert(key("name"), name_val);
            default_args.insert(key("single"), single);
            default_args.insert(key("type"), arg_type.clone());
            default_args.insert(key("schema"), Value::Array(PhpArray::new()));
            default_args.insert(key("prepare_callback"), Value::Array(default_prepare_cb));

            let title = match args.get_bytes(b"label") {
                Some(v) if !is_php_empty(v) => v.clone(),
                _ => text(""),
            };
            let description = match args.get_bytes(b"description") {
                Some(v) if !is_php_empty(v) => v.clone(),
                _ => text(""),
            };
            let default_val = args.get_bytes(b"default").cloned().unwrap_or(Value::Null);

            let mut default_schema = PhpArray::new();
            default_schema.insert(key("type"), arg_type);
            default_schema.insert(key("title"), title);
            default_schema.insert(key("description"), description);
            default_schema.insert(key("default"), default_val);

            let mut rest_args = array_merge(&default_args, &raw_rest_args);
            let existing_schema = match rest_args.get_bytes(b"schema") {
                Some(Value::Array(s)) => s.clone(),
                _ => PhpArray::new(),
            };
            let mut merged_schema = array_merge(&default_schema, &existing_schema);

            let mut resolved_type = match rest_args.get_bytes(b"type") {
                Some(v) if !is_php_empty(v) => v.clone(),
                _ => Value::Null,
            };
            if let Some(st) = merged_schema.get_bytes(b"type")
                && !is_php_empty(st)
            {
                resolved_type = st.clone();
            }

            if matches!(
                merged_schema.get_bytes(b"default"),
                None | Some(Value::Null)
            ) {
                merged_schema.insert(
                    key("default"),
                    Self::get_empty_value_for_type(&resolved_type),
                );
            }

            merged_schema = rest_default_additional_properties_to_false(&merged_schema);

            let valid_type = matches!(
                resolved_type,
                Value::String(ref b) if VALID_META_TYPES.contains(&b.as_slice())
            );
            if !valid_type {
                continue;
            }

            let is_single = rest_args
                .get_bytes(b"single")
                .is_some_and(|v| !is_php_empty(v));
            let final_schema = if !is_single {
                let mut wrapper = PhpArray::new();
                wrapper.insert(key("type"), text("array"));
                wrapper.insert(key("items"), Value::Array(merged_schema));
                wrapper
            } else {
                merged_schema
            };
            rest_args.insert(key("schema"), Value::Array(final_schema));

            registered.insert(name_k.clone(), Value::Array(rest_args));
        }

        registered
    }

    /// `WP_REST_Meta_Fields::get_field_schema()`.
    fn get_field_schema<C: RestMetaFieldsContext>(&self, ctx: &mut C) -> PhpArray {
        let fields = self.get_registered_fields(ctx);

        let mut context = PhpArray::new();
        context.insert(Key::Int(0), text("view"));
        context.insert(Key::Int(1), text("edit"));

        let mut properties = PhpArray::new();
        for (_, args_v) in fields.iter() {
            let Value::Array(args) = args_v else {
                continue;
            };
            let name_key = match args.get_bytes(b"name") {
                Some(Value::Int(n)) => Key::Int(*n),
                Some(other) => Key::from_bytes(php_to_string_bytes(other)),
                None => Key::from_bytes(Vec::new()),
            };
            let field_schema = args.get_bytes(b"schema").cloned().unwrap_or(Value::Null);
            properties.insert(name_key, field_schema);
        }

        let mut validate_cb = PhpArray::new();
        validate_cb.insert(Key::Int(0), self.instance_marker());
        validate_cb.insert(Key::Int(1), text("check_meta_is_array"));

        let mut arg_options = PhpArray::new();
        arg_options.insert(key("sanitize_callback"), Value::Null);
        arg_options.insert(key("validate_callback"), Value::Array(validate_cb));

        let mut schema = PhpArray::new();
        schema.insert(key("description"), text("Meta fields."));
        schema.insert(key("type"), text("object"));
        schema.insert(key("context"), Value::Array(context));
        schema.insert(key("properties"), Value::Array(properties));
        schema.insert(key("arg_options"), Value::Array(arg_options));
        schema
    }

    /// `WP_REST_Meta_Fields::prepare_value( $value, $request, $args )`.
    fn prepare_value<C: EscapeContext + UrlContext>(
        ctx: &mut C,
        mut value: Value,
        _request: &WpRestRequest,
        args: &PhpArray,
    ) -> Value {
        let single = args.get_bytes(b"single").is_some_and(Value::to_bool);
        let schema = if single {
            match args.get_bytes(b"schema") {
                Some(Value::Array(s)) => s.clone(),
                _ => PhpArray::new(),
            }
        } else {
            match args.get_bytes(b"schema") {
                Some(Value::Array(s)) => match s.get_bytes(b"items") {
                    Some(Value::Array(items)) => items.clone(),
                    _ => PhpArray::new(),
                },
                _ => PhpArray::new(),
            }
        };

        if matches!(&value, Value::String(b) if b.is_empty())
            && let Some(schema_type) = schema.get_bytes(b"type")
            && matches!(
                schema_type,
                Value::String(t) if EMPTY_VALUE_TYPES.contains(&t.as_slice())
            )
        {
            value = Self::get_empty_value_for_type(schema_type);
        }

        if rest_validate_value_from_schema(ctx, &value, &schema, b"").is_err() {
            return Value::Null;
        }

        rest_sanitize_value_from_schema(ctx, &value, &schema, b"")
    }

    /// `WP_REST_Meta_Fields::check_meta_is_array( $value, $request, $param )`.
    fn check_meta_is_array(&self, value: &Value, _request: &WpRestRequest, _param: &str) -> Value {
        if matches!(value, Value::Array(_)) {
            value.clone()
        } else {
            Value::Bool(false)
        }
    }

    /// `WP_REST_Meta_Fields::default_additional_properties_to_false( $schema )`.
    fn default_additional_properties_to_false<C: RestMetaFieldsContext>(
        &self,
        ctx: &mut C,
        schema: &PhpArray,
    ) -> PhpArray {
        deprecated_function(
            ctx,
            b"WP_REST_Meta_Fields::default_additional_properties_to_false",
            b"5.6.0",
            b"rest_default_additional_properties_to_false()",
            ctx.wp_debug(),
        );
        rest_default_additional_properties_to_false(schema)
    }

    /// `WP_REST_Meta_Fields::get_empty_value_for_type( $type )`.
    fn get_empty_value_for_type(schema_type: &Value) -> Value {
        let Value::String(bytes) = schema_type else {
            return Value::Null;
        };
        match bytes.as_slice() {
            b"string" => text(""),
            b"boolean" => Value::Bool(false),
            b"integer" => Value::Int(0),
            b"number" => Value::Float(0.0),
            b"array" | b"object" => Value::Array(PhpArray::new()),
            _ => Value::Null,
        }
    }
}

/// Port of `WP_REST_Comment_Meta_Fields` from
/// `wp-includes/rest-api/fields/class-wp-rest-comment-meta-fields.php`.
#[derive(Clone, Copy, Debug, Default)]
pub struct WpRestCommentMetaFields;

impl WpRestCommentMetaFields {
    pub fn new() -> Self {
        Self
    }

    pub fn get_meta_type(&self) -> &str {
        "comment"
    }

    pub fn get_meta_subtype(&self) -> &str {
        "comment"
    }

    pub fn get_rest_field_type(&self) -> &str {
        "comment"
    }
}

impl WpRestMetaFields for WpRestCommentMetaFields {
    fn php_class_name(&self) -> &str {
        "WP_REST_Comment_Meta_Fields"
    }

    fn get_meta_type(&self) -> &str {
        WpRestCommentMetaFields::get_meta_type(self)
    }

    fn get_meta_subtype(&self) -> &str {
        WpRestCommentMetaFields::get_meta_subtype(self)
    }

    fn get_rest_field_type(&self) -> &str {
        WpRestCommentMetaFields::get_rest_field_type(self)
    }
}

/// Port of `WP_REST_Post_Meta_Fields` from
/// `wp-includes/rest-api/fields/class-wp-rest-post-meta-fields.php`.
#[derive(Clone, Debug)]
pub struct WpRestPostMetaFields {
    pub post_type: String,
}

impl WpRestPostMetaFields {
    /// `WP_REST_Post_Meta_Fields::__construct( $post_type )`.
    pub fn new(post_type: impl Into<String>) -> Self {
        Self {
            post_type: post_type.into(),
        }
    }

    pub fn get_meta_type(&self) -> &str {
        "post"
    }

    pub fn get_meta_subtype(&self) -> &str {
        &self.post_type
    }

    pub fn get_rest_field_type(&self) -> &str {
        &self.post_type
    }
}

impl WpRestMetaFields for WpRestPostMetaFields {
    fn php_class_name(&self) -> &str {
        "WP_REST_Post_Meta_Fields"
    }

    fn get_meta_type(&self) -> &str {
        WpRestPostMetaFields::get_meta_type(self)
    }

    fn get_meta_subtype(&self) -> &str {
        WpRestPostMetaFields::get_meta_subtype(self)
    }

    fn get_rest_field_type(&self) -> &str {
        WpRestPostMetaFields::get_rest_field_type(self)
    }
}

/// Port of `WP_REST_Revision_Meta_Fields` from
/// `wp-includes/rest-api/fields/class-wp-rest-revision-meta-fields.php` (`@since 7.2.0`).
///
/// Exposes only registered post meta keys whose `revisions_enabled` flag is
/// truthy (matching `wp_post_revision_meta_keys( $post_type )`) when reading
/// revision meta.
#[derive(Clone, Debug)]
pub struct WpRestRevisionMetaFields {
    pub post_type: String,
}

impl WpRestRevisionMetaFields {
    /// `WP_REST_Revision_Meta_Fields::__construct( $post_type )`.
    pub fn new(post_type: impl Into<String>) -> Self {
        Self {
            post_type: post_type.into(),
        }
    }

    pub fn get_meta_type(&self) -> &str {
        "post"
    }

    pub fn get_meta_subtype(&self) -> &str {
        &self.post_type
    }

    pub fn get_rest_field_type(&self) -> &str {
        &self.post_type
    }

    /// Returns the revisioned meta keys registered for `post_type`, passed
    /// through the `wp_post_revision_meta_keys` filter.
    pub fn revisioned_meta_keys<C: RestMetaFieldsContext>(&self, ctx: &mut C) -> Vec<Vec<u8>> {
        let mut meta_keys = get_registered_meta_keys(ctx, "post", "");
        if !self.post_type.is_empty() && self.post_type != "0" {
            let sub_keys = get_registered_meta_keys(ctx, "post", &self.post_type);
            meta_keys = array_merge(&meta_keys, &sub_keys);
        }
        let mut revisioned = PhpArray::new();
        let mut idx = 0i64;
        for (k, v) in meta_keys.iter() {
            if let Value::Array(args) = v
                && args
                    .get_bytes(b"revisions_enabled")
                    .is_some_and(Value::to_bool)
            {
                let name = match k {
                    Key::String(b) => b.clone(),
                    Key::Int(n) => n.to_string().into_bytes(),
                };
                revisioned.insert(Key::Int(idx), Value::String(name));
                idx += 1;
            }
        }
        let filtered = wprs_hooks::apply_filters(
            ctx,
            "wp_post_revision_meta_keys",
            Value::Array(revisioned),
            &[text(&self.post_type)],
        );
        let Value::Array(arr) = filtered else {
            return Vec::new();
        };
        arr.iter()
            .filter_map(|(_, v)| match v {
                Value::String(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }
}

impl WpRestMetaFields for WpRestRevisionMetaFields {
    fn php_class_name(&self) -> &str {
        "WP_REST_Revision_Meta_Fields"
    }

    fn get_meta_type(&self) -> &str {
        WpRestRevisionMetaFields::get_meta_type(self)
    }

    fn get_meta_subtype(&self) -> &str {
        WpRestRevisionMetaFields::get_meta_subtype(self)
    }

    fn get_rest_field_type(&self) -> &str {
        WpRestRevisionMetaFields::get_rest_field_type(self)
    }

    fn get_registered_fields<C: RestMetaFieldsContext>(&self, ctx: &mut C) -> PhpArray {
        let revisioned = self.revisioned_meta_keys(ctx);
        let parent = WpRestPostMetaFields::new(self.post_type.clone()).get_registered_fields(ctx);
        let mut out = PhpArray::new();
        for (k, v) in parent.iter() {
            let name = match k {
                Key::String(b) => b.as_slice(),
                Key::Int(_) => continue,
            };
            if revisioned.iter().any(|rk| rk.as_slice() == name) {
                out.insert(k.clone(), v.clone());
            }
        }
        out
    }
}

/// Port of `WP_REST_Term_Meta_Fields` from
/// `wp-includes/rest-api/fields/class-wp-rest-term-meta-fields.php`.
#[derive(Clone, Debug)]
pub struct WpRestTermMetaFields {
    pub taxonomy: String,
}

impl WpRestTermMetaFields {
    /// `WP_REST_Term_Meta_Fields::__construct( $taxonomy )`.
    pub fn new(taxonomy: impl Into<String>) -> Self {
        Self {
            taxonomy: taxonomy.into(),
        }
    }

    pub fn get_meta_type(&self) -> &str {
        "term"
    }

    pub fn get_meta_subtype(&self) -> &str {
        &self.taxonomy
    }

    pub fn get_rest_field_type(&self) -> &str {
        if self.taxonomy == "post_tag" {
            "tag"
        } else {
            &self.taxonomy
        }
    }
}

impl WpRestMetaFields for WpRestTermMetaFields {
    fn php_class_name(&self) -> &str {
        "WP_REST_Term_Meta_Fields"
    }

    fn get_meta_type(&self) -> &str {
        WpRestTermMetaFields::get_meta_type(self)
    }

    fn get_meta_subtype(&self) -> &str {
        WpRestTermMetaFields::get_meta_subtype(self)
    }

    fn get_rest_field_type(&self) -> &str {
        WpRestTermMetaFields::get_rest_field_type(self)
    }
}

/// Port of `WP_REST_User_Meta_Fields` from
/// `wp-includes/rest-api/fields/class-wp-rest-user-meta-fields.php`.
#[derive(Clone, Copy, Debug, Default)]
pub struct WpRestUserMetaFields;

impl WpRestUserMetaFields {
    pub fn new() -> Self {
        Self
    }

    pub fn get_meta_type(&self) -> &str {
        "user"
    }

    pub fn get_meta_subtype(&self) -> &str {
        "user"
    }

    pub fn get_rest_field_type(&self) -> &str {
        "user"
    }
}

impl WpRestMetaFields for WpRestUserMetaFields {
    fn php_class_name(&self) -> &str {
        "WP_REST_User_Meta_Fields"
    }

    fn get_meta_type(&self) -> &str {
        WpRestUserMetaFields::get_meta_type(self)
    }

    fn get_meta_subtype(&self) -> &str {
        WpRestUserMetaFields::get_meta_subtype(self)
    }

    fn get_rest_field_type(&self) -> &str {
        WpRestUserMetaFields::get_rest_field_type(self)
    }
}

/// Minimal concrete base subclass that inherits `WP_REST_Meta_Fields::get_meta_subtype()`
/// (returns `""`) verbatim for direct differential testing of base methods.
#[derive(Clone, Debug)]
pub struct WpRestCustomMetaFields {
    pub class_name: String,
    pub meta_type: String,
    pub rest_field_type: String,
}

impl WpRestMetaFields for WpRestCustomMetaFields {
    fn php_class_name(&self) -> &str {
        &self.class_name
    }

    fn get_meta_type(&self) -> &str {
        &self.meta_type
    }

    fn get_rest_field_type(&self) -> &str {
        &self.rest_field_type
    }
}
