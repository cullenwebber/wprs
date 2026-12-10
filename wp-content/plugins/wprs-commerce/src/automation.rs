//! WP-Cron & scheduled background maintenance tasks for WPRS Commerce:
//! - Auto-cancellation & restocking of unpaid pending orders past `hold_stock_minutes`
//! - Expired cart session pruning
//! - Low-stock inventory checks & alerts
//! - Action Scheduler persistent background job processing

use crate::orders::update_order_status;
use crate::schema::{ensure_schema, row_i32, row_i64, row_str, sql_str};
use crate::settings::load_settings;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use wprs_sdk::PluginHost;

/// Summary returned by [`run_scheduled_tasks`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AutomationReport {
    pub cancelled_unpaid_orders: usize,
    pub pruned_sessions: u64,
    pub low_stock_alerts: usize,
    pub actions_processed: usize,
    pub actions_failed: usize,
    pub errors: Vec<String>,
}

fn cancel_unpaid_orders_inner<C: PluginHost>(
    cx: &mut C,
    errors: &mut Vec<String>,
) -> Result<usize, String> {
    let settings = load_settings(cx);
    if settings.hold_stock_minutes <= 0 {
        return Ok(0);
    }
    let p = cx.host_table_prefix();
    let now_unix = cx.host_unix_time();
    let cutoff_unix = now_unix.saturating_sub(i64::from(settings.hold_stock_minutes) * 60);
    let Some(cutoff_dt) = chrono::DateTime::from_timestamp(cutoff_unix, 0) else {
        return Ok(0);
    };
    let cutoff_str = cutoff_dt.format("%Y-%m-%d %H:%M:%S").to_string();
    let cutoff_sql = sql_str(cx, &cutoff_str);
    let rows = cx.host_db_query(&format!(
        "SELECT id FROM {p}wc_orders \
         WHERE status = 'pending' AND created_at != '' AND created_at <= {cutoff_sql} \
         ORDER BY id ASC LIMIT 100"
    ))?;

    let mut cancelled = 0usize;
    for row in rows {
        let Some(order_id) = row_i64(&row, "id") else {
            continue;
        };
        if order_id <= 0 {
            continue;
        }
        match update_order_status(
            cx,
            order_id,
            "cancelled",
            Some("Unpaid order cancelled — hold stock limit reached."),
            "Cron",
        ) {
            Ok(_) => cancelled += 1,
            Err(err) => errors.push(format!("Cancel unpaid order #{order_id}: {err}")),
        }
    }
    Ok(cancelled)
}

/// Auto-cancel unpaid `pending` orders older than `settings.hold_stock_minutes` (restocking items).
pub fn cancel_unpaid_orders_now<C: PluginHost>(cx: &mut C) -> Result<usize, String> {
    ensure_schema(cx)?;
    let mut errors = Vec::new();
    let cancelled = cancel_unpaid_orders_inner(cx, &mut errors)?;
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    Ok(cancelled)
}

/// Delete all expired persistent cart sessions from `{prefix}wc_sessions`.
pub fn cleanup_expired_sessions_now<C: PluginHost>(cx: &mut C) -> Result<u64, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let now_unix = cx.host_unix_time();
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_sessions WHERE expires_at > 0 AND expires_at < {now_unix}"
    ))
}

/// Scan published managed-stock products at or below `settings.low_stock_threshold` and notify admin.
pub fn scan_low_stock_now<C: PluginHost>(cx: &mut C) -> Result<usize, String> {
    ensure_schema(cx)?;
    let settings = load_settings(cx);
    let p = cx.host_table_prefix();
    let threshold = settings.low_stock_threshold;
    let rows = cx.host_db_query(&format!(
        "SELECT id, name, sku, stock_quantity FROM {p}wc_products \
         WHERE status = 'publish' AND manage_stock = 1 AND stock_quantity <= {threshold} \
         ORDER BY stock_quantity ASC, id ASC LIMIT 200"
    ))?;
    let mut alerts = 0usize;
    for row in rows {
        let name = row_str(&row, "name");
        let sku = row_str(&row, "sku");
        let qty = row_i32(&row, "stock_quantity");
        alerts += 1;
        crate::emails::send_low_stock_email(cx, &name, &sku, qty, &settings);
    }
    Ok(alerts)
}

/// Run all periodic WPRS Commerce maintenance tasks:
/// 1. Auto-cancel unpaid `pending` orders older than `settings.hold_stock_minutes` (restocking items).
/// 2. Prune expired cart sessions.
/// 3. Scan managed-stock products at or below `settings.low_stock_threshold` and alert admin.
/// 4. Run due Action Scheduler background actions.
pub fn run_scheduled_tasks<C: PluginHost>(cx: &mut C) -> Result<AutomationReport, String> {
    ensure_schema(cx)?;
    let mut report = AutomationReport::default();

    // 1. Auto-cancel unpaid pending orders older than `hold_stock_minutes` (restocks automatically).
    match cancel_unpaid_orders_inner(cx, &mut report.errors) {
        Ok(cancelled) => report.cancelled_unpaid_orders = cancelled,
        Err(err) => report
            .errors
            .push(format!("Query unpaid pending orders: {err}")),
    }

    // 2. Prune expired cart sessions.
    match cleanup_expired_sessions_now(cx) {
        Ok(pruned) => report.pruned_sessions = pruned,
        Err(err) => report.errors.push(format!("Prune sessions: {err}")),
    }

    // 3. Check low-stock managed products (`stock_quantity <= settings.low_stock_threshold`).
    match scan_low_stock_now(cx) {
        Ok(alerts) => report.low_stock_alerts = alerts,
        Err(err) => report.errors.push(format!("Low-stock scan: {err}")),
    }

    // 4. Run due Action Scheduler background actions.
    match crate::scheduler::run_due_actions(cx, 50) {
        Ok(sched) => {
            report.actions_processed = sched.processed;
            report.actions_failed = sched.failed;
            report.errors.extend(sched.errors);
        }
        Err(err) => report.errors.push(format!("Action Scheduler: {err}")),
    }

    Ok(report)
}

/// Register the `wprs_commerce_maintenance` background cron task with WPRS.
pub fn register_commerce_cron<C: PluginHost + 'static>(cx: &mut C) {
    wprs_sdk::register_cron_task(
        cx,
        "wprs_commerce_maintenance",
        Arc::new(|cx| {
            let _ = run_scheduled_tasks(cx)?;
            Ok(())
        }),
    );
}
