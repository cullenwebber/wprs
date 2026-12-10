//! Scheduled actions (the upstream Action Scheduler queue) stored in
//! `{prefix}wpmailsmtp_tasks_meta`: email log retention, debug event
//! retention and the weekly Email Summary. Due tasks run opportunistically
//! (at most once every few minutes per process) and from
//! `wprs wp smtp tasks run`.

use crate::reports;
use crate::settings;
use crate::store::{self, Task};
use std::sync::atomic::{AtomicI64, Ordering};
use wprs_sdk::PluginHost;

pub const ACTION_LOG_RETENTION: &str = "wp_mail_smtp_process_email_log_retention";
pub const ACTION_DEBUG_RETENTION: &str = "wp_mail_smtp_debug_events_retention";
pub const ACTION_SUMMARY: &str = "wp_mail_smtp_summary_report_email";

const DAY: i64 = 86_400;
const WEEK: i64 = 7 * DAY;
/// Minimum seconds between opportunistic queue checks per process.
const CHECK_INTERVAL: i64 = 300;

/// Retention choices `(seconds, label)`; 0 keeps records forever.
pub const RETENTION_PERIODS: &[(i64, &str)] = &[
    (0, "Forever"),
    (DAY, "1 Day"),
    (WEEK, "1 Week"),
    (2_628_000, "1 Month"),
    (7_884_000, "3 Months"),
    (15_770_000, "6 Months"),
    (31_536_000, "1 Year"),
];

/// Human label for a task action.
pub fn action_label(action: &str) -> &str {
    match action {
        ACTION_LOG_RETENTION => "Email Log Retention Cleanup",
        ACTION_DEBUG_RETENTION => "Debug Events Retention Cleanup",
        ACTION_SUMMARY => "Weekly Email Summary",
        other => other,
    }
}

/// `(action, outcome)` of one executed task.
pub type TaskRun = (String, Result<String, String>);

#[derive(Default)]
struct NextCheck(AtomicI64);

/// Next Monday 08:00 UTC after `now`.
fn next_monday(now: i64) -> i64 {
    let days_since_epoch = now.div_euclid(DAY);
    // 1970-01-01 was a Thursday (weekday index 3 from Monday).
    let weekday = (days_since_epoch + 3).rem_euclid(7);
    let mut target = (days_since_epoch + (7 - weekday)) * DAY + 8 * 3600;
    if target <= now {
        target += WEEK;
    }
    target
}

/// Make sure each recurring action has a pending row.
pub fn ensure_scheduled<C: PluginHost>(cx: &mut C) -> Result<(), String> {
    let now = cx.host_now();
    store::schedule_task(cx, ACTION_LOG_RETENTION, now + 60, DAY)?;
    store::schedule_task(cx, ACTION_DEBUG_RETENTION, now + 120, DAY)?;
    store::schedule_task(cx, ACTION_SUMMARY, next_monday(now), WEEK)?;
    Ok(())
}

/// Execute one action now.
pub fn run_action<C: PluginHost>(cx: &mut C, action: &str) -> Result<String, String> {
    let current = settings::load(cx);
    let now = cx.host_now();
    match action {
        ACTION_LOG_RETENTION => {
            let period = current.int("logs", "retention_period");
            if period <= 0 {
                return Ok("Email log retention is set to Forever; nothing to delete.".into());
            }
            let deleted = store::prune_logs(cx, &store::mysql_date(now - period))?;
            Ok(format!("Deleted {deleted} email log entries."))
        }
        ACTION_DEBUG_RETENTION => {
            let period = current.int("debug_events", "retention_period");
            if period <= 0 {
                return Ok("Debug events retention is set to Forever; nothing to delete.".into());
            }
            let deleted = store::prune_debug_events(cx, &store::mysql_date(now - period))?;
            Ok(format!("Deleted {deleted} debug events."))
        }
        ACTION_SUMMARY => reports::send_summary(cx),
        other => Err(format!("Unknown action {other}.")),
    }
}

/// Run every pending task whose time has come (or all pending with `force`).
pub fn run_due<C: PluginHost>(cx: &mut C, force: bool) -> Result<Vec<TaskRun>, String> {
    ensure_scheduled(cx)?;
    let now = cx.host_now();
    let due: Vec<Task> = store::list_tasks(cx)?
        .into_iter()
        .filter(|t| {
            t.data.status == "pending" && (force || store::parse_mysql_date(&t.date) <= now)
        })
        .collect();
    let mut results = Vec::new();
    for mut task in due {
        let outcome = run_action(cx, &task.action);
        task.data.runs += 1;
        task.data.last_run = store::mysql_date(now);
        // A finished row records when it ran (history is pruned by this date).
        task.date = store::mysql_date(now);
        task.data.last_message = match &outcome {
            Ok(m) => m.clone(),
            Err(e) => e.clone(),
        };
        task.data.status = if outcome.is_ok() {
            "complete".into()
        } else {
            "failed".into()
        };
        store::update_task(cx, &task)?;
        if task.data.interval > 0 {
            let next = if task.action == ACTION_SUMMARY {
                next_monday(now)
            } else {
                now + task.data.interval
            };
            store::schedule_task(cx, &task.action, next, task.data.interval)?;
        }
        results.push((task.action.clone(), outcome));
    }
    // Keep 30 days of finished task history.
    let _ = store::prune_tasks(cx, &store::mysql_date(now - 30 * DAY));
    Ok(results)
}

/// Register the `wprs_smtp_tasks` background cron task with WPRS (`/wp-cron.php`
/// and the background scheduler loop) so scheduled maintenance never blocks
/// anonymous frontend visitors.
pub fn register_cron<C: PluginHost + 'static>(cx: &mut C) {
    wprs_sdk::register_cron_task(
        cx,
        "wprs_smtp_tasks",
        std::sync::Arc::new(|cx| {
            let _ = run_due(cx, false)?;
            Ok(())
        }),
    );
}

/// Throttled queue runner (gated to cron/CLI surfaces so frontend visitors are never blocked).
pub fn maybe_run<C: PluginHost>(cx: &mut C) {
    let surface = cx.host_request_surface();
    if !surface.cron && !surface.cli {
        return;
    }
    let now = cx.host_now();
    let next = cx.host_shared_state().get_or_init(NextCheck::default);
    let due_at = next.0.load(Ordering::Relaxed);
    if now < due_at {
        return;
    }
    if next
        .0
        .compare_exchange(
            due_at,
            now + CHECK_INTERVAL,
            Ordering::SeqCst,
            Ordering::Relaxed,
        )
        .is_err()
    {
        return;
    }
    let _ = run_due(cx, false);
}
