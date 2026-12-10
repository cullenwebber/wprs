//! Typed host-call wrappers for drop-in WPRS WASM plugins and themes.

use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "wprs_v1")]
unsafe extern "C" {
    fn host_call(ptr: u32, len: u32) -> u64;
}

/// Low-level JSON call to `wprs_v1::host_call`.
pub fn raw_call(payload: Value) -> Result<Value, String> {
    #[cfg(target_arch = "wasm32")]
    {
        let bytes = serde_json::to_vec(&payload).map_err(|e| format!("encode host_call: {e}"))?;
        let packed = unsafe { host_call(bytes.as_ptr() as u32, bytes.len() as u32) };
        if packed == 0 {
            return Err("host_call returned null".into());
        }
        let ptr = (packed >> 32) as *mut u8;
        let len = (packed & 0xffff_ffff) as usize;
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        let parsed: Value =
            serde_json::from_slice(slice).map_err(|e| format!("decode host_call: {e}"))?;
        unsafe {
            crate::wprs_free(ptr as u32, len as u32);
        }
        if parsed.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(parsed.get("data").cloned().unwrap_or(Value::Null))
        } else {
            Err(parsed
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("host_call failed")
                .to_owned())
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = payload;
        Err("wprs_v1::host_call is only available on wasm32 targets".into())
    }
}

pub mod log {
    use super::*;
    pub fn info(message: &str) {
        let _ = raw_call(json!({ "op": "log", "level": "info", "message": message }));
    }
    pub fn warn(message: &str) {
        let _ = raw_call(json!({ "op": "log", "level": "warn", "message": message }));
    }
    pub fn error(message: &str) {
        let _ = raw_call(json!({ "op": "log", "level": "error", "message": message }));
    }
}

pub mod auth {
    use super::*;
    pub fn site_url() -> String {
        raw_call(json!({ "op": "site_url" }))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    }
    pub fn admin_url(path: &str) -> String {
        raw_call(json!({ "op": "admin_url", "path": path }))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    }
    pub fn current_user() -> Value {
        raw_call(json!({ "op": "current_user" })).unwrap_or(Value::Null)
    }
    pub fn current_user_can(capability: &str) -> bool {
        raw_call(json!({ "op": "current_user_can", "capability": capability }))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }
    pub fn create_nonce(action: &str) -> String {
        raw_call(json!({ "op": "create_nonce", "action": action }))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    }
    pub fn verify_nonce(nonce: &str, action: &str) -> bool {
        raw_call(json!({ "op": "verify_nonce", "nonce": nonce, "action": action }))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }
    pub fn client_ip() -> String {
        raw_call(json!({ "op": "client_ip" }))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    }
}

pub mod options {
    use super::*;
    pub fn get(name: &str) -> Option<String> {
        raw_call(json!({ "op": "get_option", "name": name }))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
    }
    pub fn update(name: &str, value: &str) -> Result<(), String> {
        raw_call(json!({ "op": "update_option", "name": name, "value": value })).map(|_| ())
    }
    pub fn delete(name: &str) -> Result<(), String> {
        raw_call(json!({ "op": "delete_option", "name": name })).map(|_| ())
    }
    pub fn get_transient(name: &str) -> Option<String> {
        raw_call(json!({ "op": "get_transient", "name": name }))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
    }
    pub fn set_transient(name: &str, value: &str, ttl_secs: u64) -> Result<(), String> {
        raw_call(json!({
            "op": "set_transient",
            "name": name,
            "value": value,
            "ttl_secs": ttl_secs
        }))
        .map(|_| ())
    }
    pub fn delete_transient(name: &str) -> Result<(), String> {
        raw_call(json!({ "op": "delete_transient", "name": name })).map(|_| ())
    }
}

pub mod db {
    use super::*;
    /// Run a parameterized SQL SELECT (`{prefix}` is substituted with the site's table prefix).
    pub fn query(sql: &str, params: &[Value]) -> Result<Vec<Value>, String> {
        let v = raw_call(json!({ "op": "db_query", "sql": sql, "params": params }))?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
    /// Run a parameterized SQL DDL/DML statement (`CREATE TABLE`, `INSERT`, `UPDATE`, `DELETE`).
    pub fn execute(sql: &str, params: &[Value]) -> Result<Value, String> {
        raw_call(json!({ "op": "db_execute", "sql": sql, "params": params }))
    }
}

pub mod posts {
    use super::*;
    pub fn get(id: i64) -> Result<Option<Value>, String> {
        let v = raw_call(json!({ "op": "get_post", "id": id }))?;
        Ok(if v.is_null() { None } else { Some(v) })
    }
    pub fn query(args: Value) -> Result<Vec<Value>, String> {
        let v = raw_call(json!({ "op": "query_posts", "args": args }))?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
    pub fn insert(post: Value) -> Result<i64, String> {
        let v = raw_call(json!({ "op": "insert_post", "post": post }))?;
        v.as_i64()
            .ok_or_else(|| "insert_post returned non-integer".into())
    }
    pub fn update(id: i64, post: Value) -> Result<bool, String> {
        let v = raw_call(json!({ "op": "update_post", "id": id, "post": post }))?;
        Ok(v.as_bool().unwrap_or(true))
    }
    pub fn delete(id: i64, force: bool) -> Result<bool, String> {
        let v = raw_call(json!({ "op": "delete_post", "id": id, "force": force }))?;
        Ok(v.as_bool().unwrap_or(true))
    }
    pub fn get_meta(post_id: i64, key: &str) -> Option<String> {
        raw_call(json!({ "op": "get_post_meta", "post_id": post_id, "key": key }))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
    }
    /// Batched meta fetch across many post IDs in one host call.
    pub fn get_meta_batch(post_ids: &[i64], keys: &[&str]) -> Result<Value, String> {
        raw_call(json!({
            "op": "get_post_meta_batch",
            "post_ids": post_ids,
            "keys": keys
        }))
    }
    pub fn update_meta(post_id: i64, key: &str, value: &str) -> Result<(), String> {
        raw_call(json!({
            "op": "update_post_meta",
            "post_id": post_id,
            "key": key,
            "value": value
        }))
        .map(|_| ())
    }
    pub fn delete_meta(post_id: i64, key: &str) -> Result<(), String> {
        raw_call(json!({ "op": "delete_post_meta", "post_id": post_id, "key": key })).map(|_| ())
    }
    pub fn get_terms(taxonomy: &str, object_ids: &[i64]) -> Result<Vec<Value>, String> {
        let v = raw_call(json!({
            "op": "get_terms",
            "taxonomy": taxonomy,
            "object_ids": object_ids
        }))?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
}

pub mod users {
    use super::*;
    pub fn get(id: u64) -> Result<Option<Value>, String> {
        let v = raw_call(json!({ "op": "get_user", "id": id }))?;
        Ok(if v.is_null() { None } else { Some(v) })
    }
    pub fn query(args: Value) -> Result<Vec<Value>, String> {
        let v = raw_call(json!({ "op": "query_users", "args": args }))?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
    pub fn create(login: &str, email: &str, password: &str, role: &str) -> Result<u64, String> {
        let v = raw_call(json!({
            "op": "create_user",
            "login": login,
            "email": email,
            "password": password,
            "role": role
        }))?;
        v.as_u64()
            .ok_or_else(|| "create_user returned non-integer".into())
    }
    pub fn update(id: u64, email: Option<&str>, display_name: Option<&str>) -> Result<(), String> {
        raw_call(json!({
            "op": "update_user",
            "id": id,
            "email": email,
            "display_name": display_name
        }))
        .map(|_| ())
    }
    pub fn get_meta(user_id: u64, key: &str) -> Option<String> {
        raw_call(json!({ "op": "get_user_meta", "user_id": user_id, "key": key }))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
    }
    pub fn update_meta(user_id: u64, key: &str, value: &str) -> Result<(), String> {
        raw_call(json!({
            "op": "update_user_meta",
            "user_id": user_id,
            "key": key,
            "value": value
        }))
        .map(|_| ())
    }
    pub fn ensure_role(slug: &str, display_name: &str, caps: &[&str]) -> Result<(), String> {
        raw_call(json!({
            "op": "ensure_role",
            "slug": slug,
            "display_name": display_name,
            "caps": caps
        }))
        .map(|_| ())
    }
}

pub mod media {
    use super::*;
    pub fn get(id: i64) -> Result<Option<Value>, String> {
        let v = raw_call(json!({ "op": "get_media", "id": id }))?;
        Ok(if v.is_null() { None } else { Some(v) })
    }
    pub fn list(args: Value) -> Result<Vec<Value>, String> {
        let v = raw_call(json!({ "op": "list_media", "args": args }))?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
    /// Return `{ id, file, url, mime_type, width, height, filesize_bytes }` for an attachment.
    pub fn get_info(attachment_id: i64) -> Result<Option<Value>, String> {
        let v = raw_call(json!({ "op": "media_get_info", "attachment_id": attachment_id }))?;
        Ok(if v.is_null() { None } else { Some(v) })
    }
    /// Resize and/or convert an uploaded image attachment (`"webp"`, `"jpeg"`, or `"png"`)
    /// safely inside `wp-content/uploads/` and update attachment metadata in the database.
    pub fn optimize_image(
        attachment_id: i64,
        format: Option<&str>,
        max_width: Option<u32>,
        max_height: Option<u32>,
        quality: Option<u8>,
        keep_original: bool,
    ) -> Result<Value, String> {
        raw_call(json!({
            "op": "media_optimize_image",
            "attachment_id": attachment_id,
            "format": format,
            "max_width": max_width,
            "max_height": max_height,
            "quality": quality,
            "keep_original": keep_original,
        }))
    }
}

pub mod comments {
    use super::*;
    pub fn query(args: Value) -> Result<Vec<Value>, String> {
        let v = raw_call(json!({ "op": "query_comments", "args": args }))?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
    pub fn insert(comment: Value) -> Result<i64, String> {
        let v = raw_call(json!({ "op": "insert_comment", "comment": comment }))?;
        v.as_i64()
            .ok_or_else(|| "insert_comment returned non-integer".into())
    }
    pub fn update_status(id: i64, status: &str) -> Result<(), String> {
        raw_call(json!({ "op": "update_comment_status", "id": id, "status": status })).map(|_| ())
    }
}

pub mod cache {
    use super::*;
    pub fn get(group: &str, key: &str) -> Option<String> {
        raw_call(json!({ "op": "cache_get", "group": group, "key": key }))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
    }
    pub fn set(group: &str, key: &str, value: &str) -> Result<(), String> {
        raw_call(json!({ "op": "cache_set", "group": group, "key": key, "value": value }))
            .map(|_| ())
    }
    pub fn delete(group: &str, key: &str) -> Result<(), String> {
        raw_call(json!({ "op": "cache_delete", "group": group, "key": key })).map(|_| ())
    }
    pub fn flush_page_cache() -> Result<(), String> {
        raw_call(json!({ "op": "cache_flush_page_cache" })).map(|_| ())
    }
}

pub mod scf {
    use super::*;
    pub fn get_field(post_id: i64, name: &str) -> Result<Value, String> {
        raw_call(json!({ "op": "scf_get_field", "post_id": post_id, "name": name }))
    }
    pub fn get_fields(post_id: i64) -> Result<Value, String> {
        raw_call(json!({ "op": "scf_get_fields", "post_id": post_id }))
    }
    pub fn update_field(post_id: i64, name: &str, value: Value) -> Result<(), String> {
        raw_call(json!({
            "op": "scf_update_field",
            "post_id": post_id,
            "name": name,
            "value": value
        }))
        .map(|_| ())
    }
    pub fn get_user_field(user_id: u64, name: &str) -> Result<Value, String> {
        raw_call(json!({ "op": "scf_get_user_field", "user_id": user_id, "name": name }))
    }
    pub fn get_term_field(term_id: i64, name: &str) -> Result<Value, String> {
        raw_call(json!({ "op": "scf_get_term_field", "term_id": term_id, "name": name }))
    }
    pub fn get_option_field(name: &str) -> Result<Value, String> {
        raw_call(json!({ "op": "scf_get_option_field", "name": name }))
    }
}

pub mod commerce {
    use super::*;
    pub fn get_product(id: i64) -> Result<Option<Value>, String> {
        let v = raw_call(json!({ "op": "commerce_get_product", "id": id }))?;
        Ok(if v.is_null() { None } else { Some(v) })
    }
    pub fn list_products(args: Value) -> Result<Vec<Value>, String> {
        let v = raw_call(json!({ "op": "commerce_list_products", "args": args }))?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
    pub fn create_product(product: Value) -> Result<i64, String> {
        let v = raw_call(json!({ "op": "commerce_create_product", "product": product }))?;
        v.as_i64()
            .ok_or_else(|| "commerce_create_product returned non-integer".into())
    }
    pub fn update_product(id: i64, product: Value) -> Result<(), String> {
        raw_call(json!({ "op": "commerce_update_product", "id": id, "product": product }))
            .map(|_| ())
    }
    pub fn get_order(id: i64) -> Result<Option<Value>, String> {
        let v = raw_call(json!({ "op": "commerce_get_order", "id": id }))?;
        Ok(if v.is_null() { None } else { Some(v) })
    }
    pub fn list_orders(args: Value) -> Result<Vec<Value>, String> {
        let v = raw_call(json!({ "op": "commerce_list_orders", "args": args }))?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
    pub fn list_coupons(args: Value) -> Result<Vec<Value>, String> {
        let v = raw_call(json!({ "op": "commerce_list_coupons", "args": args }))?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
    pub fn update_order_status(id: i64, status: &str, note: Option<&str>) -> Result<(), String> {
        raw_call(json!({
            "op": "commerce_update_order_status",
            "id": id,
            "status": status,
            "note": note
        }))
        .map(|_| ())
    }
    pub fn add_order_note(id: i64, note: &str, customer_note: bool) -> Result<i64, String> {
        let v = raw_call(json!({
            "op": "commerce_add_order_note",
            "id": id,
            "note": note,
            "customer_note": customer_note
        }))?;
        Ok(v.as_i64().unwrap_or(0))
    }
    pub fn get_cart() -> Result<Value, String> {
        raw_call(json!({ "op": "commerce_get_cart" }))
    }
    pub fn add_cart_fee(name: &str, amount_cents: i64, taxable: bool) -> Result<(), String> {
        raw_call(json!({
            "op": "commerce_add_cart_fee",
            "name": name,
            "amount_cents": amount_cents,
            "taxable": taxable
        }))
        .map(|_| ())
    }
}

pub mod http {
    use super::*;
    pub fn request(
        method: &str,
        url: &str,
        headers: BTreeMap<String, String>,
        body: Option<&str>,
        timeout_ms: Option<u64>,
    ) -> Result<Value, String> {
        raw_call(json!({
            "op": "http_request",
            "method": method,
            "url": url,
            "headers": headers,
            "body": body,
            "timeout_ms": timeout_ms
        }))
    }
    pub fn get(url: &str) -> Result<Value, String> {
        request("GET", url, BTreeMap::new(), None, Some(10_000))
    }
    pub fn post_json<T: Serialize>(
        url: &str,
        headers: BTreeMap<String, String>,
        body: &T,
    ) -> Result<Value, String> {
        let json_str = serde_json::to_string(body).map_err(|e| e.to_string())?;
        let mut h = headers;
        h.entry("Content-Type".into())
            .or_insert_with(|| "application/json".into());
        request("POST", url, h, Some(&json_str), Some(15_000))
    }
}

pub mod mail {
    use super::*;
    pub fn send(
        to: &[&str],
        subject: &str,
        message: &str,
        headers: &[&str],
    ) -> Result<bool, String> {
        let v = raw_call(json!({
            "op": "mail_send",
            "to": to,
            "subject": subject,
            "message": message,
            "headers": headers
        }))?;
        Ok(v.as_bool().unwrap_or(false))
    }
}

pub mod views {
    use super::*;
    /// Render a MiniJinja `.html`/`.jinja` template from this extension's `views/` directory natively.
    pub fn render<T: Serialize>(template: &str, context: &T) -> Result<String, String> {
        let ctx = serde_json::to_value(context).map_err(|e| e.to_string())?;
        let v = raw_call(json!({
            "op": "render_view",
            "template": template,
            "context": ctx
        }))?;
        v.as_str()
            .map(str::to_owned)
            .ok_or_else(|| "render_view returned non-string".into())
    }
}

pub mod assets {
    use super::*;
    pub fn enqueue_script(handle: &str, src: &str, deps: &[&str], in_footer: bool, module: bool) {
        let _ = raw_call(json!({
            "op": "enqueue_script",
            "handle": handle,
            "src": src,
            "deps": deps,
            "in_footer": in_footer,
            "module": module
        }));
    }
    pub fn enqueue_style(handle: &str, src: &str, deps: &[&str]) {
        let _ = raw_call(json!({
            "op": "enqueue_style",
            "handle": handle,
            "src": src,
            "deps": deps
        }));
    }
}

pub mod head {
    use super::*;
    /// Inject HTML directly before `</head>` (SEO meta tags, JSON-LD, analytics snippets).
    pub fn add_head_html(html: &str) {
        let _ = raw_call(json!({ "op": "add_head_html", "html": html }));
    }
    /// Inject HTML directly before `</body>` (chat widgets, deferred scripts, modals).
    pub fn add_footer_html(html: &str) {
        let _ = raw_call(json!({ "op": "add_footer_html", "html": html }));
    }
}

pub mod admin {
    use super::*;
    /// Queue a WP-Admin notice (`"info"`, `"success"`, `"warning"`, or `"error"`).
    pub fn add_notice(level: &str, html: &str) {
        let _ = raw_call(json!({ "op": "add_admin_notice", "level": level, "html": html }));
    }
    /// Inject CSS/JS/tags into the `wp-admin` `<head>`.
    pub fn add_head(html: &str) {
        let _ = raw_call(json!({ "op": "add_admin_head", "html": html }));
    }
}

pub mod hooks {
    use super::*;
    pub fn do_action(hook: &str, args: &[Value]) {
        let _ = raw_call(json!({ "op": "do_action", "hook": hook, "args": args }));
    }
    pub fn apply_filters(hook: &str, value: Value, args: &[Value]) -> Value {
        raw_call(json!({ "op": "apply_filters", "hook": hook, "value": value, "args": args }))
            .unwrap_or(value)
    }
}

pub mod sse {
    use super::*;
    /// Emit one Server-Sent Event frame during a streaming REST route.
    pub fn send(event: Option<&str>, data: &str) -> Result<(), String> {
        raw_call(json!({ "op": "sse_emit", "event": event, "data": data })).map(|_| ())
    }
}
