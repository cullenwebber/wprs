//! WooCommerce-compatible REST API keys (`ck_`/`cs_`) and outbound signed webhooks.

use crate::crypto::{constant_time_eq, generate_api_keypair, sha256_hex, sign_webhook_base64};
use crate::schema::{
    ensure_schema, insert_returning_id, now_utc_str, row_i32, row_i64, row_str, sql_str,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use std::collections::HashMap;
use wprs_sdk::PluginHost;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeyRecord {
    pub id: i64,
    pub user_id: u64,
    pub description: String,
    /// `"read"`, `"write"`, or `"read_write"`.
    pub permissions: String,
    pub truncated_key: String,
    pub last_access: String,
    pub created_at: String,
}

/// Returned only once at creation time so the admin can copy both keys.
#[derive(Debug, Clone)]
pub struct CreatedApiKey {
    pub record: ApiKeyRecord,
    pub consumer_key: String,
    pub consumer_secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyAuth {
    pub key_id: i64,
    pub user_id: u64,
    pub permissions: String,
}

impl ApiKeyAuth {
    pub fn can_read(&self) -> bool {
        matches!(self.permissions.as_str(), "read" | "read_write")
    }

    pub fn can_write(&self) -> bool {
        matches!(self.permissions.as_str(), "write" | "read_write")
    }
}

pub fn create_api_key<C: PluginHost>(
    cx: &mut C,
    user_id: u64,
    description: &str,
    permissions: &str,
) -> Result<CreatedApiKey, String> {
    ensure_schema(cx)?;
    let perm = match permissions.trim().to_ascii_lowercase().as_str() {
        "write" => "write",
        "read_write" => "read_write",
        _ => "read",
    };
    let (ck, cs) = generate_api_keypair();
    let hash = sha256_hex(ck.as_bytes());
    let secret_hash = format!("sha256:{}", sha256_hex(cs.as_bytes()));
    let truncated = ck
        .chars()
        .rev()
        .take(7)
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>();
    let now = now_utc_str(cx);
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_api_keys");
    let sql = format!(
        "INSERT INTO {table} (user_id, description, permissions, consumer_key_hash, consumer_secret, truncated_key, last_access, created_at) \
         VALUES ({uid}, {desc}, {perm}, {hash}, {cs}, {trunc}, '', {now})",
        uid = user_id.max(1),
        desc = sql_str(cx, description),
        perm = sql_str(cx, perm),
        hash = sql_str(cx, &hash),
        cs = sql_str(cx, &secret_hash),
        trunc = sql_str(cx, &truncated),
        now = sql_str(cx, &now),
    );
    let id = insert_returning_id(cx, &sql, &table)?;
    Ok(CreatedApiKey {
        record: ApiKeyRecord {
            id,
            user_id: user_id.max(1),
            description: description.to_owned(),
            permissions: perm.to_owned(),
            truncated_key: truncated,
            last_access: String::new(),
            created_at: now,
        },
        consumer_key: ck,
        consumer_secret: cs,
    })
}

pub fn list_api_keys<C: PluginHost>(cx: &mut C) -> Result<Vec<ApiKeyRecord>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT id, user_id, description, permissions, truncated_key, last_access, created_at \
         FROM {p}wc_api_keys ORDER BY id DESC"
    ))?;
    Ok(rows
        .iter()
        .map(|r| ApiKeyRecord {
            id: row_i64(r, "id").unwrap_or(0),
            user_id: row_i64(r, "user_id").unwrap_or(1) as u64,
            description: row_str(r, "description"),
            permissions: row_str(r, "permissions"),
            truncated_key: row_str(r, "truncated_key"),
            last_access: row_str(r, "last_access"),
            created_at: row_str(r, "created_at"),
        })
        .collect())
}

pub fn revoke_api_key<C: PluginHost>(cx: &mut C, id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let n = cx.host_db_execute(&format!("DELETE FROM {p}wc_api_keys WHERE id = {id}"))?;
    Ok(n > 0)
}

pub fn authenticate_api_key<C: PluginHost>(
    cx: &mut C,
    consumer_key: &str,
    consumer_secret: &str,
) -> Result<Option<ApiKeyAuth>, String> {
    ensure_schema(cx)?;
    if !consumer_key.starts_with("ck_") || consumer_secret.is_empty() {
        return Ok(None);
    }
    let hash = sha256_hex(consumer_key.as_bytes());
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT id, user_id, permissions, consumer_secret FROM {p}wc_api_keys \
         WHERE consumer_key_hash = {} LIMIT 1",
        sql_str(cx, &hash)
    ))?;
    let Some(r) = rows.first() else {
        return Ok(None);
    };
    let stored_secret = row_str(r, "consumer_secret");
    let secret_ok = if let Some(stored_hex) = stored_secret.strip_prefix("sha256:") {
        let candidate_hex = sha256_hex(consumer_secret.as_bytes());
        constant_time_eq(stored_hex.as_bytes(), candidate_hex.as_bytes())
    } else {
        constant_time_eq(stored_secret.as_bytes(), consumer_secret.as_bytes())
    };
    if !secret_ok {
        return Ok(None);
    }
    let key_id = row_i64(r, "id").unwrap_or(0);
    let now = sql_str(cx, &now_utc_str(cx));
    let _ = cx.host_db_execute(&format!(
        "UPDATE {p}wc_api_keys SET last_access = {now} WHERE id = {key_id}"
    ));
    Ok(Some(ApiKeyAuth {
        key_id,
        user_id: row_i64(r, "user_id").unwrap_or(1) as u64,
        permissions: row_str(r, "permissions"),
    }))
}

// --- Outbound Webhooks ---

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WebhookRecord {
    pub id: i64,
    pub name: String,
    /// e.g. `"order.created"`, `"order.updated"`, `"product.created"`, `"product.updated"`.
    pub topic: String,
    pub delivery_url: String,
    pub secret: String,
    pub status: String,
    pub failure_count: i32,
    pub created_at: String,
}

pub fn create_webhook<C: PluginHost>(
    cx: &mut C,
    mut wh: WebhookRecord,
) -> Result<WebhookRecord, String> {
    ensure_schema(cx)?;
    if wh.name.trim().is_empty() || wh.delivery_url.trim().is_empty() {
        return Err("Webhook name and delivery_url are required".into());
    }
    if wh.status.is_empty() {
        wh.status = "active".into();
    }
    if wh.secret.is_empty() {
        wh.secret = format!("whsec_{}", crate::crypto::random_hex(16));
    }
    wh.created_at = now_utc_str(cx);
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_webhooks");
    let sql = format!(
        "INSERT INTO {table} (name, topic, delivery_url, secret, status, failure_count, created_at) \
         VALUES ({name}, {topic}, {url}, {sec}, {st}, 0, {cr})",
        name = sql_str(cx, &wh.name),
        topic = sql_str(cx, &wh.topic),
        url = sql_str(cx, &wh.delivery_url),
        sec = sql_str(cx, &wh.secret),
        st = sql_str(cx, &wh.status),
        cr = sql_str(cx, &wh.created_at),
    );
    wh.id = insert_returning_id(cx, &sql, &table)?;
    Ok(wh)
}

fn parse_webhook_row(r: &HashMap<String, Option<String>>) -> WebhookRecord {
    WebhookRecord {
        id: row_i64(r, "id").unwrap_or(0),
        name: row_str(r, "name"),
        topic: row_str(r, "topic"),
        delivery_url: row_str(r, "delivery_url"),
        secret: row_str(r, "secret"),
        status: row_str(r, "status"),
        failure_count: row_i32(r, "failure_count"),
        created_at: row_str(r, "created_at"),
    }
}

pub fn get_webhook<C: PluginHost>(cx: &mut C, id: i64) -> Result<Option<WebhookRecord>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_webhooks WHERE id = {id} LIMIT 1"
    ))?;
    Ok(rows.first().map(parse_webhook_row))
}

pub fn list_webhooks<C: PluginHost>(cx: &mut C) -> Result<Vec<WebhookRecord>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!("SELECT * FROM {p}wc_webhooks ORDER BY id DESC"))?;
    Ok(rows.iter().map(parse_webhook_row).collect())
}

pub fn delete_webhook<C: PluginHost>(cx: &mut C, id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let n = cx.host_db_execute(&format!("DELETE FROM {p}wc_webhooks WHERE id = {id}"))?;
    Ok(n > 0)
}

fn deliver_webhook_record<C: PluginHost>(
    cx: &mut C,
    hook: &WebhookRecord,
    topic: &str,
    payload: &JsonValue,
) -> Result<(), String> {
    let effective_topic = if topic.trim().is_empty() {
        hook.topic.as_str()
    } else {
        topic
    };
    let body = serde_json::to_vec(payload)
        .map_err(|e| format!("Failed to serialize webhook payload: {e}"))?;
    let sig = sign_webhook_base64(&hook.secret, &body);
    let headers = vec![
        ("Content-Type".into(), "application/json".into()),
        ("X-WC-Webhook-Topic".into(), effective_topic.to_owned()),
        ("X-WC-Webhook-Signature".into(), sig),
        ("X-WC-Webhook-ID".into(), hook.id.to_string()),
    ];
    let p = cx.host_table_prefix();
    match cx.host_http_post(&hook.delivery_url, &headers, &body) {
        Ok((status, _)) if (200..300).contains(&status) => {
            if hook.failure_count > 0 {
                let _ = cx.host_db_execute(&format!(
                    "UPDATE {p}wc_webhooks SET failure_count = 0 WHERE id = {}",
                    hook.id
                ));
            }
            Ok(())
        }
        Ok((status, _)) => {
            let _ = cx.host_db_execute(&format!(
                "UPDATE {p}wc_webhooks SET failure_count = failure_count + 1 WHERE id = {}",
                hook.id
            ));
            Err(format!(
                "Webhook #{} delivery to {} returned HTTP {status}",
                hook.id, hook.delivery_url
            ))
        }
        Err(err) => {
            let _ = cx.host_db_execute(&format!(
                "UPDATE {p}wc_webhooks SET failure_count = failure_count + 1 WHERE id = {}",
                hook.id
            ));
            Err(format!(
                "Webhook #{} delivery to {} failed: {err}",
                hook.id, hook.delivery_url
            ))
        }
    }
}

/// Deliver a single webhook by ID. Used by Action Scheduler for async delivery and retries.
pub fn deliver_webhook_by_id<C: PluginHost>(
    cx: &mut C,
    webhook_id: i64,
    topic: &str,
    payload: &JsonValue,
) -> Result<(), String> {
    let hook =
        get_webhook(cx, webhook_id)?.ok_or_else(|| format!("Webhook #{webhook_id} not found"))?;
    if hook.status != "active" {
        return Err(format!(
            "Webhook #{webhook_id} is not active (status: {})",
            hook.status
        ));
    }
    deliver_webhook_record(cx, &hook, topic, payload)
}

/// Enqueue asynchronous delivery of a webhook through Action Scheduler.
pub fn enqueue_webhook_delivery<C: PluginHost>(
    cx: &mut C,
    webhook_id: i64,
    topic: &str,
    payload: &JsonValue,
) -> Result<i64, String> {
    let args = json!({
        "webhook_id": webhook_id,
        "topic": topic,
        "payload": payload,
    });
    crate::scheduler::schedule_single_action(
        cx,
        crate::scheduler::HOOK_DELIVER_WEBHOOK_ASYNC,
        &args,
        "woocommerce-webhooks",
        0,
    )
}

/// Dispatch a topic event to all active webhooks subscribed to `topic`.
/// Best-effort synchronous delivery: on HTTP/network failure, increments `failure_count`
/// and automatically enqueues a retry action in Action Scheduler (`delay_seconds = 60`)
/// without aborting checkout.
pub fn dispatch_event<C: PluginHost>(cx: &mut C, topic: &str, payload: &JsonValue) {
    let Ok(hooks) = list_webhooks(cx) else {
        return;
    };
    let active: Vec<WebhookRecord> = hooks
        .into_iter()
        .filter(|h| h.status == "active" && h.topic.eq_ignore_ascii_case(topic))
        .collect();
    if active.is_empty() {
        return;
    }
    for hook in active {
        if deliver_webhook_record(cx, &hook, &hook.topic, payload).is_err() {
            let retry_args = json!({
                "webhook_id": hook.id,
                "topic": hook.topic,
                "payload": payload,
            });
            let _ = crate::scheduler::schedule_single_action(
                cx,
                crate::scheduler::HOOK_DELIVER_WEBHOOK_ASYNC,
                &retry_args,
                "woocommerce-webhooks",
                60,
            );
        }
    }
}

pub fn webhook_to_wc_json(w: &WebhookRecord) -> JsonValue {
    json!({
        "id": w.id,
        "name": w.name,
        "status": w.status,
        "topic": w.topic,
        "delivery_url": w.delivery_url,
        "date_created": w.created_at,
    })
}
