//! Admin screens: registration, native markup, GET/POST with nonces.

use super::{TestCtx, get, html, post};
use crate::admin::{
    NONCE_LOGS, NONCE_SETTINGS, NONCE_TOOLS, PAGE_LOGS, PAGE_REPORTS, PAGE_SETTINGS, PAGE_TOOLS,
};
use crate::settings;
use crate::store::{self, LogFilter};
use serde_json::json;
use wprs_sdk::{AdminPageResponse, ExtensionContext};

const S_NONCE: &str = "nonce-wp-mail-smtp-settings";
const L_NONCE: &str = "nonce-wp-mail-smtp-logs";
const T_NONCE: &str = "nonce-wp-mail-smtp-tools";

#[test]
fn menu_pages_and_dashboard_widget_are_registered() {
    let cx = TestCtx::loaded();
    let ext = cx.extensions_ref();
    let top = ext.top_level_admin_pages();
    assert_eq!(top.len(), 1);
    assert_eq!(top[0].meta.slug, PAGE_SETTINGS);
    assert_eq!(top[0].meta.menu_title, "WP Mail SMTP");
    assert_eq!(top[0].meta.icon, "dashicons-email-alt");
    assert_eq!(top[0].meta.submenu_title.as_deref(), Some("Settings"));
    let subs: Vec<String> = ext
        .admin_subpages(PAGE_SETTINGS)
        .iter()
        .map(|p| p.meta.menu_title.clone())
        .collect();
    assert_eq!(subs, vec!["Email Log", "Email Reports", "Tools"]);
    assert!(
        ext.admin_pages
            .iter()
            .all(|p| p.meta.capability == "manage_options")
    );
    assert_eq!(ext.dashboard_widgets.len(), 1);
    assert!(ext.mail_handler.is_some());
    assert!(ext.find_structured_cli_command("smtp").is_some());
    assert!(
        ext.find_rest_pattern_route("/wp-mail-smtp/v1/logs/3")
            .is_some()
    );
    let _ = (NONCE_LOGS, NONCE_SETTINGS, NONCE_TOOLS);
}

#[test]
fn pages_require_manage_options() {
    let mut cx = TestCtx::loaded();
    cx.caps.clear();
    for slug in [PAGE_SETTINGS, PAGE_LOGS, PAGE_REPORTS, PAGE_TOOLS] {
        assert!(matches!(
            cx.admin(slug, get(&[])),
            AdminPageResponse::Error { status: 403, .. }
        ));
    }
}

#[test]
fn general_tab_renders_native_wordpress_markup() {
    let mut cx = TestCtx::loaded();
    let page = html(cx.admin(PAGE_SETTINGS, get(&[])));
    for needle in [
        "class=\"wrap wp-mail-smtp-wrap\"",
        "nav-tab-wrapper",
        "nav-tab nav-tab-active",
        "class=\"form-table\"",
        "name=\"wp-mail-smtp[mail][from_email]\"",
        "wpms-mailer is-active\" data-mailer=\"mail\"",
        "data-mailer=\"sendgrid\"",
        "data-mailer=\"amazonses\"",
        "data-mailer=\"cloudflare\"",
        "name=\"wp-mail-smtp[smtp][host]\"",
        "button button-primary",
        "Backup Connection",
        "name=\"_wpnonce\" value=\"nonce-wp-mail-smtp-settings\"",
    ] {
        assert!(page.contains(needle), "missing {needle}");
    }
    assert!(!page.contains("max-width: 980px"), "no cramped width caps");
    assert!(!page.contains("appearance: none"), "native select chevrons");
    assert!(
        !page.contains("wpms-mailer-badge"),
        "generic letter-circle badges replaced with inline SVG brand logos"
    );
    assert!(
        page.contains(".form-table td fieldset label.wpms-mailer"),
        "overrides WordPress forms.css inline-block fieldset label rule"
    );
    assert!(page.contains("max-width: 960px"));
    for def in crate::mailers::defs::MAILERS {
        let logo = crate::admin::logos::mailer_logo_svg(def.slug);
        assert!(
            logo.starts_with("<svg ") && logo.ends_with("</svg>"),
            "mailer {} missing valid inline SVG logo",
            def.slug
        );
        assert!(
            page.contains(logo),
            "settings page missing inline SVG logo for {}",
            def.slug
        );
    }
}

#[test]
fn settings_post_requires_nonce() {
    let mut cx = TestCtx::loaded();
    let resp = cx.admin(
        PAGE_SETTINGS,
        post(
            &[("tab", "general")],
            &[("wp-mail-smtp[mail][mailer]", "smtp")],
        ),
    );
    assert!(matches!(resp, AdminPageResponse::Error { status: 403, .. }));
    assert_eq!(settings::load(&mut cx).mailer(), "mail");
}

#[test]
fn general_tab_post_saves_mailer_and_encrypts_password() {
    let mut cx = TestCtx::loaded();
    let resp = cx.admin(
        PAGE_SETTINGS,
        post(
            &[("tab", "general")],
            &[
                ("_wpnonce", S_NONCE),
                ("tab", "general"),
                ("wp-mail-smtp[mail][from_email]", "noreply@brand.test"),
                ("wp-mail-smtp[mail][from_name]", "Brand"),
                ("wp-mail-smtp[mail][from_email_force]", "1"),
                ("wp-mail-smtp[mail][return_path]", "1"),
                ("wp-mail-smtp[mail][mailer]", "smtp"),
                ("wp-mail-smtp[smtp][host]", "smtp.brand.test"),
                ("wp-mail-smtp[smtp][encryption]", "ssl"),
                ("wp-mail-smtp[smtp][port]", "465"),
                ("wp-mail-smtp[smtp][auth]", "1"),
                ("wp-mail-smtp[smtp][user]", "mailer"),
                ("wp-mail-smtp[smtp][pass]", "s3cret!"),
                ("wp-mail-smtp[backup_connection][mailer]", "mail"),
            ],
        ),
    );
    match resp {
        AdminPageResponse::Redirect(url) => {
            assert!(url.ends_with("admin.php?page=wp-mail-smtp&tab=general&message=saved"))
        }
        other => panic!("expected redirect, got {other:?}"),
    }
    let s = settings::load(&mut cx);
    assert_eq!(s.mailer(), "smtp");
    assert_eq!(s.str("mail", "from_email"), "noreply@brand.test");
    assert!(s.bool("mail", "from_email_force"));
    assert!(!s.bool("mail", "from_name_force"));
    assert!(s.bool("mail", "return_path"));
    assert_eq!(s.int("smtp", "port"), 465);
    assert!(
        !s.bool("smtp", "autotls"),
        "unchecked checkbox saved as false"
    );
    assert!(crate::crypto::is_encrypted(&s.str("smtp", "pass")));
    assert_eq!(settings::secret(&mut cx, &s, "smtp", "pass"), "s3cret!");
    assert_eq!(s.str("backup_connection", "mailer"), "mail");

    // Blank password keeps the saved secret; page shows it as saved, never echoes it.
    let _ = cx.admin(
        PAGE_SETTINGS,
        post(
            &[],
            &[
                ("_wpnonce", S_NONCE),
                ("tab", "general"),
                ("wp-mail-smtp[mail][mailer]", "smtp"),
                ("wp-mail-smtp[smtp][host]", "smtp2.brand.test"),
                ("wp-mail-smtp[smtp][pass]", ""),
            ],
        ),
    );
    let s = settings::load(&mut cx);
    assert_eq!(s.str("smtp", "host"), "smtp2.brand.test");
    assert_eq!(settings::secret(&mut cx, &s, "smtp", "pass"), "s3cret!");
    let page = html(cx.admin(PAGE_SETTINGS, get(&[("message", "saved")])));
    assert!(page.contains("Settings were successfully saved."));
    assert!(page.contains("wpms-mailer is-active\" data-mailer=\"smtp\""));
    assert!(!page.contains("s3cret!"));
    assert!(page.contains("(saved — leave blank to keep)"));
}

#[test]
fn invalid_from_email_is_rejected_with_notice() {
    let mut cx = TestCtx::loaded();
    let page = html(cx.admin(
        PAGE_SETTINGS,
        post(
            &[],
            &[
                ("_wpnonce", S_NONCE),
                ("tab", "general"),
                ("wp-mail-smtp[mail][from_email]", "not an email"),
                ("wp-mail-smtp[mail][mailer]", "mail"),
            ],
        ),
    ));
    assert!(page.contains("notice notice-error"));
    assert!(page.contains("valid From Email"));
}

#[test]
fn constants_disable_fields_in_the_form() {
    let mut cx = TestCtx::loaded();
    cx.constants.insert("WPMS_ON".into(), "true".into());
    cx.constants
        .insert("WPMS_SMTP_HOST".into(), "const.host".into());
    let page = html(cx.admin(PAGE_SETTINGS, get(&[])));
    assert!(page.contains("<code>WPMS_SMTP_HOST</code>"));
    assert!(page.contains(
        "value=\"const.host\" class=\"regular-text\" spellcheck=\"false\" disabled=\"disabled\""
    ));
}

#[test]
fn logs_controls_routing_and_misc_tabs_save() {
    let mut cx = TestCtx::loaded();
    let save = |cx: &mut TestCtx, tab: &str, fields: &[(&str, &str)]| {
        let mut body = vec![("_wpnonce", S_NONCE), ("tab", tab)];
        body.extend_from_slice(fields);
        assert!(matches!(
            cx.admin(PAGE_SETTINGS, post(&[("tab", tab)], &body)),
            AdminPageResponse::Redirect(_)
        ));
    };
    save(
        &mut cx,
        "logs",
        &[
            ("wp-mail-smtp[logs][enabled]", "1"),
            ("wp-mail-smtp[logs][log_email_content]", "1"),
            ("wp-mail-smtp[logs][retention_period]", "2628000"),
        ],
    );
    save(
        &mut cx,
        "control",
        &[("wpms_control_enabled[dis_comments_published]", "1")],
    );
    save(
        &mut cx,
        "routing",
        &[
            ("wp-mail-smtp[smart_routing][enabled]", "1"),
            ("wpms_routes[0][enabled]", "1"),
            ("wpms_routes[0][mailer]", "postmark"),
            ("wpms_routes[0][groups][0][0][property]", "subject"),
            ("wpms_routes[0][groups][0][0][operator]", "contains"),
            ("wpms_routes[0][groups][0][0][value]", "Invoice"),
            ("wpms_routes[0][groups][0][1][property]", "to"),
            ("wpms_routes[0][groups][0][1][operator]", "ends"),
            ("wpms_routes[0][groups][0][1][value]", ""),
            ("wpms_routes[1][mailer]", "smtp"),
        ],
    );
    save(
        &mut cx,
        "misc",
        &[
            ("wp-mail-smtp[general][do_not_send]", "1"),
            ("wp-mail-smtp[debug_events][email_debug]", "1"),
            ("wp-mail-smtp[debug_events][retention_period]", "604800"),
            ("wp-mail-smtp[general][uninstall]", "1"),
        ],
    );
    let s = settings::load(&mut cx);
    assert!(s.bool("logs", "log_email_content"));
    assert_eq!(s.int("logs", "retention_period"), 2_628_000);
    assert!(!s.bool("control", "dis_comments_published"));
    assert!(
        s.bool("control", "dis_comments_awaiting_moderation"),
        "unchecked = disabled"
    );
    assert!(s.bool("smart_routing", "enabled"));
    let routes = crate::routing::routes(&s);
    assert_eq!(routes.len(), 1, "empty routes are dropped");
    assert_eq!(routes[0].mailer, "postmark");
    assert_eq!(
        routes[0].groups,
        vec![vec![crate::routing::Condition {
            property: "subject".into(),
            operator: "contains".into(),
            value: "Invoice".into(),
        }]]
    );
    assert!(s.bool("general", "do_not_send"));
    assert!(s.bool("debug_events", "email_debug"));
    assert_eq!(s.int("debug_events", "retention_period"), 604_800);
    assert!(s.bool("general", "uninstall"));

    let page = html(cx.admin(PAGE_SETTINGS, get(&[("tab", "routing")])));
    assert!(page.contains("Route #1"));
    assert!(page.contains("value=\"Invoice\""));
    let page = html(cx.admin(PAGE_SETTINGS, get(&[("tab", "control")])));
    assert!(page.contains(
        "name=\"wpms_control_enabled[dis_comments_published]\" value=\"1\" checked=\"checked\""
    ));
    let page = html(cx.admin(PAGE_SETTINGS, get(&[("tab", "misc")])));
    assert!(
        page.contains("notice notice-warning"),
        "Do Not Send warning shown"
    );
}

#[test]
fn oauth_connect_redirects_to_consent_and_callback_stores_tokens() {
    let mut cx = TestCtx::loaded();
    let resp = cx.admin(
        PAGE_SETTINGS,
        post(
            &[],
            &[
                ("_wpnonce", S_NONCE),
                ("tab", "general"),
                ("wp-mail-smtp[mail][mailer]", "gmail"),
                ("wp-mail-smtp[gmail][client_id]", "google-cid"),
                ("wp-mail-smtp[gmail][client_secret]", "google-secret"),
                ("wpms_action", "oauth_connect:gmail"),
            ],
        ),
    );
    let AdminPageResponse::Redirect(url) = resp else {
        panic!("expected consent redirect");
    };
    assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
    assert!(url.contains("client_id=google-cid"));
    assert!(url.contains("state=gmail%3Anonce-wp-mail-smtp-oauth-gmail"));

    cx.http_reply = Box::new(|req| {
        Ok(if req.url.contains("token") {
            wprs_sdk::HostHttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"access_token":"g-at","refresh_token":"g-rt","expires_in":3600}"#
                    .to_vec(),
            }
        } else {
            wprs_sdk::HostHttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"emailAddress":"owner@gmail.test"}"#.to_vec(),
            }
        })
    });
    let resp = cx.admin(
        PAGE_SETTINGS,
        get(&[
            ("tab", "auth"),
            ("code", "auth-code"),
            ("state", "gmail:nonce-wp-mail-smtp-oauth-gmail"),
        ]),
    );
    assert!(matches!(resp, AdminPageResponse::Redirect(ref u) if u.contains("message=connected")));
    let token_body = String::from_utf8(cx.http_log[0].body.clone()).unwrap();
    assert!(token_body.contains("code=auth-code"));
    let s = settings::load(&mut cx);
    assert_eq!(
        settings::secret(&mut cx, &s, "gmail", "refresh_token"),
        "g-rt"
    );
    assert_eq!(s.str("gmail", "user_email"), "owner@gmail.test");
    assert!(settings::mailer_configured(&mut cx, &s, "gmail"));
    let page = html(cx.admin(PAGE_SETTINGS, get(&[])));
    assert!(page.contains("Connected as <strong>owner@gmail.test</strong>"));
    // Bad state is rejected.
    assert!(matches!(
        cx.admin(
            PAGE_SETTINGS,
            get(&[("tab", "auth"), ("code", "x"), ("state", "gmail:forged")])
        ),
        AdminPageResponse::Error { status: 403, .. }
    ));
}

fn seed_logs(cx: &mut TestCtx) {
    cx.configure(|s| s.set("logs", "log_email_content", json!(true)));
    assert!(cx.send(
        "jo@example.net",
        "Order <b>shipped</b>",
        "<p>Body</p>",
        &["Content-Type: text/html"]
    ));
    cx.configure(|s| s.set("mail", "mailer", json!("resend")));
    assert!(!cx.send("bo@example.net", "Failing one", "plain body", &[]));
    cx.configure(|s| s.set("mail", "mailer", json!("mail")));
}

#[test]
fn email_log_list_view_filters_and_pagination_markup() {
    let mut cx = TestCtx::loaded();
    seed_logs(&mut cx);
    let page = html(cx.admin(PAGE_LOGS, get(&[])));
    for needle in [
        "wp-list-table widefat fixed striped table-view-list",
        "class=\"subsubsub\"",
        "All <span class=\"count\">(2)</span>",
        "Failed <span class=\"count\">(1)</span>",
        "id=\"bulk-action-selector-top\"",
        "name=\"log_ids[]\"",
        "Order &lt;b&gt;shipped&lt;/b&gt;",
        "wpms-status wpms-status-failed",
        "tablenav-pages one-page",
        "Export CSV",
        "class=\"search-box\"",
    ] {
        assert!(page.contains(needle), "missing {needle}");
    }
    let failed = html(cx.admin(PAGE_LOGS, get(&[("status", "failed")])));
    assert!(failed.contains("Failing one") && !failed.contains("Order &lt;b&gt;"));
    let searched = html(cx.admin(PAGE_LOGS, get(&[("s", "shipped")])));
    assert!(searched.contains("Order &lt;b&gt;") && !searched.contains("Failing one"));

    let id = store::list_logs(
        &mut cx,
        &LogFilter {
            status: Some(store::STATUS_SENT),
            per_page: 5,
            ..Default::default()
        },
    )
    .unwrap()
    .0[0]
        .id
        .to_string();
    let view = html(cx.admin(PAGE_LOGS, get(&[("mode", "view"), ("email_id", &id)])));
    assert!(view.contains("Email Details"));
    assert!(view.contains("<iframe class=\"wpms-preview\" sandbox=\"\""));
    assert!(view.contains("srcdoc=\"&lt;p&gt;Body&lt;/p&gt;\""));
    assert!(view.contains("Resend"));
    assert!(view.contains("Export .eml"));
    let headers = html(cx.admin(
        PAGE_LOGS,
        get(&[("mode", "view"), ("email_id", &id), ("view", "headers")]),
    ));
    assert!(headers.contains("<code>Subject</code>"));
}

#[test]
fn email_log_resend_bulk_delete_and_exports() {
    let mut cx = TestCtx::loaded();
    seed_logs(&mut cx);
    let ids: Vec<String> = store::list_logs(
        &mut cx,
        &LogFilter {
            per_page: 10,
            ..Default::default()
        },
    )
    .unwrap()
    .0
    .iter()
    .map(|e| e.id.to_string())
    .collect();
    let sent_id = ids[1].clone();

    // Resend (POST + nonce).
    assert!(matches!(
        cx.admin(
            PAGE_LOGS,
            post(&[], &[("wpms_action", "resend"), ("email_id", &sent_id)])
        ),
        AdminPageResponse::Error { status: 403, .. }
    ));
    let resp = cx.admin(
        PAGE_LOGS,
        post(
            &[],
            &[
                ("_wpnonce", L_NONCE),
                ("wpms_action", "resend"),
                ("email_id", &sent_id),
            ],
        ),
    );
    assert!(matches!(resp, AdminPageResponse::Redirect(ref u) if u.contains("message=resent")));
    assert_eq!(
        store::list_logs(&mut cx, &LogFilter::default()).unwrap().1,
        3
    );

    // CSV export.
    let AdminPageResponse::Download {
        content_type,
        filename,
        body,
    } = cx.admin(
        PAGE_LOGS,
        get(&[
            ("action", "export"),
            ("format", "csv"),
            ("_wpnonce", L_NONCE),
        ]),
    )
    else {
        panic!("expected CSV download");
    };
    assert!(content_type.starts_with("text/csv"));
    assert!(filename.ends_with(".csv"));
    let csv = String::from_utf8(body).unwrap();
    assert!(csv.starts_with("ID,Subject,From,To"));
    assert_eq!(csv.lines().count(), 4);
    assert!(csv.contains("\"Failed\""));

    // EML export.
    let AdminPageResponse::Download { body, filename, .. } = cx.admin(
        PAGE_LOGS,
        get(&[
            ("action", "export"),
            ("format", "eml"),
            ("email_id", &sent_id),
            ("_wpnonce", L_NONCE),
        ]),
    ) else {
        panic!("expected EML download");
    };
    assert_eq!(filename, format!("email-{sent_id}.eml"));
    let eml = String::from_utf8(body).unwrap();
    assert!(eml.contains("Subject: Order <b>shipped</b>\r\n"));
    assert!(eml.contains("Content-Transfer-Encoding: 8bit\r\n"));
    assert!(eml.ends_with("<p>Body</p>"));

    // Bulk delete via the list table form (GET + nonce).
    assert!(matches!(
        cx.admin(
            PAGE_LOGS,
            get(&[("action", "delete"), ("log_ids[]", &ids[0])])
        ),
        AdminPageResponse::Error { status: 403, .. }
    ));
    let resp = cx.admin(
        PAGE_LOGS,
        get(&[
            ("action", "delete"),
            ("_wpnonce", L_NONCE),
            ("log_ids[]", &ids[0]),
            ("log_ids[]", &ids[1]),
        ]),
    );
    assert!(matches!(resp, AdminPageResponse::Redirect(ref u) if u.contains("message=deleted_2")));
    assert_eq!(
        store::list_logs(&mut cx, &LogFilter::default()).unwrap().1,
        1
    );
    let page = html(cx.admin(PAGE_LOGS, get(&[("message", "deleted_2")])));
    assert!(page.contains("2 email log entries were deleted."));

    // Delete all.
    let resp = cx.admin(
        PAGE_LOGS,
        post(&[], &[("_wpnonce", L_NONCE), ("wpms_action", "delete_all")]),
    );
    assert!(matches!(resp, AdminPageResponse::Redirect(_)));
    assert_eq!(
        store::list_logs(&mut cx, &LogFilter::default()).unwrap().1,
        0
    );
}

#[test]
fn reports_page_renders_kpis_chart_and_breakdowns() {
    let mut cx = TestCtx::loaded();
    seed_logs(&mut cx);
    let page = html(cx.admin(PAGE_REPORTS, get(&[("period", "7"), ("grouping", "day")])));
    for needle in [
        "Email Reports",
        "wpms-kpis",
        "Total Emails",
        "<svg class=\"wpms-chart\"",
        "Top subjects",
        "By mailer",
        "Resend",
        "50.0%",
    ] {
        assert!(page.contains(needle), "missing {needle}");
    }
}

#[test]
fn tools_email_test_shows_result_and_diagnostics() {
    let mut cx = TestCtx::loaded();
    let page = html(cx.admin(PAGE_TOOLS, get(&[])));
    assert!(page.contains("name=\"wp-mail-smtp-test-to\""));
    assert!(page.contains("value=\"admin@example.com\""));
    assert!(matches!(
        cx.admin(
            PAGE_TOOLS,
            post(
                &[],
                &[
                    ("wpms_action", "test"),
                    ("wp-mail-smtp-test-to", "x@example.net")
                ]
            )
        ),
        AdminPageResponse::Error { status: 403, .. }
    ));
    let page = html(cx.admin(
        PAGE_TOOLS,
        post(
            &[("tab", "test")],
            &[
                ("_wpnonce", T_NONCE),
                ("wpms_action", "test"),
                ("wp-mail-smtp-test-to", "x@example.net"),
                ("wp-mail-smtp-test-html", "1"),
            ],
        ),
    ));
    assert!(page.contains("Test HTML email was sent successfully!"));
    assert!(page.contains("Debug Information"));
    assert!(page.contains("server [mail] transport"));
    let line = cx.mail_log().pop().unwrap();
    assert!(line.contains("WPRS Mail SMTP: Test Email to x@example.net"));
    assert!(line.contains("text/html"));

    cx.configure(|s| s.set("mail", "mailer", json!("smtp")));
    let page = html(cx.admin(
        PAGE_TOOLS,
        post(
            &[],
            &[
                ("_wpnonce", T_NONCE),
                ("wpms_action", "test"),
                ("wp-mail-smtp-test-to", "x@example.net"),
            ],
        ),
    ));
    assert!(page.contains("There was a problem while sending the test email."));
    assert!(page.contains("SMTP Host is not configured."));
    assert!(page.contains("How to fix it"));
}

#[test]
fn tools_settings_export_import_tasks_and_debug_events() {
    let mut cx = TestCtx::loaded();
    cx.configure(|s| {
        s.set("mail", "mailer", json!("sendgrid"));
        s.set("sendgrid", "api_key", json!("SG.top-secret"));
        s.set("mail", "from_name", json!("Exported"));
    });
    let AdminPageResponse::Download { body, filename, .. } = cx.admin(
        PAGE_TOOLS,
        post(
            &[("tab", "settings-export")],
            &[("_wpnonce", T_NONCE), ("wpms_action", "export_settings")],
        ),
    ) else {
        panic!("expected settings download");
    };
    assert!(filename.starts_with("wp-mail-smtp-settings-"));
    let exported = String::from_utf8(body).unwrap();
    assert!(exported.contains("\"from_name\": \"Exported\""));
    assert!(!exported.contains("SG.top-secret") && !exported.contains("wprs-enc"));

    let import = r#"{"settings":{"mail":{"from_name":"Imported","mailer":"sendgrid"},"sendgrid":{"api_key":""}}}"#;
    let page = html(cx.admin(
        PAGE_TOOLS,
        post(
            &[("tab", "settings-export")],
            &[
                ("_wpnonce", T_NONCE),
                ("wpms_action", "import_settings"),
                ("wpms_import_json", import),
            ],
        ),
    ));
    assert!(page.contains("Settings were imported successfully."));
    let s = settings::load(&mut cx);
    assert_eq!(s.str("mail", "from_name"), "Imported");
    assert_eq!(
        settings::secret(&mut cx, &s, "sendgrid", "api_key"),
        "SG.top-secret"
    );
    let page = html(cx.admin(
        PAGE_TOOLS,
        post(
            &[],
            &[
                ("_wpnonce", T_NONCE),
                ("wpms_action", "import_settings"),
                ("wpms_import_json", "{nope"),
            ],
        ),
    ));
    assert!(page.contains("not valid JSON"));

    let page = html(cx.admin(PAGE_TOOLS, get(&[("tab", "action-scheduler")])));
    assert!(page.contains("wp_mail_smtp_process_email_log_retention"));
    assert!(page.contains("Every week"));
    let page = html(cx.admin(
        PAGE_TOOLS,
        post(
            &[("tab", "action-scheduler")],
            &[("_wpnonce", T_NONCE), ("wpms_action", "run_tasks")],
        ),
    ));
    assert!(page.contains("scheduled action(s)"));

    store::add_debug_event(
        &mut cx,
        "SMTP Error: connection refused",
        "WPRS Core",
        store::EVENT_ERROR,
    )
    .unwrap();
    let page = html(cx.admin(PAGE_TOOLS, get(&[("tab", "debug-events")])));
    assert!(page.contains("SMTP Error: connection refused"));
    assert!(page.contains("Delete All Events"));
    let resp = cx.admin(
        PAGE_TOOLS,
        post(
            &[("tab", "debug-events")],
            &[("_wpnonce", T_NONCE), ("wpms_action", "clear_debug_events")],
        ),
    );
    assert!(matches!(resp, AdminPageResponse::Redirect(ref u) if u.contains("message=cleared")));
    assert_eq!(
        store::list_debug_events(&mut cx, None, "", 1, 5).unwrap().1,
        0
    );

    let page = html(cx.admin(PAGE_TOOLS, get(&[("tab", "export")])));
    assert!(page.contains("Download CSV"));
}

#[test]
fn dashboard_widget_shows_counts_and_links() {
    let mut cx = TestCtx::loaded();
    seed_logs(&mut cx);
    let widget = cx.extensions_ref().dashboard_widgets[0].clone();
    assert_eq!(widget.id, "wp_mail_smtp_reports_widget_lite");
    let out = (widget.render)(&mut cx);
    assert!(out.contains("Sent (7 days)"));
    assert!(out.contains(">1</strong>"));
    assert!(out.contains("admin.php?page=wp-mail-smtp-tools&amp;tab=test"));
    assert!(out.contains("admin.php?page=wp-mail-smtp-logs"));
}
