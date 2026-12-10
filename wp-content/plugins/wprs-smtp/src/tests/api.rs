//! REST routes and WP-CLI commands.

use super::TestCtx;
use crate::settings;
use serde_json::{Value as Json, json};
use wprs_sdk::{CliArgs, CliOutcome, ExtensionContext, RestRouteRequest, RestRouteResponse};

fn rest(
    cx: &mut TestCtx,
    method: &str,
    path: &str,
    body: Option<Json>,
    query: &[(&str, &str)],
) -> RestRouteResponse {
    let full = format!("/wp-mail-smtp/v1{path}");
    let (reg, url_params) = cx
        .extensions_ref()
        .find_rest_pattern_route(&full)
        .unwrap_or_else(|| panic!("route {full} registered"));
    assert_eq!(reg.capability.as_deref(), Some("manage_options"));
    assert!(
        reg.methods.iter().any(|m| m == method),
        "{method} allowed on {full}"
    );
    let req = RestRouteRequest {
        method: method.into(),
        route: full,
        url_params,
        query: super::form(query),
        body: body
            .map(|b| serde_json::to_vec(&b).unwrap())
            .unwrap_or_default(),
        content_type: Some("application/json".into()),
    };
    (reg.handler)(cx, &req)
}

fn cli(cx: &mut TestCtx, argv: &[&str]) -> CliOutcome {
    let cmd = cx
        .extensions_ref()
        .find_structured_cli_command("smtp")
        .expect("smtp command");
    let args = CliArgs::parse(&argv.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    (cmd.handler)(cx, &args)
}

#[test]
fn rest_settings_get_is_redacted_and_post_updates() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| s.set("sendgrid", "api_key", json!("SG.rest-secret")));
    let r = rest(&mut cx, "GET", "/settings", None, &[]);
    assert_eq!(r.status, 200);
    let text = r.data.to_string();
    assert!(!text.contains("SG.rest-secret") && !text.contains("wprs-enc"));
    assert_eq!(r.data["settings"]["sendgrid"]["api_key_set"], true);
    assert!(r.data["mailers"].as_array().unwrap().len() >= 12);

    let r = rest(
        &mut cx,
        "POST",
        "/settings",
        Some(json!({ "settings": {
            "mail": { "mailer": "mailgun", "from_name": "REST" },
            "mailgun": { "api_key": "mg-key", "domain": "mg.test", "region": "EU" },
            "sendgrid": { "api_key": "" }
        }})),
        &[],
    );
    assert_eq!(r.status, 200);
    assert_eq!(r.data["settings"]["mail"]["mailer"], "mailgun");
    let s = settings::load(&mut cx);
    assert_eq!(s.str("mail", "from_name"), "REST");
    assert_eq!(
        settings::secret(&mut cx, &s, "mailgun", "api_key"),
        "mg-key"
    );
    assert_eq!(
        settings::secret(&mut cx, &s, "sendgrid", "api_key"),
        "SG.rest-secret"
    );
    let bad = rest(&mut cx, "POST", "/settings", Some(json!("nope")), &[]);
    assert_eq!(bad.status, 400);
}

#[test]
fn rest_settings_normalizes_sendinblue_alias_and_rejects_ssrf_endpoints() {
    let mut cx = TestCtx::loaded();
    // Legacy sendinblue group must be normalized to brevo, encrypted at rest, and redacted.
    let r = rest(
        &mut cx,
        "POST",
        "/settings",
        Some(json!({ "settings": {
            "sendinblue": { "api_key": "xkeysib-rest-secret" }
        }})),
        &[],
    );
    assert_eq!(r.status, 200);
    let resp_str = r.data.to_string();
    assert!(!resp_str.contains("xkeysib-rest-secret"));
    assert!(!resp_str.contains("wprs-enc"));
    assert!(r.data["settings"].get("sendinblue").is_none());
    assert_eq!(r.data["settings"]["brevo"]["api_key_set"], true);
    let raw_opt = format!("{:?}", cx.options.get(b"wp_mail_smtp".as_slice()));
    assert!(!raw_opt.contains("xkeysib-rest-secret"));
    let loaded = settings::load(&mut cx);
    assert_eq!(
        settings::secret(&mut cx, &loaded, "brevo", "api_key"),
        "xkeysib-rest-secret"
    );

    // Invalid amazonses.region, mailgun.domain, and cloudflare.account_id must be rejected with 400.
    let bad_ses = rest(
        &mut cx,
        "POST",
        "/settings",
        Some(json!({ "settings": { "amazonses": { "region": "@127.0.0.1:8080/probe#" } } })),
        &[],
    );
    assert_eq!(bad_ses.status, 400);

    let bad_mg = rest(
        &mut cx,
        "POST",
        "/settings",
        Some(json!({ "settings": { "mailgun": { "domain": "mg.example.com/../../v4" } } })),
        &[],
    );
    assert_eq!(bad_mg.status, 400);

    let bad_mg_ip = rest(
        &mut cx,
        "POST",
        "/settings",
        Some(json!({ "settings": { "mailgun": { "domain": "127.0.0.1" } } })),
        &[],
    );
    assert_eq!(bad_mg_ip.status, 400);

    let bad_cf = rest(
        &mut cx,
        "POST",
        "/settings",
        Some(json!({ "settings": { "cloudflare": { "account_id": "../../evil" } } })),
        &[],
    );
    assert_eq!(bad_cf.status, 400);

    // JSON import must also reject invalid endpoints and normalize sendinblue.
    assert!(
        crate::admin::tools_page::import_settings(
            &mut cx,
            r#"{"settings":{"amazonses":{"region":"@127.0.0.1/x#"}}}"#,
        )
        .is_err()
    );
    assert!(
        crate::admin::tools_page::import_settings(
            &mut cx,
            r#"{"settings":{"mailgun":{"domain":"evil@mg.example.com"}}}"#,
        )
        .is_err()
    );
    assert!(
        crate::admin::tools_page::import_settings(
            &mut cx,
            r#"{"settings":{"cloudflare":{"account_id":"../admin"}}}"#,
        )
        .is_err()
    );
}

#[test]
fn rest_test_email_status_logs_resend_debug_and_reports() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| s.set("logs", "log_email_content", json!(true)));
    let r = rest(
        &mut cx,
        "POST",
        "/test-email",
        Some(json!({ "to": "qa@example.net", "html": false })),
        &[],
    );
    assert_eq!(r.status, 200, "{}", r.data);
    assert_eq!(r.data["success"], true);
    assert_eq!(r.data["report"]["mailer"], "mail");

    let r = rest(&mut cx, "GET", "/status", None, &[]);
    assert_eq!(r.data["mailer"], "mail");
    assert_eq!(r.data["last_7_days"]["sent"], 1);

    let r = rest(
        &mut cx,
        "GET",
        "/logs",
        None,
        &[("per_page", "5"), ("status", "sent")],
    );
    assert_eq!(r.data["total"], 1);
    assert!(
        r.headers
            .contains(&("X-WP-Total".to_owned(), "1".to_owned()))
    );
    let id = r.data["items"][0]["id"].as_i64().unwrap();
    assert_eq!(r.data["items"][0]["to"][0], "qa@example.net");

    let r = rest(&mut cx, "GET", &format!("/logs/{id}"), None, &[]);
    assert_eq!(
        r.data["subject"],
        "WPRS Mail SMTP: Test Email to qa@example.net"
    );
    assert!(
        r.data["content_plain"]
            .as_str()
            .unwrap()
            .contains("Congrats")
    );

    let r = rest(
        &mut cx,
        "POST",
        &format!("/logs/{id}/resend"),
        Some(json!({ "to": "again@example.net" })),
        &[],
    );
    assert_eq!(r.status, 200, "{}", r.data);
    assert_eq!(r.data["success"], true);

    let r = rest(&mut cx, "GET", "/logs/99999", None, &[]);
    assert_eq!(r.status, 404);
    assert_eq!(r.data["code"], "wp_mail_smtp_log_not_found");

    let r = rest(&mut cx, "DELETE", &format!("/logs/{id}"), None, &[]);
    assert_eq!(r.data["deleted"], true);
    let r = rest(&mut cx, "DELETE", "/logs", None, &[]);
    assert_eq!(r.status, 400);
    let r = rest(&mut cx, "DELETE", "/logs", None, &[("all", "1")]);
    assert_eq!(r.data["deleted"], 1);

    cx.configure(|s| s.set("mail", "mailer", json!("resend")));
    let r = rest(
        &mut cx,
        "POST",
        "/test-email",
        Some(json!({ "to": "qa@example.net" })),
        &[],
    );
    assert_eq!(r.status, 500);
    assert!(
        r.data["diagnostics"]
            .as_str()
            .unwrap()
            .contains("API Key is not configured")
    );

    let r = rest(&mut cx, "GET", "/debug-events", None, &[("type", "error")]);
    assert_eq!(r.data["total"], 1);
    let r = rest(&mut cx, "DELETE", "/debug-events", None, &[]);
    assert_eq!(r.data["deleted"], 1);

    let r = rest(
        &mut cx,
        "GET",
        "/reports",
        None,
        &[("days", "7"), ("grouping", "day")],
    );
    assert_eq!(r.data["days"], 7);
    assert_eq!(r.data["series"].as_array().unwrap().len(), 7);
}

#[test]
fn rest_routes_reject_unknown_paths() {
    let cx = TestCtx::loaded();
    assert!(
        cx.extensions_ref()
            .find_rest_pattern_route("/wp-mail-smtp/v1/logs/abc")
            .is_none()
    );
    assert!(
        cx.extensions_ref()
            .find_rest_pattern_route("/wp-mail-smtp/v2/settings")
            .is_none()
    );
}

#[test]
fn cli_status_test_logs_debug_and_tasks() {
    let mut cx = TestCtx::loaded();
    let out = cli(&mut cx, &["status"]);
    assert_eq!(out.exit_code, 0);
    assert!(out.stdout.starts_with("+-"));
    assert!(out.stdout.contains("| Mailer "));
    assert!(out.stdout.contains("Default (none)"));
    let json_out = cli(&mut cx, &["status", "--format=json"]);
    let parsed: Json = serde_json::from_str(json_out.stdout.trim()).unwrap();
    assert_eq!(parsed["mailer"], "mail");

    let out = cli(&mut cx, &["test", "--to=cli@example.net", "--plain"]);
    assert_eq!(out.exit_code, 0, "{}", out.stderr);
    assert!(
        out.stdout
            .contains("Success: Test email sent to cli@example.net.")
    );

    let out = cli(&mut cx, &["logs", "list"]);
    assert!(out.stdout.contains("cli@example.net"));
    assert!(out.stdout.contains("| id "));
    let out = cli(&mut cx, &["logs", "list", "--format=csv"]);
    assert!(
        out.stdout
            .starts_with("id,date_sent,status,mailer,to,subject\n")
    );
    let out = cli(&mut cx, &["logs", "list", "--format=json", "--status=sent"]);
    let items: Json = serde_json::from_str(out.stdout.trim()).unwrap();
    let id = items[0]["id"].as_i64().unwrap();
    let out = cli(&mut cx, &["logs", "get", &id.to_string()]);
    assert!(out.stdout.contains("| subject"));
    let out = cli(&mut cx, &["logs", "list", "--status=bogus"]);
    assert_eq!(out.exit_code, 1);

    let out = cli(&mut cx, &["logs", "clear"]);
    assert_eq!(out.exit_code, 1);
    assert!(out.stderr.contains("--yes"));
    let out = cli(&mut cx, &["logs", "clear", "--yes"]);
    assert_eq!(out.stdout, "Success: Deleted 1 email log entries.\n");

    cx.configure(|s| s.set("mail", "mailer", json!("smtp")));
    let out = cli(&mut cx, &["test", "--to=cli@example.net"]);
    assert_eq!(out.exit_code, 1);
    assert!(out.stderr.contains("SMTP Host is not configured."));
    assert!(out.stderr.contains("Hint:"));

    let out = cli(&mut cx, &["debug", "list"]);
    assert!(out.stdout.contains("SMTP Host is not configured."));
    let out = cli(&mut cx, &["debug", "clear", "--yes"]);
    assert!(out.stdout.starts_with("Success: Deleted 1 debug events."));

    let out = cli(&mut cx, &["tasks", "list"]);
    assert!(out.stdout.contains("wp_mail_smtp_summary_report_email"));
    let out = cli(&mut cx, &["tasks", "run"]);
    assert!(out.stdout.contains("Success: Ran"));

    let out = cli(&mut cx, &["bogus"]);
    assert_eq!(out.exit_code, 1);
    assert!(
        out.stderr
            .contains("'bogus' is not a registered subcommand of 'smtp'")
    );
    assert!(
        cli(&mut cx, &[])
            .stdout
            .starts_with("usage: wp smtp status")
    );
}
