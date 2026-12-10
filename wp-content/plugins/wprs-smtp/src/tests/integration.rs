//! End-to-end `wp_mail()` through the plugin: logging, From overrides,
//! failover, routing, controls, resend, debug events, tasks and reports.

use super::TestCtx;
use crate::store::{self, LogFilter};
use crate::{WprsSmtpPlugin, delivery, reports, settings, tasks};
use serde_json::json;
use std::sync::atomic::Ordering;
use wprs_sdk::{HostHttpResponse, Plugin};

fn logs(cx: &mut TestCtx) -> Vec<store::LogEntry> {
    store::list_logs(
        cx,
        &LogFilter {
            per_page: 100,
            ..Default::default()
        },
    )
    .unwrap()
    .0
}

#[test]
fn activation_creates_tables_seeds_from_and_schedules_tasks() {
    let mut cx = TestCtx::loaded();
    let s = settings::load(&mut cx);
    assert_eq!(s.str("mail", "from_email"), "admin@example.com");
    assert_eq!(s.str("mail", "from_name"), "Test Blog");
    let rows = cx
        .db
        .query_rows(
            &mut cx.conn,
            "SELECT COUNT(*) AS cnt FROM wp_wpmailsmtp_emails_log",
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    let actions: Vec<String> = store::list_tasks(&mut cx)
        .unwrap()
        .into_iter()
        .map(|t| t.action)
        .collect();
    for a in [
        tasks::ACTION_LOG_RETENTION,
        tasks::ACTION_DEBUG_RETENTION,
        tasks::ACTION_SUMMARY,
    ] {
        assert!(actions.contains(&a.to_owned()), "{a} scheduled");
    }
}

#[test]
fn default_mailer_delivers_through_server_transport_and_logs() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| s.set("logs", "log_email_content", json!(true)));
    assert!(cx.send(
        "jo@example.net",
        "Welcome",
        "Hello Jo",
        &["Cc: cc@example.net"]
    ));
    let lines = cx.mail_log();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("jo@example.net"));
    let entries = logs(&mut cx);
    assert_eq!(entries.len(), 1);
    let e = &entries[0];
    assert_eq!(e.status, store::STATUS_SENT);
    assert_eq!(e.mailer, "mail");
    assert_eq!(e.subject, "Welcome");
    assert_eq!(e.people.to, vec!["jo@example.net".to_owned()]);
    assert_eq!(e.people.cc, vec!["cc@example.net".to_owned()]);
    assert_eq!(e.content_plain, "Hello Jo");
    assert!(e.headers.iter().any(|(n, _)| n == "Subject"));
    assert_eq!(e.initiator_name, "WPRS Core");
    assert_eq!(e.date_sent, store::mysql_date(cx.now));
}

#[test]
fn content_is_not_logged_unless_enabled_and_log_can_be_disabled() {
    let mut cx = TestCtx::loaded();
    assert!(cx.send("a@example.net", "No content", "secret body", &[]));
    let e = &logs(&mut cx)[0];
    assert!(e.content_plain.is_empty() && e.content_html.is_empty());
    cx.configure(|s| s.set("logs", "enabled", json!(false)));
    assert!(cx.send("a@example.net", "Not logged", "x", &[]));
    assert_eq!(logs(&mut cx).len(), 1);
}

#[test]
fn force_from_email_and_name_override_wp_mail_from() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| {
        s.set("mail", "from_email", json!("noreply@brand.test"));
        s.set("mail", "from_name", json!("Brand"));
    });
    // Default WordPress From is replaced even without Force.
    assert!(cx.send("a@example.net", "One", "x", &[]));
    assert_eq!(logs(&mut cx)[0].people.from, "Brand <noreply@brand.test>");
    // A plugin-supplied From is kept without Force…
    assert!(cx.send(
        "a@example.net",
        "Two",
        "x",
        &["From: Shop <shop@other.test>"]
    ));
    assert_eq!(logs(&mut cx)[0].people.from, "Shop <shop@other.test>");
    // …and overridden with Force.
    cx.configure(|s| {
        s.set("mail", "from_email_force", json!(true));
        s.set("mail", "from_name_force", json!(true));
    });
    assert!(cx.send(
        "a@example.net",
        "Three",
        "x",
        &["From: Shop <shop@other.test>"]
    ));
    assert_eq!(logs(&mut cx)[0].people.from, "Brand <noreply@brand.test>");
    let raw = cx.mail_log().pop().unwrap();
    assert!(raw.contains("From: Brand <noreply@brand.test>"));
}

#[test]
fn api_mailer_sends_via_http_and_records_message_id() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| {
        s.set("mail", "mailer", json!("sendgrid"));
        s.set("sendgrid", "api_key", json!("SG.live-key"));
    });
    cx.reply_with(202, "", &[("X-Message-Id", "sg-msg-1")]);
    assert!(cx.send(
        "jo@example.net",
        "API mail",
        "<b>hi</b>",
        &["Content-Type: text/html"]
    ));
    assert_eq!(cx.http_log.len(), 1);
    let req = &cx.http_log[0];
    assert_eq!(req.url, "https://api.sendgrid.com/v3/mail/send");
    assert!(
        req.headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer SG.live-key")
    );
    let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["content"][0]["type"], "text/html");
    assert!(cx.mail_log().is_empty(), "server transport not used");
    let e = &logs(&mut cx)[0];
    assert_eq!(e.mailer, "sendgrid");
    assert_eq!(e.message_id, "sg-msg-1");
}

#[test]
fn backup_connection_takes_over_when_primary_fails() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| {
        s.set("mail", "mailer", json!("postmark"));
        s.set("postmark", "api_key", json!("pm"));
        s.set("backup_connection", "mailer", json!("mail"));
    });
    cx.reply_with(500, r#"{"ErrorCode":500,"Message":"Server down"}"#, &[]);
    assert!(cx.send("jo@example.net", "Failover", "x", &[]));
    assert_eq!(cx.http_log.len(), 1);
    assert_eq!(cx.mail_log().len(), 1, "delivered by the backup");
    let report = delivery::take_last_report();
    // The report was consumed by nothing else; it describes both attempts.
    if let Some(report) = report {
        assert_eq!(report.attempts.len(), 2);
        assert!(!report.attempts[0].ok && report.attempts[1].ok);
    }
    let e = &logs(&mut cx)[0];
    assert_eq!(e.status, store::STATUS_SENT);
    assert_eq!(e.mailer, "mail");
    let (events, total) =
        store::list_debug_events(&mut cx, Some(store::EVENT_ERROR), "", 1, 10).unwrap();
    assert_eq!(total, 1);
    assert!(events[0].content.contains("Server down"));
    assert_eq!(cx.failed_mail.load(Ordering::SeqCst), 0);
}

#[test]
fn total_failure_returns_false_fires_wp_mail_failed_and_logs_error() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| {
        s.set("mail", "mailer", json!("resend"));
        s.set("resend", "api_key", json!("re"));
        s.set("backup_connection", "mailer", json!("brevo"));
        s.set("brevo", "api_key", json!("br"));
    });
    cx.reply_with(401, r#"{"message":"API key is invalid"}"#, &[]);
    assert!(!cx.send("jo@example.net", "Doomed", "x", &[]));
    assert_eq!(cx.http_log.len(), 2);
    assert_eq!(cx.failed_mail.load(Ordering::SeqCst), 1);
    let e = &logs(&mut cx)[0];
    assert_eq!(e.status, store::STATUS_FAILED);
    assert!(e.error_text.contains("API key is invalid"));
    let (_, total) =
        store::list_debug_events(&mut cx, Some(store::EVENT_ERROR), "", 1, 10).unwrap();
    assert_eq!(total, 2);
}

#[test]
fn unconfigured_mailer_fails_with_clear_error() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| s.set("mail", "mailer", json!("mailgun")));
    assert!(!cx.send("jo@example.net", "x", "x", &[]));
    assert!(cx.http_log.is_empty());
    assert!(
        logs(&mut cx)[0]
            .error_text
            .contains("API Key is not configured")
    );
}

#[test]
fn do_not_send_suppresses_everything_except_test_emails() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| {
        s.set("general", "do_not_send", json!(true));
        s.set("debug_events", "email_debug", json!(true));
    });
    assert!(!cx.send("jo@example.net", "Blocked", "x", &[]));
    assert!(cx.mail_log().is_empty());
    assert!(logs(&mut cx).is_empty());
    assert_eq!(cx.failed_mail.load(Ordering::SeqCst), 0, "not a failure");
    let (events, _) =
        store::list_debug_events(&mut cx, Some(store::EVENT_DEBUG), "", 1, 10).unwrap();
    assert!(events[0].content.contains("Do Not Send"));
    let result = delivery::send_test_email(&mut cx, "jo@example.net", false);
    assert!(result.sent, "{}", result.diagnostics());
    assert_eq!(cx.mail_log().len(), 1);
}

#[test]
fn email_controls_block_selected_core_notifications() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| s.set("control", "dis_new_user_created_to_admin", json!(true)));
    assert!(!cx.send(
        "admin@example.com",
        "[Test Blog] New User Registration",
        "x",
        &[]
    ));
    assert!(cx.send("new@example.com", "[Test Blog] Login Details", "x", &[]));
    assert_eq!(cx.mail_log().len(), 1);
}

#[test]
fn smart_routing_sends_matching_mail_with_the_routed_mailer() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| {
        s.set("smart_routing", "enabled", json!(true));
        s.set("sparkpost", "api_key", json!("sp"));
        s.set(
            "smart_routing",
            "routes",
            json!([{ "enabled": true, "mailer": "sparkpost",
                     "groups": [[{ "property": "subject", "operator": "contains", "value": "invoice" }]] }]),
        );
    });
    cx.reply_with(200, r#"{"results":{"id":"sp-1"}}"#, &[]);
    assert!(cx.send("jo@example.net", "Your invoice #1", "x", &[]));
    assert!(cx.send("jo@example.net", "Newsletter", "x", &[]));
    assert_eq!(cx.http_log.len(), 1);
    assert!(cx.http_log[0].url.contains("sparkpost"));
    let entries = logs(&mut cx);
    assert_eq!(entries[1].mailer, "sparkpost");
    assert_eq!(entries[1].message_id, "sp-1");
    assert_eq!(entries[0].mailer, "mail");
}

#[test]
fn resend_creates_a_child_log_entry_and_requires_content() {
    let mut cx = TestCtx::loaded();
    assert!(cx.send("jo@example.net", "No content", "x", &[]));
    let first = logs(&mut cx)[0].id;
    assert!(delivery::resend(&mut cx, first, None).is_err());

    cx.configure(|s| s.set("logs", "log_email_content", json!(true)));
    assert!(cx.send(
        "jo@example.net",
        "With content",
        "<p>Hi</p>",
        &["Content-Type: text/html", "Reply-To: help@example.com"]
    ));
    let original = logs(&mut cx)[0].clone();
    let report =
        delivery::resend(&mut cx, original.id, Some(vec!["new@example.net".into()])).unwrap();
    assert!(report.sent);
    let child = logs(&mut cx)[0].clone();
    assert_eq!(child.parent_id, original.id);
    assert_eq!(child.people.to, vec!["new@example.net".to_owned()]);
    assert_eq!(child.content_html, "<p>Hi</p>");
    assert_eq!(child.people.reply_to, vec!["help@example.com".to_owned()]);
    assert_eq!(child.initiator_file, "Resend");
    assert!(delivery::resend(&mut cx, 99_999, None).is_err());
}

#[test]
fn email_debug_records_successful_delivery_details() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| s.set("debug_events", "email_debug", json!(true)));
    assert!(cx.send("jo@example.net", "Debugged", "x", &[]));
    let (events, total) = store::list_debug_events(&mut cx, None, "", 1, 10).unwrap();
    assert_eq!(total, 1);
    assert_eq!(events[0].event_type, store::EVENT_DEBUG);
    assert!(events[0].content.contains("server [mail] transport"));
    let (found, _) = store::list_debug_events(&mut cx, None, "transport", 1, 10).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(store::clear_debug_events(&mut cx).unwrap(), 1);
}

#[test]
fn log_filters_search_status_mailer_and_dates() {
    let mut cx = TestCtx::loaded();
    assert!(cx.send("alpha@example.net", "Alpha report", "x", &[]));
    cx.configure(|s| s.set("mail", "mailer", json!("resend")));
    assert!(!cx.send("beta@example.net", "Beta failure", "x", &[]));
    let f = |search: &str, status: Option<i64>, mailer: Option<&str>| LogFilter {
        search: search.into(),
        status,
        mailer: mailer.map(str::to_owned),
        per_page: 10,
        ..Default::default()
    };
    assert_eq!(
        store::list_logs(&mut cx, &f("alpha", None, None))
            .unwrap()
            .1,
        1
    );
    assert_eq!(
        store::list_logs(&mut cx, &f("", Some(store::STATUS_FAILED), None))
            .unwrap()
            .1,
        1
    );
    assert_eq!(
        store::list_logs(&mut cx, &f("", None, Some("resend")))
            .unwrap()
            .1,
        1
    );
    assert_eq!(
        store::list_logs(&mut cx, &f("o'brien\"; DROP TABLE", None, None))
            .unwrap()
            .1,
        0
    );
    let today = store::mysql_date(cx.now)[..10].to_owned();
    let mut dated = f("", None, None);
    dated.date_from = Some(today.clone());
    dated.date_to = Some(today);
    assert_eq!(store::list_logs(&mut cx, &dated).unwrap().1, 2);
    dated.date_from = Some("2030-01-01".into());
    dated.date_to = None;
    assert_eq!(store::list_logs(&mut cx, &dated).unwrap().1, 0);
    let ids: Vec<i64> = logs(&mut cx).iter().map(|e| e.id).collect();
    assert_eq!(store::delete_logs(&mut cx, &ids[..1]).unwrap(), 1);
    assert_eq!(logs(&mut cx).len(), 1);
}

#[test]
fn retention_task_prunes_old_logs_and_reschedules() {
    let mut cx = TestCtx::loaded();
    assert!(cx.send("old@example.net", "Old", "x", &[]));
    cx.now += 40 * 86_400;
    assert!(cx.send("new@example.net", "New", "x", &[]));
    cx.configure(|s| s.set("logs", "retention_period", json!(604_800)));
    let msg = tasks::run_action(&mut cx, tasks::ACTION_LOG_RETENTION).unwrap();
    assert!(msg.contains("Deleted 1"));
    let remaining = logs(&mut cx);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].subject, "New");

    // run_due executes due tasks, marks them complete and reschedules.
    let results = tasks::run_due(&mut cx, false).unwrap();
    assert!(
        results
            .iter()
            .any(|(a, _)| a == tasks::ACTION_LOG_RETENTION)
    );
    let all = store::list_tasks(&mut cx).unwrap();
    assert!(
        all.iter()
            .any(|t| t.action == tasks::ACTION_LOG_RETENTION && t.data.status == "complete")
    );
    assert!(
        all.iter()
            .any(|t| t.action == tasks::ACTION_LOG_RETENTION && t.data.status == "pending")
    );
}

#[test]
fn weekly_summary_is_sent_to_the_admin_unless_disabled() {
    let mut cx = TestCtx::loaded();
    assert!(cx.send("jo@example.net", "Receipt", "x", &[]));
    let msg = tasks::run_action(&mut cx, tasks::ACTION_SUMMARY).unwrap();
    assert!(msg.contains("admin@example.com"));
    let last = cx.mail_log().pop().unwrap();
    assert!(last.contains("Weekly Email Summary"));
    assert!(last.contains("admin@example.com"));
    cx.configure(|s| s.set("general", "summary_report_email_disabled", json!(true)));
    let before = cx.mail_log().len();
    assert!(
        tasks::run_action(&mut cx, tasks::ACTION_SUMMARY)
            .unwrap()
            .contains("disabled")
    );
    assert_eq!(cx.mail_log().len(), before);
}

#[test]
fn reports_aggregate_by_period_subject_and_mailer() {
    let mut cx = TestCtx::loaded();
    assert!(cx.send("a@example.net", "Receipt", "x", &[]));
    assert!(cx.send("b@example.net", "Receipt", "x", &[]));
    cx.now -= 2 * 86_400;
    cx.configure(|s| s.set("mail", "mailer", json!("resend")));
    assert!(!cx.send("c@example.net", "Alert", "x", &[]));
    cx.now += 2 * 86_400;
    let r = reports::build(&mut cx, 7, "day").unwrap();
    assert_eq!(r.totals.total, 3);
    assert_eq!(r.totals.sent, 2);
    assert_eq!(r.totals.failed, 1);
    assert_eq!(r.series.len(), 7);
    assert_eq!(r.series.iter().map(|(_, c)| c.total).sum::<u64>(), 3);
    assert_eq!(r.by_subject[0].0, "Receipt");
    assert_eq!(r.by_subject[0].1.total, 2);
    assert!(
        r.by_mailer
            .iter()
            .any(|(m, c)| m == "Resend" && c.failed == 1)
    );
    let weekly = reports::build(&mut cx, 30, "week").unwrap();
    assert!(weekly.series.len() >= 5);
    assert!((r.totals.rate() - 66.666).abs() < 0.1);
    assert_eq!(reports::recent_counts(&mut cx, 7).sent, 2);
}

#[test]
fn oauth_mailer_refreshes_token_then_sends() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| {
        s.set("mail", "mailer", json!("outlook"));
        s.set("outlook", "client_id", json!("cid"));
        s.set("outlook", "client_secret", json!("cs"));
        s.set("outlook", "refresh_token", json!("rt"));
    });
    cx.http_reply = Box::new(|req| {
        Ok(if req.url.contains("/token") {
            HostHttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"access_token":"ms-at","expires_in":3600}"#.to_vec(),
            }
        } else {
            HostHttpResponse {
                status: 202,
                headers: vec![("request-id".into(), "graph-1".into())],
                body: Vec::new(),
            }
        })
    });
    assert!(cx.send("jo@example.net", "Graph", "x", &[]));
    assert_eq!(cx.http_log.len(), 2);
    assert!(
        cx.http_log[1]
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer ms-at")
    );
    assert_eq!(logs(&mut cx)[0].message_id, "graph-1");
}

#[test]
fn uninstall_removes_data_only_when_requested() {
    let mut cx = TestCtx::loaded();
    WprsSmtpPlugin.uninstall(&mut cx);
    assert!(cx.options.contains_key(b"wp_mail_smtp".as_slice()));
    cx.configure(|s| s.set("general", "uninstall", json!(true)));
    WprsSmtpPlugin.uninstall(&mut cx);
    assert!(!cx.options.contains_key(b"wp_mail_smtp".as_slice()));
    assert!(
        cx.db
            .query_rows(
                &mut cx.conn,
                "SELECT COUNT(*) AS cnt FROM wp_wpmailsmtp_emails_log"
            )
            .is_err()
    );
}

#[test]
fn settings_and_tables_survive_a_new_request() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| {
        s.set("mail", "mailer", json!("sendlayer"));
        s.set("sendlayer", "api_key", json!("sl-key"));
        s.set("mail", "from_email", json!("noreply@brand.test"));
    });
    assert!(!cx.send("jo@example.net", "Before", "x", &[]));
    cx.reload();
    cx.reply_with(200, r#"{"MessageID":"sl-1"}"#, &[]);
    assert!(cx.send("jo@example.net", "After reload", "x", &[]));
    let req = cx.http_log.last().unwrap();
    assert_eq!(req.url, "https://console.sendlayer.com/api/v1/email");
    let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["From"]["email"], "noreply@brand.test");
    let entries = logs(&mut cx);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].message_id, "sl-1");
    assert_eq!(entries[1].status, store::STATUS_FAILED);
}

#[test]
fn cloudflare_mailer_delivers_and_validates_account_id() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| {
        s.set("mail", "mailer", json!("cloudflare"));
        s.set("cloudflare", "account_id", json!("../../evil"));
        s.set("cloudflare", "api_token", json!("cf-secret-token"));
    });
    assert!(!cx.send("jo@example.net", "Blocked", "hi", &[]));
    assert!(
        cx.http_log.is_empty(),
        "invalid account_id must not issue HTTP"
    );
    assert!(
        logs(&mut cx)[0]
            .error_text
            .contains("Account ID contains invalid characters")
    );

    cx.configure(|s| {
        s.set(
            "cloudflare",
            "account_id",
            json!("023e105f4ecef8ad9ca31a8372d0c353"),
        );
    });
    cx.reply_with(
        200,
        r#"{"success":true,"errors":[],"messages":[],"result":{"message_id":"<cf-msg-1@example.com>","delivered":["jo@example.net"],"permanent_bounces":[],"queued":[]}}"#,
        &[],
    );
    assert!(cx.send(
        "jo@example.net",
        "Cloudflare hello",
        "<p>Hello from Cloudflare</p>",
        &["Content-Type: text/html"]
    ));
    assert_eq!(cx.http_log.len(), 1);
    let req = &cx.http_log[0];
    assert_eq!(
        req.url,
        "https://api.cloudflare.com/client/v4/accounts/023e105f4ecef8ad9ca31a8372d0c353/email/sending/send"
    );
    assert!(
        req.headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer cf-secret-token")
    );
    let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["html"], "<p>Hello from Cloudflare</p>");
    assert_eq!(body["to"], json!(["jo@example.net"]));
    let latest = &logs(&mut cx)[0];
    assert_eq!(latest.mailer, "cloudflare");
    assert_eq!(latest.status, store::STATUS_SENT);
    assert_eq!(latest.message_id, "<cf-msg-1@example.com>");
}

#[test]
fn load_keeps_hooks_overlay_empty_and_respects_user_from_filters() {
    use wprs_hooks::HookContext;
    use wprs_php::Value;

    let mut cx = TestCtx::loaded();
    // Loading wprs-smtp must not register dynamic wp_mail_from / wp_mail_from_name
    // callbacks on every request (keeps Hooks::overlay bloom fast-path intact).
    assert!(!cx.hooks().observes_filter("wp_mail_from"));
    assert!(!cx.hooks().observes_filter("wp_mail_from_name"));

    cx.configure(|s| {
        s.set("mail", "from_email", json!("smtp@brand.test"));
        s.set("mail", "from_name", json!("SMTP Brand"));
    });

    // A user-registered wp_mail_from/wp_mail_from_name filter is respected when Force is off.
    wprs_sdk::hooks::add_filter_dynamic(&mut cx, "wp_mail_from", 10, 1, |_, _| {
        Value::String(b"custom@plugin.test".to_vec())
    });
    wprs_sdk::hooks::add_filter_dynamic(&mut cx, "wp_mail_from_name", 10, 1, |_, _| {
        Value::String(b"Plugin Filter".to_vec())
    });
    assert!(cx.send("a@example.net", "Filtered", "body", &[]));
    assert_eq!(
        logs(&mut cx)[0].people.from,
        "Plugin Filter <custom@plugin.test>"
    );

    // When Force is on, SMTP settings override even user-registered filters in both logs and MIME.
    cx.configure(|s| {
        s.set("mail", "from_email_force", json!(true));
        s.set("mail", "from_name_force", json!(true));
    });
    assert!(cx.send("a@example.net", "Forced", "body", &[]));
    assert_eq!(logs(&mut cx)[0].people.from, "SMTP Brand <smtp@brand.test>");
    let raw = cx.mail_log().pop().unwrap();
    assert!(raw.contains("From: SMTP Brand <smtp@brand.test>"));
}

#[test]
fn frontend_load_never_runs_tasks_while_cron_surface_registers_task() {
    use wprs_sdk::{ExtensionContext, RequestSurface};

    let mut cx = TestCtx::loaded();
    // Advance clock well past all scheduled tasks (retention + weekly summary).
    cx.now += 14 * 86_400;
    cx.surface = RequestSurface::from_http("/", "");
    cx.reload();
    assert!(
        cx.extensions_ref().cron_tasks.is_empty(),
        "frontend request must not register or run cron maintenance"
    );
    assert!(
        cx.mail_log().is_empty(),
        "frontend GET must never synchronously send the weekly summary email"
    );
    assert!(
        store::list_tasks(&mut cx)
            .unwrap()
            .iter()
            .all(|t| t.data.status == "pending"),
        "all tasks remain pending until cron runs"
    );

    // On /wp-cron.php surface, the cron task is registered and executes due tasks.
    cx.surface = RequestSurface::from_http("/wp-cron.php", "");
    cx.reload();
    let cron = cx
        .extensions_ref()
        .cron_tasks
        .iter()
        .find(|t| t.name == "wprs_smtp_tasks")
        .cloned()
        .expect("wprs_smtp_tasks registered on cron surface");
    (cron.handler)(&mut cx).expect("cron task succeeds");
    assert!(
        store::list_tasks(&mut cx)
            .unwrap()
            .iter()
            .any(|t| t.data.status == "complete"),
        "cron task executed due tasks"
    );
}
