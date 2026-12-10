//! Host bridge trait connecting `wprs-wasm` to the WPRS server runtime,
//! enforcing per-extension permissions before dispatching each [`HostCall`].

use crate::abi::{HostCall, HostResponse, SseChunk};
use crate::manifest::ExtensionPermissions;
use crate::views::ViewEngine;
use serde_json::{Value, json};
use std::path::Path;

/// Implemented by `wprs-runtime`'s request `Ctx` (or a mock in tests) to serve
/// host calls from a sandboxed WASM extension.
pub trait WasmHostBridge {
    fn site_url(&mut self) -> String;
    fn admin_url(&mut self, path: &str) -> String;
    fn current_user(&mut self) -> Value;
    fn current_user_can(&mut self, capability: &str) -> bool;
    fn client_ip(&self) -> Option<String>;
    fn create_nonce(&mut self, action: &str) -> String;
    fn verify_nonce(&mut self, nonce: &str, action: &str) -> bool;

    fn get_option(&mut self, name: &str) -> Option<String>;
    fn update_option(&mut self, name: &str, value: &str) -> Result<(), String>;
    fn delete_option(&mut self, name: &str) -> Result<(), String>;

    fn get_transient(&mut self, name: &str) -> Option<String>;
    fn set_transient(&mut self, name: &str, value: &str, ttl_secs: u64) -> Result<(), String>;
    fn delete_transient(&mut self, name: &str) -> Result<(), String>;

    fn db_query(&mut self, sql: &str, params: &[Value]) -> Result<Vec<Value>, String>;
    fn db_execute(&mut self, sql: &str, params: &[Value]) -> Result<Value, String>;

    fn get_post(&mut self, id: i64) -> Result<Option<Value>, String>;
    fn query_posts(&mut self, args: &Value) -> Result<Vec<Value>, String>;
    fn insert_post(&mut self, post: &Value) -> Result<i64, String>;
    fn update_post(&mut self, id: i64, post: &Value) -> Result<(), String>;
    fn delete_post(&mut self, id: i64, force: bool) -> Result<(), String>;
    fn get_post_meta(&mut self, post_id: i64, key: &str) -> Option<String>;
    fn get_post_meta_batch(&mut self, post_ids: &[i64], keys: &[String]) -> Result<Value, String>;
    fn update_post_meta(&mut self, post_id: i64, key: &str, value: &str) -> Result<(), String>;
    fn delete_post_meta(&mut self, post_id: i64, key: &str) -> Result<(), String>;
    fn get_terms(&mut self, taxonomy: &str, object_ids: &[i64]) -> Result<Vec<Value>, String>;

    fn get_user(&mut self, id: u64) -> Result<Option<Value>, String>;
    fn query_users(&mut self, args: &Value) -> Result<Vec<Value>, String>;
    fn create_user(
        &mut self,
        login: &str,
        email: &str,
        password: &str,
        role: &str,
    ) -> Result<u64, String>;
    fn update_user(
        &mut self,
        id: u64,
        email: Option<&str>,
        display_name: Option<&str>,
    ) -> Result<(), String>;
    fn get_user_meta(&mut self, user_id: u64, key: &str) -> Option<String>;
    fn update_user_meta(&mut self, user_id: u64, key: &str, value: &str) -> Result<(), String>;
    fn ensure_role(
        &mut self,
        slug: &str,
        display_name: &str,
        caps: &[String],
    ) -> Result<(), String>;

    fn get_media(&mut self, id: i64) -> Result<Option<Value>, String>;
    fn list_media(&mut self, args: &Value) -> Result<Vec<Value>, String>;

    fn query_comments(&mut self, args: &Value) -> Result<Vec<Value>, String>;
    fn insert_comment(&mut self, comment: &Value) -> Result<i64, String>;
    fn update_comment_status(&mut self, id: i64, status: &str) -> Result<(), String>;

    fn cache_get(&mut self, group: &str, key: &str) -> Option<String>;
    fn cache_set(&mut self, group: &str, key: &str, value: &str);
    fn cache_delete(&mut self, group: &str, key: &str);
    fn cache_flush_page_cache(&mut self);

    fn scf_get_field(&mut self, post_id: i64, name: &str) -> Result<Value, String>;
    fn scf_get_fields(&mut self, post_id: i64) -> Result<Value, String>;
    fn scf_update_field(&mut self, post_id: i64, name: &str, value: &Value) -> Result<(), String>;
    fn scf_get_user_field(&mut self, user_id: u64, name: &str) -> Result<Value, String>;
    fn scf_get_term_field(&mut self, term_id: i64, name: &str) -> Result<Value, String>;
    fn scf_get_option_field(&mut self, name: &str) -> Result<Value, String>;

    fn commerce_get_product(&mut self, id: i64) -> Result<Option<Value>, String>;
    fn commerce_list_products(&mut self, args: &Value) -> Result<Vec<Value>, String>;
    fn commerce_create_product(&mut self, product: &Value) -> Result<i64, String>;
    fn commerce_update_product(&mut self, id: i64, product: &Value) -> Result<(), String>;
    fn commerce_get_order(&mut self, id: i64) -> Result<Option<Value>, String>;
    fn commerce_list_orders(&mut self, args: &Value) -> Result<Vec<Value>, String>;
    fn commerce_list_coupons(&mut self, args: &Value) -> Result<Vec<Value>, String>;
    fn commerce_update_order_status(
        &mut self,
        id: i64,
        status: &str,
        note: Option<&str>,
    ) -> Result<(), String>;
    fn commerce_add_order_note(
        &mut self,
        id: i64,
        note: &str,
        customer_note: bool,
    ) -> Result<i64, String>;
    fn commerce_get_cart(&mut self) -> Result<Value, String>;
    fn commerce_add_cart_fee(
        &mut self,
        name: &str,
        amount_cents: i64,
        taxable: bool,
    ) -> Result<(), String>;

    fn http_request(
        &mut self,
        method: &str,
        url: &str,
        headers: &std::collections::BTreeMap<String, String>,
        body: Option<&str>,
        timeout_ms: Option<u64>,
    ) -> Result<Value, String>;

    fn mail_send(
        &mut self,
        to: &[String],
        subject: &str,
        message: &str,
        headers: &[String],
    ) -> Result<bool, String>;

    fn enqueue_script(
        &mut self,
        handle: &str,
        src: &str,
        deps: &[String],
        in_footer: bool,
        module: bool,
    );
    fn enqueue_style(&mut self, handle: &str, src: &str, deps: &[String]);
    fn add_head_html(&mut self, html: &str);
    fn add_footer_html(&mut self, html: &str);
    fn add_admin_notice(&mut self, level: &str, html: &str);
    fn add_admin_head(&mut self, html: &str);

    fn do_action(&mut self, hook: &str, args: &[Value]);
    fn apply_filters(&mut self, hook: &str, value: Value, args: &[Value]) -> Value;

    fn media_get_info(&mut self, attachment_id: i64) -> Result<Option<Value>, String>;
    fn media_optimize_image(
        &mut self,
        attachment_id: i64,
        format: Option<&str>,
        max_width: Option<u32>,
        max_height: Option<u32>,
        quality: Option<u8>,
        keep_original: bool,
    ) -> Result<Value, String>;
}

/// Execution context passed to the host-call dispatcher for one WASM invocation.
pub struct CallScope<'a> {
    pub slug: &'a str,
    pub permissions: &'a ExtensionPermissions,
    pub views_dir: Option<&'a Path>,
    pub view_engine: &'a ViewEngine,
    pub sse_chunks: Vec<SseChunk>,
}

/// Enforce extension permissions and execute a [`HostCall`] against `bridge`.
pub fn dispatch_host_call(
    call: HostCall,
    scope: &mut CallScope<'_>,
    bridge: &mut dyn WasmHostBridge,
) -> HostResponse {
    match call {
        HostCall::Log { level, message } => {
            match level.to_ascii_lowercase().as_str() {
                "error" => tracing::error!(ext = scope.slug, "{message}"),
                "warn" => tracing::warn!(ext = scope.slug, "{message}"),
                "debug" => tracing::debug!(ext = scope.slug, "{message}"),
                _ => tracing::info!(ext = scope.slug, "{message}"),
            }
            HostResponse::ok(Value::Null)
        }
        HostCall::SiteUrl => HostResponse::ok(json!(bridge.site_url())),
        HostCall::AdminUrl { path } => HostResponse::ok(json!(bridge.admin_url(&path))),
        HostCall::CurrentUser => {
            let mut user = bridge.current_user();
            strip_sensitive_user_fields(&mut user);
            HostResponse::ok(user)
        }
        HostCall::CurrentUserCan { capability } => {
            HostResponse::ok(json!(bridge.current_user_can(&capability)))
        }
        HostCall::ClientIp => HostResponse::ok(json!(bridge.client_ip())),
        HostCall::CreateNonce { action } => {
            if !nonce_action_owned_by_slug(&action, scope.slug) {
                return HostResponse::err(format!(
                    "extension '{}' may only create nonces for actions prefixed with 'wprs_ext_{}_'",
                    scope.slug,
                    scope.slug.replace('-', "_")
                ));
            }
            HostResponse::ok(json!(bridge.create_nonce(&action)))
        }
        HostCall::VerifyNonce { nonce, action } => {
            if !nonce_action_owned_by_slug(&action, scope.slug) {
                return HostResponse::err(format!(
                    "extension '{}' may only verify nonces for actions prefixed with 'wprs_ext_{}_'",
                    scope.slug,
                    scope.slug.replace('-', "_")
                ));
            }
            HostResponse::ok(json!(bridge.verify_nonce(&nonce, &action)))
        }
        HostCall::GetOption { name } => {
            if !scope.permissions.options && !option_owned_by_slug(&name, scope.slug) {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] options = true for option '{name}'",
                    scope.slug
                ));
            }
            HostResponse::ok(json!(bridge.get_option(&name)))
        }
        HostCall::UpdateOption { name, value } => {
            if !scope.permissions.options && !option_owned_by_slug(&name, scope.slug) {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] options = true for option '{name}'",
                    scope.slug
                ));
            }
            match bridge.update_option(&name, &value) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::DeleteOption { name } => {
            if !scope.permissions.options && !option_owned_by_slug(&name, scope.slug) {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] options = true for option '{name}'",
                    scope.slug
                ));
            }
            match bridge.delete_option(&name) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::GetTransient { name } => {
            if !scope.permissions.options && !option_owned_by_slug(&name, scope.slug) {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] options = true for transient '{name}'",
                    scope.slug
                ));
            }
            HostResponse::ok(json!(bridge.get_transient(&name)))
        }
        HostCall::SetTransient {
            name,
            value,
            ttl_secs,
        } => {
            if !scope.permissions.options && !option_owned_by_slug(&name, scope.slug) {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] options = true for transient '{name}'",
                    scope.slug
                ));
            }
            match bridge.set_transient(&name, &value, ttl_secs) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::DeleteTransient { name } => {
            if !scope.permissions.options && !option_owned_by_slug(&name, scope.slug) {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] options = true for transient '{name}'",
                    scope.slug
                ));
            }
            match bridge.delete_transient(&name) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::DbQuery { sql, params } => {
            if !scope.permissions.sql {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] sql = true",
                    scope.slug
                ));
            }
            match bridge.db_query(&sql, &params) {
                Ok(rows) => HostResponse::ok(Value::Array(rows)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::DbExecute { sql, params } => {
            if !scope.permissions.sql {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] sql = true",
                    scope.slug
                ));
            }
            match bridge.db_execute(&sql, &params) {
                Ok(res) => HostResponse::ok(res),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::GetPost { id } => match bridge.get_post(id) {
            Ok(p) => HostResponse::ok(p.unwrap_or(Value::Null)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::QueryPosts { args } => match bridge.query_posts(&args) {
            Ok(posts) => HostResponse::ok(Value::Array(posts)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::InsertPost { post } => match bridge.insert_post(&post) {
            Ok(id) => HostResponse::ok(json!(id)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::UpdatePost { id, post } => match bridge.update_post(id, &post) {
            Ok(()) => HostResponse::ok(json!(true)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::DeletePost { id, force } => match bridge.delete_post(id, force) {
            Ok(()) => HostResponse::ok(json!(true)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::GetPostMeta { post_id, key } => {
            HostResponse::ok(json!(bridge.get_post_meta(post_id, &key)))
        }
        HostCall::GetPostMetaBatch { post_ids, keys } => {
            match bridge.get_post_meta_batch(&post_ids, &keys) {
                Ok(map) => HostResponse::ok(map),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::UpdatePostMeta {
            post_id,
            key,
            value,
        } => match bridge.update_post_meta(post_id, &key, &value) {
            Ok(()) => HostResponse::ok(json!(true)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::DeletePostMeta { post_id, key } => match bridge.delete_post_meta(post_id, &key) {
            Ok(()) => HostResponse::ok(json!(true)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::GetTerms {
            taxonomy,
            object_ids,
        } => match bridge.get_terms(&taxonomy, &object_ids) {
            Ok(terms) => HostResponse::ok(Value::Array(terms)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::GetUser { id } => {
            if !scope.permissions.users {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] users = true",
                    scope.slug
                ));
            }
            match bridge.get_user(id) {
                Ok(Some(mut u)) => {
                    strip_sensitive_user_fields(&mut u);
                    HostResponse::ok(u)
                }
                Ok(None) => HostResponse::ok(Value::Null),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::QueryUsers { args } => {
            if !scope.permissions.users {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] users = true",
                    scope.slug
                ));
            }
            match bridge.query_users(&args) {
                Ok(mut users) => {
                    for u in &mut users {
                        strip_sensitive_user_fields(u);
                    }
                    HostResponse::ok(Value::Array(users))
                }
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CreateUser {
            login,
            email,
            password,
            role,
        } => {
            if !scope.permissions.users {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] users = true",
                    scope.slug
                ));
            }
            match bridge.create_user(&login, &email, &password, &role) {
                Ok(id) => HostResponse::ok(json!(id)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::UpdateUser {
            id,
            email,
            display_name,
        } => {
            if !scope.permissions.users {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] users = true",
                    scope.slug
                ));
            }
            match bridge.update_user(id, email.as_deref(), display_name.as_deref()) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::GetUserMeta { user_id, key } => {
            if !scope.permissions.users {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] users = true",
                    scope.slug
                ));
            }
            if is_sensitive_user_meta_key(&key) {
                return HostResponse::err(format!(
                    "access to sensitive user meta key '{key}' is forbidden"
                ));
            }
            HostResponse::ok(json!(bridge.get_user_meta(user_id, &key)))
        }
        HostCall::UpdateUserMeta {
            user_id,
            key,
            value,
        } => {
            if !scope.permissions.users {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] users = true",
                    scope.slug
                ));
            }
            if is_sensitive_user_meta_key(&key) {
                return HostResponse::err(format!(
                    "modifying sensitive user meta key '{key}' is forbidden"
                ));
            }
            match bridge.update_user_meta(user_id, &key, &value) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::EnsureRole {
            slug,
            display_name,
            caps,
        } => {
            if !scope.permissions.users {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] users = true",
                    scope.slug
                ));
            }
            match bridge.ensure_role(&slug, &display_name, &caps) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::GetMedia { id } => match bridge.get_media(id) {
            Ok(m) => HostResponse::ok(m.unwrap_or(Value::Null)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::ListMedia { args } => match bridge.list_media(&args) {
            Ok(items) => HostResponse::ok(Value::Array(items)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::QueryComments { args } => match bridge.query_comments(&args) {
            Ok(list) => HostResponse::ok(Value::Array(list)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::InsertComment { comment } => match bridge.insert_comment(&comment) {
            Ok(id) => HostResponse::ok(json!(id)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::UpdateCommentStatus { id, status } => {
            match bridge.update_comment_status(id, &status) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CacheGet { group, key } => match resolve_cache_group(&group, scope) {
            Ok(effective_group) => {
                HostResponse::ok(json!(bridge.cache_get(&effective_group, &key)))
            }
            Err(e) => HostResponse::err(e),
        },
        HostCall::CacheSet { group, key, value } => match resolve_cache_group(&group, scope) {
            Ok(effective_group) => {
                bridge.cache_set(&effective_group, &key, &value);
                HostResponse::ok(json!(true))
            }
            Err(e) => HostResponse::err(e),
        },
        HostCall::CacheDelete { group, key } => match resolve_cache_group(&group, scope) {
            Ok(effective_group) => {
                bridge.cache_delete(&effective_group, &key);
                HostResponse::ok(json!(true))
            }
            Err(e) => HostResponse::err(e),
        },
        HostCall::CacheFlushPageCache => {
            bridge.cache_flush_page_cache();
            HostResponse::ok(json!(true))
        }
        HostCall::ScfGetField { post_id, name } => {
            if !scope.permissions.scf {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] scf = true",
                    scope.slug
                ));
            }
            match bridge.scf_get_field(post_id, &name) {
                Ok(v) => HostResponse::ok(v),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::ScfGetFields { post_id } => {
            if !scope.permissions.scf {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] scf = true",
                    scope.slug
                ));
            }
            match bridge.scf_get_fields(post_id) {
                Ok(v) => HostResponse::ok(v),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::ScfUpdateField {
            post_id,
            name,
            value,
        } => {
            if !scope.permissions.scf {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] scf = true",
                    scope.slug
                ));
            }
            match bridge.scf_update_field(post_id, &name, &value) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::ScfGetUserField { user_id, name } => {
            if !scope.permissions.scf {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] scf = true",
                    scope.slug
                ));
            }
            if is_sensitive_user_meta_key(&name) {
                return HostResponse::err(format!(
                    "access to sensitive user meta key '{name}' is forbidden"
                ));
            }
            match bridge.scf_get_user_field(user_id, &name) {
                Ok(v) => HostResponse::ok(v),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::ScfGetTermField { term_id, name } => {
            if !scope.permissions.scf {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] scf = true",
                    scope.slug
                ));
            }
            match bridge.scf_get_term_field(term_id, &name) {
                Ok(v) => HostResponse::ok(v),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::ScfGetOptionField { name } => {
            if !scope.permissions.scf {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] scf = true",
                    scope.slug
                ));
            }
            let clean = name.strip_prefix("options_").unwrap_or(&name);
            if clean.is_empty()
                || clean.starts_with('_')
                || clean.bytes().any(|b| b <= 0x20 || b == 0x7f)
            {
                return HostResponse::err(format!("invalid SCF option field name '{name}'"));
            }
            match bridge.scf_get_option_field(clean) {
                Ok(v) => HostResponse::ok(v),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CommerceGetProduct { id } => {
            if !scope.permissions.commerce {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] commerce = true",
                    scope.slug
                ));
            }
            match bridge.commerce_get_product(id) {
                Ok(p) => HostResponse::ok(p.unwrap_or(Value::Null)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CommerceListProducts { args } => {
            if !scope.permissions.commerce {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] commerce = true",
                    scope.slug
                ));
            }
            match bridge.commerce_list_products(&args) {
                Ok(list) => HostResponse::ok(Value::Array(list)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CommerceCreateProduct { product } => {
            if !scope.permissions.commerce {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] commerce = true",
                    scope.slug
                ));
            }
            match bridge.commerce_create_product(&product) {
                Ok(id) => HostResponse::ok(json!(id)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CommerceUpdateProduct { id, product } => {
            if !scope.permissions.commerce {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] commerce = true",
                    scope.slug
                ));
            }
            match bridge.commerce_update_product(id, &product) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CommerceGetOrder { id } => {
            if !scope.permissions.commerce {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] commerce = true",
                    scope.slug
                ));
            }
            match bridge.commerce_get_order(id) {
                Ok(o) => HostResponse::ok(o.unwrap_or(Value::Null)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CommerceListOrders { args } => {
            if !scope.permissions.commerce {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] commerce = true",
                    scope.slug
                ));
            }
            match bridge.commerce_list_orders(&args) {
                Ok(list) => HostResponse::ok(Value::Array(list)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CommerceListCoupons { args } => {
            if !scope.permissions.commerce {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] commerce = true",
                    scope.slug
                ));
            }
            match bridge.commerce_list_coupons(&args) {
                Ok(list) => HostResponse::ok(Value::Array(list)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CommerceUpdateOrderStatus { id, status, note } => {
            if !scope.permissions.commerce {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] commerce = true",
                    scope.slug
                ));
            }
            match bridge.commerce_update_order_status(id, &status, note.as_deref()) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CommerceAddOrderNote {
            id,
            note,
            customer_note,
        } => {
            if !scope.permissions.commerce {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] commerce = true",
                    scope.slug
                ));
            }
            match bridge.commerce_add_order_note(id, &note, customer_note) {
                Ok(note_id) => HostResponse::ok(json!(note_id)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CommerceGetCart => {
            if !scope.permissions.commerce {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] commerce = true",
                    scope.slug
                ));
            }
            match bridge.commerce_get_cart() {
                Ok(cart) => HostResponse::ok(cart),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::CommerceAddCartFee {
            name,
            amount_cents,
            taxable,
        } => {
            if !scope.permissions.commerce {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] commerce = true",
                    scope.slug
                ));
            }
            match bridge.commerce_add_cart_fee(&name, amount_cents, taxable) {
                Ok(()) => HostResponse::ok(json!(true)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::HttpRequest {
            method,
            url,
            headers,
            body,
            timeout_ms,
        } => {
            if let Err(e) = check_http_host_allowed(&url, &scope.permissions.http_hosts, scope.slug)
            {
                return HostResponse::err(e);
            }
            let mut cur_url = url;
            let mut cur_method = method;
            let mut cur_headers = headers;
            let mut cur_body = body;
            for hop in 0..=5 {
                let resp = match bridge.http_request(
                    &cur_method,
                    &cur_url,
                    &cur_headers,
                    cur_body.as_deref(),
                    timeout_ms,
                ) {
                    Ok(r) => r,
                    Err(e) => return HostResponse::err(e),
                };
                let status = resp.get("status").and_then(Value::as_u64).unwrap_or(0);
                let is_redirect = matches!(status, 301 | 302 | 303 | 307 | 308);
                let location = if is_redirect {
                    resp.get("headers")
                        .and_then(Value::as_object)
                        .and_then(|h| {
                            h.iter()
                                .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                                .and_then(|(_, v)| v.as_str())
                        })
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                } else {
                    None
                };
                let Some(loc) = location else {
                    return HostResponse::ok(resp);
                };
                if hop == 5 {
                    return HostResponse::err("too many HTTP redirects (max 5)");
                }
                let next_url = match resolve_redirect_url(&cur_url, &loc) {
                    Ok(u) => u,
                    Err(e) => return HostResponse::err(e),
                };
                if let Err(e) =
                    check_http_host_allowed(&next_url, &scope.permissions.http_hosts, scope.slug)
                {
                    return HostResponse::err(format!("redirect blocked: {e}"));
                }
                // Block HTTPS -> HTTP downgrade redirects.
                if cur_url.to_ascii_lowercase().starts_with("https://")
                    && next_url.to_ascii_lowercase().starts_with("http://")
                {
                    return HostResponse::err("redirect blocked: HTTPS to HTTP downgrade");
                }
                let prev_origin = extract_url_origin(&cur_url);
                let next_origin = extract_url_origin(&next_url);
                if prev_origin != next_origin {
                    cur_headers.retain(|k, _| {
                        !k.eq_ignore_ascii_case("authorization")
                            && !k.eq_ignore_ascii_case("cookie")
                    });
                }
                if status == 303
                    || ((status == 301 || status == 302) && cur_method.eq_ignore_ascii_case("POST"))
                {
                    cur_method = "GET".to_owned();
                    cur_body = None;
                }
                cur_url = next_url;
            }
            HostResponse::err("too many HTTP redirects")
        }
        HostCall::MailSend {
            to,
            subject,
            message,
            headers,
        } => {
            if !scope.permissions.mail {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] mail = true",
                    scope.slug
                ));
            }
            match bridge.mail_send(&to, &subject, &message, &headers) {
                Ok(sent) => HostResponse::ok(json!(sent)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::RenderView { template, context } => {
            let Some(views_dir) = scope.views_dir else {
                return HostResponse::err(format!(
                    "extension '{}' has no views directory",
                    scope.slug
                ));
            };
            match scope.view_engine.render(views_dir, &template, &context) {
                Ok(html) => HostResponse::ok(json!(html)),
                Err(e) => HostResponse::err(e),
            }
        }
        HostCall::EnqueueScript {
            handle,
            src,
            deps,
            in_footer,
            module,
        } => {
            bridge.enqueue_script(&handle, &src, &deps, in_footer, module);
            HostResponse::ok(json!(true))
        }
        HostCall::EnqueueStyle { handle, src, deps } => {
            bridge.enqueue_style(&handle, &src, &deps);
            HostResponse::ok(json!(true))
        }
        HostCall::AddHeadHtml { html } => {
            bridge.add_head_html(&html);
            HostResponse::ok(json!(true))
        }
        HostCall::AddFooterHtml { html } => {
            bridge.add_footer_html(&html);
            HostResponse::ok(json!(true))
        }
        HostCall::AddAdminNotice { level, html } => {
            if !scope.permissions.admin_html {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] admin_html = true",
                    scope.slug
                ));
            }
            bridge.add_admin_notice(&level, &html);
            HostResponse::ok(json!(true))
        }
        HostCall::AddAdminHead { html } => {
            if !scope.permissions.admin_html {
                return HostResponse::err(format!(
                    "extension '{}' lacks [permissions] admin_html = true",
                    scope.slug
                ));
            }
            bridge.add_admin_head(&html);
            HostResponse::ok(json!(true))
        }
        HostCall::DoAction { hook, args } => {
            bridge.do_action(&hook, &args);
            HostResponse::ok(Value::Null)
        }
        HostCall::ApplyFilters { hook, value, args } => {
            HostResponse::ok(bridge.apply_filters(&hook, value, &args))
        }
        HostCall::SseEmit { event, data } => {
            const MAX_SSE_CHUNKS: usize = 1024;
            const MAX_SSE_BYTES: usize = 4 * 1024 * 1024;
            let cur_bytes: usize = scope
                .sse_chunks
                .iter()
                .map(|c| c.event.as_ref().map_or(0, String::len) + c.data.len())
                .sum();
            let add_bytes = event.as_ref().map_or(0, String::len) + data.len();
            if scope.sse_chunks.len() >= MAX_SSE_CHUNKS
                || cur_bytes.saturating_add(add_bytes) > MAX_SSE_BYTES
            {
                return HostResponse::err("SSE buffer limit exceeded");
            }
            scope.sse_chunks.push(SseChunk { event, data });
            HostResponse::ok(json!(true))
        }
        HostCall::MediaGetInfo { attachment_id } => match bridge.media_get_info(attachment_id) {
            Ok(info) => HostResponse::ok(info.unwrap_or(Value::Null)),
            Err(e) => HostResponse::err(e),
        },
        HostCall::MediaOptimizeImage {
            attachment_id,
            format,
            max_width,
            max_height,
            quality,
            keep_original,
        } => {
            if !scope.permissions.media {
                return HostResponse::err(format!(
                    "extension '{}' lacks `permissions.media = true`",
                    scope.slug
                ));
            }
            match bridge.media_optimize_image(
                attachment_id,
                format.as_deref(),
                max_width,
                max_height,
                quality,
                keep_original,
            ) {
                Ok(val) => HostResponse::ok(val),
                Err(e) => HostResponse::err(e),
            }
        }
    }
}

fn option_owned_by_slug(name: &str, slug: &str) -> bool {
    if slug.is_empty() {
        return false;
    }
    let prefix = format!("{}_", slug.replace('-', "_"));
    let dash_prefix = format!("{slug}_");
    name.starts_with(&prefix) || name.starts_with(&dash_prefix)
}

fn nonce_action_owned_by_slug(action: &str, slug: &str) -> bool {
    if slug.is_empty() || action.is_empty() {
        return false;
    }
    let underscore_prefix = format!("wprs_ext_{}_", slug.replace('-', "_"));
    let dash_prefix = format!("wprs_ext_{slug}_");
    action
        .strip_prefix(&underscore_prefix)
        .or_else(|| action.strip_prefix(&dash_prefix))
        .is_some_and(|rest| !rest.is_empty())
}

fn is_sensitive_user_meta_key(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    matches!(
        k.as_str(),
        "session_tokens" | "_application_passwords" | "user_pass" | "user_activation_key"
    )
}

fn strip_sensitive_user_fields(val: &mut Value) {
    if let Some(obj) = val.as_object_mut() {
        for key in [
            "user_pass",
            "user_activation_key",
            "session_tokens",
            "_application_passwords",
            "password",
            "pass",
        ] {
            obj.remove(key);
        }
    }
}

fn is_user_cache_group(group: &str) -> bool {
    matches!(
        group.trim().to_ascii_lowercase().as_str(),
        "users" | "userlogins" | "usermeta" | "useremail" | "userslugs"
    )
}

fn resolve_cache_group(group: &str, scope: &CallScope<'_>) -> Result<String, String> {
    if is_user_cache_group(group) && !scope.permissions.users {
        return Err(format!(
            "extension '{}' lacks [permissions] users = true for cache group '{group}'",
            scope.slug
        ));
    }
    if !scope.permissions.options {
        if !option_owned_by_slug(group, scope.slug) {
            return Err(format!(
                "extension '{}' lacks [permissions] options = true for cache group '{group}'",
                scope.slug
            ));
        }
        return Ok(format!("ext:{}:{group}", scope.slug));
    }
    Ok(group.to_owned())
}

fn extract_url_origin(url: &str) -> Option<(String, String, u16)> {
    let (scheme, default_port, rest) = if let Some(r) = url.strip_prefix("https://") {
        ("https".to_owned(), 443u16, r)
    } else {
        let r = url.strip_prefix("http://")?;
        ("http".to_owned(), 80u16, r)
    };
    if rest.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    // Reject backslashes and userinfo (`@`) to avoid URL parser differentials.
    if authority.contains('\\') || authority.contains('@') {
        return None;
    }
    let (host, port) = if authority.starts_with('[') {
        let close = authority.find(']')?;
        let h = &authority[1..close];
        let p = authority[close + 1..]
            .strip_prefix(':')
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(default_port);
        (h.to_ascii_lowercase(), p)
    } else if let Some((h, p_str)) = authority.rsplit_once(':') {
        let p = p_str.parse::<u16>().ok()?;
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    let host = host.trim_end_matches('.').to_owned();
    (!host.is_empty()).then_some((scheme, host, port))
}

fn extract_url_host(url: &str) -> Option<String> {
    extract_url_origin(url).map(|(_, host, _)| host)
}

fn resolve_redirect_url(base: &str, location: &str) -> Result<String, String> {
    if location.starts_with("https://") || location.starts_with("http://") {
        return Ok(location.to_owned());
    }
    if location.starts_with("//") {
        let scheme = if base.starts_with("https://") {
            "https:"
        } else {
            "http:"
        };
        return Ok(format!("{scheme}{location}"));
    }
    if location.starts_with('/') {
        let scheme_end = base
            .find("://")
            .ok_or_else(|| format!("invalid base URL: {base}"))?
            + 3;
        let origin_end = base[scheme_end..]
            .find(['/', '?', '#'])
            .map(|i| scheme_end + i)
            .unwrap_or(base.len());
        return Ok(format!("{}{location}", &base[..origin_end]));
    }
    Err(format!(
        "unsupported relative redirect Location: {location}"
    ))
}

/// Extract host from an HTTP(S) URL and verify it is permitted by `http_hosts`.
/// Unconditionally blocks `wordpress.org` / `w.org` per WPRS policy.
pub fn check_http_host_allowed(
    url: &str,
    allowed_hosts: &[String],
    slug: &str,
) -> Result<(), String> {
    let host = extract_url_host(url)
        .ok_or_else(|| format!("only http(s) URLs with a valid host are allowed: {url}"))?;
    if host == "wordpress.org"
        || host.ends_with(".wordpress.org")
        || host == "w.org"
        || host.ends_with(".w.org")
    {
        return Err(format!("outbound requests to {host} are forbidden"));
    }
    if !allowed_hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&host))
    {
        return Err(format!(
            "extension '{slug}' is not permitted to contact '{host}' (add to [permissions] http_hosts)"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_host_allowlist_and_wporg_block() {
        let allowed = vec!["api.ewaypayments.com".into(), "ai-gateway.vercel.sh".into()];
        assert!(
            check_http_host_allowed("https://api.ewaypayments.com/Transaction", &allowed, "wfac")
                .is_ok()
        );
        assert!(check_http_host_allowed("https://evil.example/steal", &allowed, "wfac").is_err());
        let bad_allowed = vec!["api.wordpress.org".into()];
        assert!(
            check_http_host_allowed("https://api.wordpress.org/core", &bad_allowed, "x").is_err()
        );
    }
}
