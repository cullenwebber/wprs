//! Suite 12: `wprs-smtp` Plugin — WP-Admin Settings & Mailer Picker (incl.
//! Cloudflare Email SVG Logo), CSRF Nonces, REST API Auth/Redaction/SSRF
//! Validation, At-Rest Secret Encryption, Test Email Delivery, Email Log
//! Resend & CSV Export, Backup Connection Failover, Debug Events, Reports &
//! `wprs wp smtp` CLI.

use std::fs;

use regex::Regex;
use rusqlite::Connection;
use serde_json::json;
use wprs_e2e::client::extract_input_value;
use wprs_e2e::harness::WprsSite;
use wprs_e2e::{E2eResult, SuiteContext, ensure};

pub async fn run(ctx: &SuiteContext) -> E2eResult<()> {
    let site = WprsSite::start().await?;
    site.wp(&["plugin", "activate", "wprs-smtp"])?;

    // 1. WP-Admin screens, mailer picker SVG logos & CSRF nonce enforcement
    ctx.check(
        "admin_screens_mailer_picker_and_nonce_enforcement",
        || async {
            // Anonymous admin page request -> redirect to login
            let anon = site
                .client()
                .get("/wp-admin/admin.php?page=wp-mail-smtp")
                .await?;
            anon.assert_status(302)?;

            let mut a = site.admin_client().await?;
            let settings_html = a
                .get("/wp-admin/admin.php?page=wp-mail-smtp")
                .await?
                .assert_status(200)?
                .text();

            for needle in [
                "data-mailer=\"mail\"",
                "data-mailer=\"cloudflare\"",
                "data-mailer=\"resend\"",
                "data-mailer=\"sendgrid\"",
                "data-mailer=\"smtp\"",
                "Cloudflare Email",
                "Backup Connection",
                "name=\"_wpnonce\"",
            ] {
                ensure!(
                    settings_html.contains(needle),
                    "settings page missing expected markup: {needle}"
                );
            }

            // Submenus and Dashboard widget render cleanly
            for path in [
                "/wp-admin/admin.php?page=wp-mail-smtp-logs",
                "/wp-admin/admin.php?page=wp-mail-smtp-reports",
                "/wp-admin/admin.php?page=wp-mail-smtp-tools",
                "/wp-admin/index.php",
            ] {
                a.get(path).await?.assert_status(200)?;
            }

            // POST without CSRF nonce -> 403
            a.post_form(
                "/wp-admin/admin.php?page=wp-mail-smtp&tab=general",
                &[
                    ("tab", "general"),
                    ("wp-mail-smtp[mail][from_name]", "Blocked"),
                ],
            )
            .await?
            .assert_status(403)?;

            // POST with valid CSRF nonce saves settings cleanly
            let nonce = extract_input_value(&settings_html, "_wpnonce")
                .ok_or("missing _wpnonce on wp-mail-smtp settings page")?;
            let saved = a
                .post_form(
                    "/wp-admin/admin.php?page=wp-mail-smtp&tab=general",
                    &[
                        ("_wpnonce", &nonce),
                        ("tab", "general"),
                        ("wp-mail-smtp[mail][from_email]", "noreply@e2e.test"),
                        ("wp-mail-smtp[mail][from_name]", "WPRS E2E Mailer"),
                        ("wp-mail-smtp[mail][from_email_force]", "1"),
                        ("wp-mail-smtp[mail][from_name_force]", "1"),
                        ("wp-mail-smtp[mail][mailer]", "mail"),
                    ],
                )
                .await?;
            saved.assert_status(302)?;
            saved.assert_header_contains("location", "message=saved")?;
            Ok(())
        },
    )
    .await?;

    // 2. REST auth, secret encryption & redaction, sendinblue alias normalization, and SSRF validation
    ctx.check("rest_auth_secret_redaction_and_ssrf_guards", || async {
        // Unauthenticated REST endpoints rejected
        let unauth_status = site
            .client()
            .get("/wp-json/wp-mail-smtp/v1/settings")
            .await?;
        unauth_status.assert_status_in(&[401, 403])?;
        let unauth_st = site.client().get("/wp-json/wp-mail-smtp/v1/status").await?;
        unauth_st.assert_status_in(&[401, 403])?;

        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;
        let hdr = [("X-WP-Nonce", rn.as_str())];

        // GET /settings lists all 13 mailers including cloudflare
        let initial = a
            .get_with_headers("/wp-json/wp-mail-smtp/v1/settings", &hdr)
            .await?
            .assert_status(200)?
            .json()?;
        let mailers = initial["mailers"]
            .as_array()
            .ok_or("missing mailers array in /settings")?;
        ensure!(
            mailers.len() >= 13
                && mailers
                    .iter()
                    .any(|m| m["slug"].as_str() == Some("cloudflare")),
            "expected >=13 mailers including cloudflare: {initial}"
        );

        // Save Cloudflare Email credentials + legacy sendinblue alias via REST
        let cf_secret = "cf-e2e-super-secret-token-987654";
        let brevo_secret = "xkeysib-e2e-super-secret-123456";
        let updated = a
            .post_json(
                "/wp-json/wp-mail-smtp/v1/settings",
                &json!({
                    "settings": {
                        "cloudflare": {
                            "account_id": "023e105f4ecef8ad9ca31a8372d0c353",
                            "api_token": cf_secret
                        },
                        "sendinblue": {
                            "api_key": brevo_secret
                        },
                        "logs": {
                            "enabled": true,
                            "log_email_content": true
                        }
                    }
                }),
                &hdr,
            )
            .await?
            .assert_status(200)?
            .json()?;

        let resp_text = updated.to_string();
        ensure!(
            !resp_text.contains(cf_secret)
                && !resp_text.contains(brevo_secret)
                && !resp_text.contains("wprs-enc"),
            "REST /settings leaked secret or ciphertext: {resp_text}"
        );
        ensure!(
            updated["settings"]["cloudflare"]["api_token_set"].as_bool() == Some(true),
            "expected cloudflare.api_token_set = true: {updated}"
        );
        ensure!(
            updated["settings"].get("sendinblue").is_none()
                && updated["settings"]["brevo"]["api_key_set"].as_bool() == Some(true),
            "expected sendinblue normalized to brevo with api_key_set = true: {updated}"
        );

        // Verify at-rest encryption in SQLite wp_options (no plaintext secrets on disk)
        let conn = Connection::open(site.db_path())
            .map_err(|e| format!("open sqlite for option check: {e}"))?;
        let raw_opt: String = conn
            .query_row(
                "SELECT option_value FROM wp_options WHERE option_name = 'wp_mail_smtp'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("read wp_mail_smtp option: {e}"))?;
        ensure!(
            !raw_opt.contains(cf_secret) && !raw_opt.contains(brevo_secret),
            "wp_mail_smtp stored plaintext secrets in wp_options!"
        );
        ensure!(
            raw_opt.contains("wprs-enc:v1:"),
            "expected AES-256-GCM ciphertext marker in wp_mail_smtp option"
        );

        // SSRF / path-injection validation rejects invalid SES region, Mailgun domain & Cloudflare account ID
        for bad_payload in [
            json!({"settings": {"amazonses": {"region": "@127.0.0.1:8080/probe#"}}}),
            json!({"settings": {"mailgun": {"domain": "mg.example.com/../../v4"}}}),
            json!({"settings": {"mailgun": {"domain": "127.0.0.1"}}}),
            json!({"settings": {"cloudflare": {"account_id": "../../evil"}}}),
        ] {
            a.post_json("/wp-json/wp-mail-smtp/v1/settings", &bad_payload, &hdr)
                .await?
                .assert_status(400)?;
        }
        Ok(())
    })
    .await?;

    // 3. Test email delivery through server transport, Email Log, Resend, Reports & CSV export
    ctx.check("test_email_delivery_logs_resend_and_exports", || async {
        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;
        let hdr = [("X-WP-Nonce", rn.as_str())];

        // Send HTML test email via REST
        let sent = a
            .post_json(
                "/wp-json/wp-mail-smtp/v1/test-email",
                &json!({"to": "recipient@e2e.test", "html": true}),
                &hdr,
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            sent["success"].as_bool() == Some(true)
                && sent["report"]["sent"].as_bool() == Some(true),
            "test-email failed: {sent}"
        );

        // Verify forced From header and recipient landed in mail.jsonl
        let mail_log = fs::read_to_string(site.mail_log_path())
            .map_err(|e| format!("read mail.jsonl: {e}"))?;
        ensure!(
            mail_log.contains("recipient@e2e.test") && mail_log.contains("noreply@e2e.test"),
            "mail.jsonl missing expected test email or forced From: {mail_log}"
        );

        // Verify Email Log REST listing & single-entry read
        let logs = a
            .get_with_headers("/wp-json/wp-mail-smtp/v1/logs", &hdr)
            .await?
            .assert_status(200)?
            .json()?;
        let items = logs["items"]
            .as_array()
            .ok_or("missing items in /logs")?;
        ensure!(!items.is_empty(), "expected at least 1 logged email");
        let first_id = items[0]["id"].as_i64().ok_or("missing log entry id")?;
        ensure!(
            items[0]["status"].as_i64() == Some(1)
                && items[0]["status_label"].as_str() == Some("Sent")
                && items[0]["mailer"].as_str() == Some("mail"),
            "unexpected log entry: {}",
            items[0]
        );

        // Resend logged email to a second recipient
        let resent = a
            .post_json(
                &format!("/wp-json/wp-mail-smtp/v1/logs/{first_id}/resend"),
                &json!({"to": ["second@e2e.test"]}),
                &hdr,
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            resent["success"].as_bool() == Some(true)
                && resent["report"]["sent"].as_bool() == Some(true),
            "resend failed: {resent}"
        );

        let mail_log_after = fs::read_to_string(site.mail_log_path())
            .map_err(|e| format!("read mail.jsonl after resend: {e}"))?;
        ensure!(
            mail_log_after.contains("second@e2e.test"),
            "mail.jsonl missing resent recipient"
        );

        // Reports and Status reflect >= 2 sent emails
        let status = a
            .get_with_headers("/wp-json/wp-mail-smtp/v1/status", &hdr)
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            status["last_7_days"]["sent"].as_i64().unwrap_or(0) >= 2,
            "expected >= 2 sent in status: {status}"
        );
        let reports = a
            .get_with_headers("/wp-json/wp-mail-smtp/v1/reports?days=7", &hdr)
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            reports["totals"]["sent"].as_i64().unwrap_or(0) >= 2,
            "expected >= 2 totals.sent in reports: {reports}"
        );

        // Email Log CSV export: un-nonced rejected (403), valid-nonced link returns CSV
        a.get("/wp-admin/admin.php?page=wp-mail-smtp-logs&action=export&format=csv")
            .await?
            .assert_status(403)?;

        let logs_html = a
            .get("/wp-admin/admin.php?page=wp-mail-smtp-logs")
            .await?
            .assert_status(200)?
            .text();
        let export_re = Regex::new(
            r#"admin\.php\?page=wp-mail-smtp-logs&amp;action=export&amp;format=csv&amp;_wpnonce=([A-Za-z0-9_-]+)"#,
        )
        .expect("export nonce regex");
        let export_nonce = export_re
            .captures(&logs_html)
            .map(|c| c[1].to_string())
            .ok_or("could not find CSV export nonce link on Email Log page")?;
        let csv_resp = a
            .get(&format!(
                "/wp-admin/admin.php?page=wp-mail-smtp-logs&action=export&format=csv&_wpnonce={export_nonce}"
            ))
            .await?;
        csv_resp
            .assert_status(200)?
            .assert_header_contains("content-type", "text/csv")?
            .assert_contains("recipient@e2e.test")?
            .assert_contains("second@e2e.test")?;
        Ok(())
    })
    .await?;

    // 4. Backup Connection failover & Debug Events recording
    ctx.check("backup_connection_failover_and_debug_events", || async {
        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;
        let hdr = [("X-WP-Nonce", rn.as_str())];

        // Primary = unconfigured mailgun (missing API key & domain), Backup = mail
        a.post_json(
            "/wp-json/wp-mail-smtp/v1/settings",
            &json!({
                "settings": {
                    "mail": { "mailer": "mailgun" },
                    "backup_connection": { "mailer": "mail" }
                }
            }),
            &hdr,
        )
        .await?
        .assert_status(200)?;

        // Test email fails on primary Mailgun, automatically fails over to Backup Connection (mail)
        let res = a
            .post_json(
                "/wp-json/wp-mail-smtp/v1/test-email",
                &json!({"to": "failover@e2e.test", "html": false}),
                &hdr,
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            res["success"].as_bool() == Some(true) && res["report"]["sent"].as_bool() == Some(true),
            "expected backup failover to succeed: {res}"
        );

        let mail_log = fs::read_to_string(site.mail_log_path())
            .map_err(|e| format!("read mail.jsonl after failover: {e}"))?;
        ensure!(
            mail_log.contains("failover@e2e.test"),
            "mail.jsonl missing failover delivery"
        );

        // Primary failure recorded in Debug Events
        let events = a
            .get_with_headers("/wp-json/wp-mail-smtp/v1/debug-events", &hdr)
            .await?
            .assert_status(200)?
            .json()?;
        let ev_items = events["items"]
            .as_array()
            .ok_or("missing items in /debug-events")?;
        ensure!(
            !ev_items.is_empty(),
            "expected primary failure recorded in debug-events: {events}"
        );

        // Restore primary mailer back to `mail` for CLI tests
        a.post_json(
            "/wp-json/wp-mail-smtp/v1/settings",
            &json!({"settings": {"mail": {"mailer": "mail"}, "backup_connection": {"mailer": ""}}}),
            &hdr,
        )
        .await?
        .assert_status(200)?;
        Ok(())
    })
    .await?;

    // 5. WP-CLI `wprs wp smtp` commands
    ctx.check("wp_cli_smtp_commands", || async {
        let status_out = site.wp(&["smtp", "status", "--format=json"])?;
        let status_json: serde_json::Value = serde_json::from_str(status_out.trim())
            .map_err(|e| format!("invalid json from `wp smtp status`: {e}\n{status_out}"))?;
        ensure!(
            status_json["mailer"].as_str() == Some("mail"),
            "unexpected CLI smtp status: {status_json}"
        );

        let test_out = site.wp(&["smtp", "test", "--to=cli-test@e2e.test", "--plain"])?;
        ensure!(
            test_out.to_ascii_lowercase().contains("sent")
                || test_out.to_ascii_lowercase().contains("success"),
            "unexpected CLI smtp test output: {test_out}"
        );

        let logs_out = site.wp(&["smtp", "logs", "list", "--format=json"])?;
        ensure!(
            logs_out.contains("cli-test@e2e.test"),
            "CLI logs list missing cli-test@e2e.test: {logs_out}"
        );

        let tasks_out = site.wp(&["smtp", "tasks", "list"])?;
        ensure!(
            tasks_out.contains("wprs_smtp") || tasks_out.contains("retention"),
            "unexpected CLI tasks list output: {tasks_out}"
        );
        Ok(())
    })
    .await?;

    Ok(())
}
