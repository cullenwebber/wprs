//! Persistent WooCommerce Action Scheduler background job queue.
//!
//! Stores scheduled, recurring, and retryable background actions in
//! `{prefix}wc_scheduled_actions` with exponential backoff on failure,
//! built-in WooCommerce 9.x maintenance/webhook handlers, and dynamic
//! dispatch to `wprs_sdk::hooks::do_action_dynamic` for third-party hooks.

use crate::schema::{
    ensure_schema, insert_returning_id, now_utc_str, row_i32, row_i64, row_str, sql_str,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use wprs_php::Value as PhpValue;
use wprs_sdk::PluginHost;

/// Atomic per-host throttle guard so periodic scheduler checks do a 1ns atomic load
/// and query the database at most once per `min_interval_secs` (default 60s).
#[derive(Default)]
struct SchedulerThrottleState {
    last_check_unix: AtomicI64,
}

/// Default action group name when none is supplied.
pub const DEFAULT_GROUP: &str = "woocommerce";

/// Built-in Action Scheduler hook constants.
pub const HOOK_DELIVER_WEBHOOK_ASYNC: &str = "woocommerce_deliver_webhook_async";
pub const HOOK_CANCEL_UNPAID_ORDERS: &str = "woocommerce_cancel_unpaid_orders";
pub const HOOK_CLEANUP_SESSIONS: &str = "woocommerce_cleanup_sessions";
pub const HOOK_LOW_STOCK_CHECK: &str = "woocommerce_low_stock_check";

/// Canonical Action Scheduler statuses.
pub const STATUS_PENDING: &str = "pending";
pub const STATUS_IN_PROGRESS: &str = "in-progress";
pub const STATUS_COMPLETE: &str = "complete";
pub const STATUS_FAILED: &str = "failed";
pub const STATUS_CANCELED: &str = "canceled";

/// A persisted row in `{prefix}wc_scheduled_actions`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScheduledAction {
    pub id: i64,
    pub hook: String,
    pub status: String,
    pub args_json: String,
    pub group_name: String,
    pub scheduled_at: i64,
    pub started_at: i64,
    pub completed_at: i64,
    pub attempts: i32,
    pub max_attempts: i32,
    pub recurrence_seconds: i64,
    pub last_error: String,
    pub created_at: String,
}

/// Aggregate counts of actions grouped by status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionStatusCounts {
    pub total: i64,
    pub pending: i64,
    pub in_progress: i64,
    pub complete: i64,
    pub failed: i64,
    pub canceled: i64,
}

/// Summary returned by [`run_due_actions`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SchedulerRunReport {
    pub processed: usize,
    pub completed: usize,
    pub failed: usize,
    pub rescheduled: usize,
    pub errors: Vec<String>,
}

enum ExecutionOutcome {
    Completed { rescheduled: bool },
    RescheduledOnError { error: String },
    Failed { error: String },
}

fn parse_action_row(row: &HashMap<String, Option<String>>) -> ScheduledAction {
    ScheduledAction {
        id: row_i64(row, "id").unwrap_or(0),
        hook: row_str(row, "hook"),
        status: row_str(row, "status"),
        args_json: row_str(row, "args_json"),
        group_name: row_str(row, "group_name"),
        scheduled_at: row_i64(row, "scheduled_at").unwrap_or(0),
        started_at: row_i64(row, "started_at").unwrap_or(0),
        completed_at: row_i64(row, "completed_at").unwrap_or(0),
        attempts: row_i32(row, "attempts"),
        max_attempts: row_i32(row, "max_attempts"),
        recurrence_seconds: row_i64(row, "recurrence_seconds").unwrap_or(0),
        last_error: row_str(row, "last_error"),
        created_at: row_str(row, "created_at"),
    }
}

fn format_unix_iso(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

fn normalize_status_filter(raw: &str) -> &str {
    match raw.trim() {
        "cancelled" => STATUS_CANCELED,
        other => other,
    }
}

/// Enqueue a new scheduled action in `{prefix}wc_scheduled_actions`.
pub fn enqueue_action<C: PluginHost>(
    cx: &mut C,
    hook: &str,
    args: &JsonValue,
    group: &str,
    scheduled_at: i64,
    max_attempts: i32,
    recurrence_seconds: i64,
) -> Result<i64, String> {
    ensure_schema(cx)?;
    let clean_hook = hook.trim();
    if clean_hook.is_empty() {
        return Err("Action hook name is required".into());
    }
    let clean_group = if group.trim().is_empty() {
        DEFAULT_GROUP
    } else {
        group.trim()
    };
    let args_json = serde_json::to_string(args).unwrap_or_else(|_| "{}".into());
    let max_attempts = max_attempts.max(1);
    let recurrence = recurrence_seconds.max(0);
    let sched_at = scheduled_at.max(0);
    let created_at = now_utc_str(cx);

    let p = cx.host_table_prefix();
    let table = format!("{p}wc_scheduled_actions");
    let sql = format!(
        "INSERT INTO {table} (
            hook, status, args_json, group_name, scheduled_at,
            started_at, completed_at, attempts, max_attempts,
            recurrence_seconds, last_error, created_at
        ) VALUES (
            {hook_sql}, '{STATUS_PENDING}', {args_sql}, {group_sql}, {sched_at},
            0, 0, 0, {max_attempts},
            {recurrence}, '', {created_sql}
        )",
        hook_sql = sql_str(cx, clean_hook),
        args_sql = sql_str(cx, &args_json),
        group_sql = sql_str(cx, clean_group),
        created_sql = sql_str(cx, &created_at),
    );
    insert_returning_id(cx, &sql, &table)
}

/// Schedule a one-off action to run after `delay_seconds` from now.
pub fn schedule_single_action<C: PluginHost>(
    cx: &mut C,
    hook: &str,
    args: &JsonValue,
    group: &str,
    delay_seconds: i64,
) -> Result<i64, String> {
    let scheduled_at = cx.host_unix_time().saturating_add(delay_seconds);
    enqueue_action(cx, hook, args, group, scheduled_at, 3, 0)
}

/// Schedule a recurring action that re-enqueues itself every `interval_seconds`.
pub fn schedule_recurring_action<C: PluginHost>(
    cx: &mut C,
    hook: &str,
    args: &JsonValue,
    group: &str,
    interval_seconds: i64,
) -> Result<i64, String> {
    let interval = interval_seconds.max(1);
    let scheduled_at = cx.host_unix_time().saturating_add(interval);
    enqueue_action(cx, hook, args, group, scheduled_at, 3, interval)
}

/// List scheduled actions with optional status, group, and substring search filters.
pub fn list_actions<C: PluginHost>(
    cx: &mut C,
    status: Option<&str>,
    group: Option<&str>,
    search: Option<&str>,
    limit: usize,
    offset: usize,
) -> Result<Vec<ScheduledAction>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let mut wheres = Vec::new();

    if let Some(st) = status {
        let trimmed = st.trim();
        if !trimmed.is_empty()
            && !trimmed.eq_ignore_ascii_case("all")
            && !trimmed.eq_ignore_ascii_case("any")
        {
            let norm = normalize_status_filter(trimmed);
            wheres.push(format!("status = {}", sql_str(cx, norm)));
        }
    }
    if let Some(grp) = group {
        let trimmed = grp.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("all") {
            wheres.push(format!("group_name = {}", sql_str(cx, trimmed)));
        }
    }
    if let Some(q) = search {
        let trimmed = q.trim();
        if !trimmed.is_empty() {
            let pattern = sql_str(
                cx,
                &format!(
                    "%{}%",
                    crate::schema::esc_like(&trimmed.to_ascii_lowercase())
                ),
            );
            let esc = sql_str(cx, "\\");
            wheres.push(format!(
                "(LOWER(hook) LIKE {pattern} ESCAPE {esc} OR LOWER(group_name) LIKE {pattern} ESCAPE {esc} \
                  OR LOWER(args_json) LIKE {pattern} ESCAPE {esc} OR LOWER(last_error) LIKE {pattern} ESCAPE {esc})"
            ));
        }
    }

    let where_clause = if wheres.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", wheres.join(" AND "))
    };
    let lim = if limit == 0 { 50 } else { limit.min(500) };

    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_scheduled_actions{where_clause} \
         ORDER BY scheduled_at DESC, id DESC LIMIT {lim} OFFSET {offset}"
    ))?;
    Ok(rows.iter().map(parse_action_row).collect())
}

/// Count scheduled actions grouped by status.
pub fn count_actions_by_status<C: PluginHost>(cx: &mut C) -> Result<ActionStatusCounts, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT status, COUNT(*) AS cnt FROM {p}wc_scheduled_actions GROUP BY status"
    ))?;
    let mut counts = ActionStatusCounts::default();
    for row in rows {
        let status = row_str(&row, "status");
        let cnt = row_i64(&row, "cnt").unwrap_or(0);
        counts.total += cnt;
        match status.trim() {
            STATUS_PENDING => counts.pending += cnt,
            STATUS_IN_PROGRESS => counts.in_progress += cnt,
            STATUS_COMPLETE => counts.complete += cnt,
            STATUS_FAILED => counts.failed += cnt,
            STATUS_CANCELED | "cancelled" => counts.canceled += cnt,
            _ => {}
        }
    }
    Ok(counts)
}

/// Fetch a single scheduled action by ID.
pub fn get_action<C: PluginHost>(cx: &mut C, id: i64) -> Result<Option<ScheduledAction>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_scheduled_actions WHERE id = {id} LIMIT 1"
    ))?;
    Ok(rows.first().map(parse_action_row))
}

/// Cancel a scheduled action if it is not already complete or canceled.
pub fn cancel_action<C: PluginHost>(cx: &mut C, id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let now = cx.host_unix_time();
    let affected = cx.host_db_execute(&format!(
        "UPDATE {p}wc_scheduled_actions \
         SET status = '{STATUS_CANCELED}', completed_at = {now} \
         WHERE id = {id} AND status NOT IN ('{STATUS_COMPLETE}', '{STATUS_CANCELED}')"
    ))?;
    Ok(affected > 0)
}

/// Reset an action back to `'pending'` scheduled for immediate execution.
pub fn retry_action<C: PluginHost>(cx: &mut C, id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let now = cx.host_unix_time();
    let affected = cx.host_db_execute(&format!(
        "UPDATE {p}wc_scheduled_actions \
         SET status = '{STATUS_PENDING}', scheduled_at = {now}, started_at = 0, \
             completed_at = 0, attempts = 0, last_error = '' \
         WHERE id = {id}"
    ))?;
    Ok(affected > 0)
}

/// Permanently delete a scheduled action row.
pub fn delete_action<C: PluginHost>(cx: &mut C, id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let affected = cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_scheduled_actions WHERE id = {id}"
    ))?;
    Ok(affected > 0)
}

/// Idempotently ensure core WooCommerce recurring maintenance actions are queued.
pub fn ensure_default_recurring_actions<C: PluginHost>(cx: &mut C) -> Result<(), String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let defaults: &[(&str, &str, i64)] = &[
        (HOOK_CANCEL_UNPAID_ORDERS, DEFAULT_GROUP, 3_600),
        (HOOK_CLEANUP_SESSIONS, DEFAULT_GROUP, 43_200),
        (HOOK_LOW_STOCK_CHECK, DEFAULT_GROUP, 86_400),
    ];

    for &(hook, group, interval) in defaults {
        let existing = cx.host_db_query(&format!(
            "SELECT id FROM {p}wc_scheduled_actions \
             WHERE hook = {hook_sql} AND status IN ('{STATUS_PENDING}', '{STATUS_IN_PROGRESS}') \
             LIMIT 1",
            hook_sql = sql_str(cx, hook),
        ))?;
        if existing.is_empty() {
            schedule_recurring_action(cx, hook, &json!({}), group, interval)?;
        }
    }
    Ok(())
}

/// Run due actions at most once per `min_interval_secs` (e.g. 60s) guarded by an `AtomicI64`
/// in `host_shared_state()`. Returns `Ok(None)` in ~1ns without touching the DB when throttled.
pub fn maybe_run_due_actions_throttled<C: PluginHost>(
    cx: &mut C,
    min_interval_secs: i64,
    max_batch: usize,
) -> Result<Option<SchedulerRunReport>, String> {
    let interval = min_interval_secs.max(1);
    let now = cx.host_unix_time();
    let state = cx
        .host_shared_state()
        .get_or_init(SchedulerThrottleState::default);
    let last = state.last_check_unix.load(Ordering::Relaxed);
    if last != 0 && now.saturating_sub(last) < interval {
        return Ok(None);
    }
    if state
        .last_check_unix
        .compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return Ok(None);
    }
    run_due_actions(cx, max_batch).map(Some)
}

/// Claim and run up to `max_batch` pending actions whose `scheduled_at <= now`.
pub fn run_due_actions<C: PluginHost>(
    cx: &mut C,
    max_batch: usize,
) -> Result<SchedulerRunReport, String> {
    ensure_schema(cx)?;
    if max_batch == 0 {
        return Ok(SchedulerRunReport::default());
    }
    let batch = max_batch.min(500);
    let p = cx.host_table_prefix();
    let now = cx.host_unix_time();

    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_scheduled_actions \
         WHERE status = '{STATUS_PENDING}' AND scheduled_at <= {now} \
         ORDER BY scheduled_at ASC, id ASC LIMIT {batch}"
    ))?;

    let mut report = SchedulerRunReport::default();
    for row in rows {
        let action = parse_action_row(&row);
        report.processed += 1;
        match execute_action(cx, &action)? {
            ExecutionOutcome::Completed { rescheduled } => {
                report.completed += 1;
                if rescheduled {
                    report.rescheduled += 1;
                }
            }
            ExecutionOutcome::RescheduledOnError { error } => {
                report.rescheduled += 1;
                report
                    .errors
                    .push(format!("Action #{} ({}): {error}", action.id, action.hook));
            }
            ExecutionOutcome::Failed { error } => {
                report.failed += 1;
                report
                    .errors
                    .push(format!("Action #{} ({}): {error}", action.id, action.hook));
            }
        }
    }
    Ok(report)
}

/// Immediately execute a single scheduled action by ID regardless of `scheduled_at`.
pub fn run_action_by_id<C: PluginHost>(cx: &mut C, id: i64) -> Result<ScheduledAction, String> {
    ensure_schema(cx)?;
    let action = get_action(cx, id)?.ok_or_else(|| format!("Scheduled action #{id} not found"))?;
    let _ = execute_action(cx, &action)?;
    get_action(cx, id)?.ok_or_else(|| format!("Scheduled action #{id} disappeared after execution"))
}

fn execute_action<C: PluginHost>(
    cx: &mut C,
    action: &ScheduledAction,
) -> Result<ExecutionOutcome, String> {
    let p = cx.host_table_prefix();
    let start_ts = cx.host_unix_time();
    let next_attempts = action.attempts.saturating_add(1);
    let max_attempts = action.max_attempts.max(1);

    cx.host_db_execute(&format!(
        "UPDATE {p}wc_scheduled_actions \
         SET status = '{STATUS_IN_PROGRESS}', attempts = {next_attempts}, started_at = {start_ts} \
         WHERE id = {}",
        action.id
    ))?;

    let dispatch_res = dispatch_action_hook(cx, &action.hook, &action.args_json);
    let done_ts = cx.host_unix_time();

    match dispatch_res {
        Ok(()) => {
            cx.host_db_execute(&format!(
                "UPDATE {p}wc_scheduled_actions \
                 SET status = '{STATUS_COMPLETE}', completed_at = {done_ts}, last_error = '' \
                 WHERE id = {}",
                action.id
            ))?;

            let mut rescheduled = false;
            if action.recurrence_seconds > 0 {
                let next_args: JsonValue =
                    serde_json::from_str(&action.args_json).unwrap_or_else(|_| json!({}));
                let next_at = done_ts.saturating_add(action.recurrence_seconds);
                enqueue_action(
                    cx,
                    &action.hook,
                    &next_args,
                    &action.group_name,
                    next_at,
                    max_attempts,
                    action.recurrence_seconds,
                )?;
                rescheduled = true;
            }
            Ok(ExecutionOutcome::Completed { rescheduled })
        }
        Err(err) => {
            let err_sql = sql_str(cx, &err);
            if next_attempts < max_attempts {
                let shift = u32::try_from(next_attempts.clamp(0, 6)).unwrap_or(6);
                let backoff_seconds = 60i64.saturating_mul(1i64 << shift);
                let retry_at = done_ts.saturating_add(backoff_seconds);
                cx.host_db_execute(&format!(
                    "UPDATE {p}wc_scheduled_actions \
                     SET status = '{STATUS_PENDING}', scheduled_at = {retry_at}, last_error = {err_sql} \
                     WHERE id = {}",
                    action.id
                ))?;
                Ok(ExecutionOutcome::RescheduledOnError { error: err })
            } else {
                cx.host_db_execute(&format!(
                    "UPDATE {p}wc_scheduled_actions \
                     SET status = '{STATUS_FAILED}', completed_at = {done_ts}, last_error = {err_sql} \
                     WHERE id = {}",
                    action.id
                ))?;
                Ok(ExecutionOutcome::Failed { error: err })
            }
        }
    }
}

fn dispatch_action_hook<C: PluginHost>(
    cx: &mut C,
    hook: &str,
    args_json: &str,
) -> Result<(), String> {
    match hook {
        HOOK_DELIVER_WEBHOOK_ASYNC => {
            let args: JsonValue = serde_json::from_str(args_json)
                .map_err(|e| format!("Invalid webhook action args JSON: {e}"))?;
            let webhook_id = args
                .get("webhook_id")
                .and_then(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                })
                .ok_or_else(|| "Missing or invalid 'webhook_id' in action args".to_string())?;
            let topic = args
                .get("topic")
                .and_then(JsonValue::as_str)
                .unwrap_or_default();
            let payload = args.get("payload").cloned().unwrap_or_else(|| json!({}));
            crate::webhooks::deliver_webhook_by_id(cx, webhook_id, topic, &payload)
        }
        HOOK_CANCEL_UNPAID_ORDERS => crate::automation::cancel_unpaid_orders_now(cx).map(|_| ()),
        HOOK_CLEANUP_SESSIONS => crate::automation::cleanup_expired_sessions_now(cx).map(|_| ()),
        HOOK_LOW_STOCK_CHECK => crate::automation::scan_low_stock_now(cx).map(|_| ()),
        custom_hook => {
            wprs_sdk::hooks::do_action_dynamic(
                cx,
                custom_hook,
                &[PhpValue::String(args_json.as_bytes().to_vec())],
            );
            Ok(())
        }
    }
}

/// Serialize a [`ScheduledAction`] for REST API and System Status endpoints.
pub fn action_to_json(a: &ScheduledAction) -> JsonValue {
    let args: JsonValue = serde_json::from_str(&a.args_json).unwrap_or_else(|_| json!({}));
    json!({
        "id": a.id,
        "hook": a.hook,
        "status": a.status,
        "args": args,
        "args_json": a.args_json,
        "group": a.group_name,
        "group_name": a.group_name,
        "scheduled_at": a.scheduled_at,
        "scheduled_date": format_unix_iso(a.scheduled_at),
        "started_at": a.started_at,
        "started_date": format_unix_iso(a.started_at),
        "completed_at": a.completed_at,
        "completed_date": format_unix_iso(a.completed_at),
        "attempts": a.attempts,
        "max_attempts": a.max_attempts,
        "recurrence_seconds": a.recurrence_seconds,
        "last_error": a.last_error,
        "created_at": a.created_at,
    })
}
