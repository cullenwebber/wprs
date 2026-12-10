//! WP Mail SMTP › Tools (`admin.php?page=wp-mail-smtp-tools`): Email Test,
//! Export (logs), Import/Export Settings, Scheduled Actions and Debug Events.

use super::{
    NONCE_LOGS, NONCE_TOOLS, PAGE_LOGS, PAGE_TOOLS, STYLE, esc, heading, nav_tabs, nonce_failure,
    nonce_field, notice, page_url, verify_nonce,
};
use crate::delivery::{self, TestResult};
use crate::mailers::api::urlencode;
use crate::mailers::defs::{MAILERS, mailer_title};
use crate::settings::{self, Settings};
use crate::store;
use crate::tasks;
use serde_json::{Map, Value as Json};
use wprs_sdk::{AdminPageRequest, AdminPageResponse, PluginHost};

const TABS: &[(&str, &str)] = &[
    ("test", "Email Test"),
    ("export", "Export"),
    ("settings-export", "Import/Export Settings"),
    ("action-scheduler", "Scheduled Actions"),
    ("debug-events", "Debug Events"),
];

const EVENTS_PER_PAGE: u64 = 20;

/// Dispatch GET/POST for the Tools screen.
pub fn handle<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    let tab = req
        .param_str("tab")
        .filter(|t| TABS.iter().any(|(s, _)| s == t))
        .unwrap_or_else(|| "test".into());
    let mut flash: Option<(String, &str)> = None;
    let mut test_result: Option<(TestResult, String, bool)> = None;
    if req.is_post() {
        if !verify_nonce(cx, req, NONCE_TOOLS) {
            return nonce_failure();
        }
        match req.post_str("wpms_action").as_deref() {
            Some("test") => {
                let to = req.post_str("wp-mail-smtp-test-to").unwrap_or_default();
                let html = req.post_str("wp-mail-smtp-test-html").is_some();
                let result = delivery::send_test_email(cx, &to, html);
                test_result = Some((result, to, html));
            }
            Some("export_settings") => {
                let now = cx.host_now();
                let json = export_settings_json(&settings::load_stored(cx));
                return AdminPageResponse::Download {
                    content_type: "application/json; charset=UTF-8".into(),
                    filename: format!(
                        "wp-mail-smtp-settings-{}.json",
                        store::mysql_date(now).get(..10).unwrap_or("export")
                    ),
                    body: serde_json::to_vec_pretty(&json).unwrap_or_default(),
                };
            }
            Some("import_settings") => {
                let raw = req.post_str("wpms_import_json").unwrap_or_default();
                flash = Some(match import_settings(cx, &raw) {
                    Ok(()) => ("Settings were imported successfully.".into(), "success"),
                    Err(e) => (e, "error"),
                });
            }
            Some("run_tasks") => {
                flash = Some(match tasks::run_due(cx, true) {
                    Ok(results) => (
                        format!(
                            "Ran {} scheduled action(s): {}",
                            results.len(),
                            results
                                .iter()
                                .map(|(a, r)| format!(
                                    "{} — {}",
                                    tasks::action_label(a),
                                    match r {
                                        Ok(m) => m.clone(),
                                        Err(e) => format!("failed: {e}"),
                                    }
                                ))
                                .collect::<Vec<_>>()
                                .join("; ")
                        ),
                        "success",
                    ),
                    Err(e) => (e, "error"),
                });
            }
            Some("clear_debug_events") => {
                let _ = store::clear_debug_events(cx);
                return AdminPageResponse::Redirect(
                    cx.host_admin_url(&page_url(PAGE_TOOLS, "tab=debug-events&message=cleared")),
                );
            }
            _ => {}
        }
    }
    if req.get_str("message").as_deref() == Some("cleared") {
        flash = Some(("All debug events were deleted.".into(), "success"));
    }

    let mut out = String::with_capacity(16 * 1024);
    out.push_str(STYLE);
    out.push_str("<div class=\"wrap wp-mail-smtp-wrap\">");
    out.push_str(&heading("Tools", ""));
    if let Some((msg, kind)) = &flash {
        out.push_str(&notice(kind, &esc(msg)));
    }
    out.push_str(&nav_tabs(PAGE_TOOLS, TABS, &tab));
    match tab.as_str() {
        "export" => out.push_str(&render_export(cx)),
        "settings-export" => out.push_str(&render_settings_export(cx)),
        "action-scheduler" => out.push_str(&render_tasks(cx)),
        "debug-events" => out.push_str(&render_debug_events(cx, req)),
        _ => out.push_str(&render_test(cx, test_result)),
    }
    out.push_str("</div>");
    AdminPageResponse::Html(out)
}

/// Settings JSON for export: secrets removed.
pub fn export_settings_json(stored: &Settings) -> Json {
    let mut json = stored.redacted();
    if let Json::Object(groups) = &mut json {
        for (_, group) in groups.iter_mut() {
            if let Json::Object(map) = group {
                map.retain(|k, v| !k.ends_with("_set") && !(v.as_str() == Some("")));
            }
        }
    }
    let mut wrapper = Map::new();
    wrapper.insert("plugin".into(), Json::String("wprs-smtp".into()));
    wrapper.insert(
        "version".into(),
        Json::String(crate::WprsSmtpPlugin::VERSION.into()),
    );
    wrapper.insert("settings".into(), json);
    Json::Object(wrapper)
}

/// Merge imported settings JSON over the stored settings (secrets omitted
/// from the import are kept).
pub fn import_settings<C: PluginHost>(cx: &mut C, raw: &str) -> Result<(), String> {
    let parsed: Json = serde_json::from_str(raw.trim())
        .map_err(|e| format!("The settings file is not valid JSON: {e}"))?;
    let incoming = parsed.get("settings").cloned().unwrap_or(parsed);
    let Json::Object(groups) = incoming else {
        return Err("The settings file has an unexpected format.".into());
    };
    let mut stored = settings::load_stored(cx);
    for (raw_group, values) in groups {
        let group = crate::mailers::defs::normalize_group(&raw_group).to_owned();
        let Json::Object(values) = values else {
            continue;
        };
        for (key, value) in values {
            if key.ends_with("_set") {
                continue;
            }
            let is_secret = MAILERS
                .iter()
                .filter(|m| m.slug == group)
                .flat_map(|m| m.fields.iter())
                .any(|f| f.key == key && f.secret);
            if is_secret && value.as_str().is_none_or(str::is_empty) {
                continue;
            }
            stored.set(&group, &key, value);
        }
    }
    stored.normalize();
    settings::validate_mailer_endpoints(&stored)?;
    settings::save(cx, &stored)
}

fn render_test<C: PluginHost>(cx: &mut C, result: Option<(TestResult, String, bool)>) -> String {
    let current = settings::load(cx);
    let admin_email = cx.host_admin_email();
    let (to, html) = result
        .as_ref()
        .map(|(_, to, html)| (to.clone(), *html))
        .unwrap_or((admin_email, true));
    let mut out = String::new();
    if let Some((result, _, html)) = &result {
        if result.sent {
            out.push_str(&notice(
                "success",
                &format!(
                    "<strong>Success!</strong> Test {} email was sent successfully! Please check your inbox to make sure it was delivered.",
                    if *html { "HTML" } else { "plain text" }
                ),
            ));
        } else if let Some(reason) = result.report.as_ref().and_then(|r| r.suppressed.clone()) {
            out.push_str(&notice("warning", &esc(&reason)));
        } else {
            out.push_str(&notice(
                "error",
                "<strong>There was a problem while sending the test email.</strong> See the debug information below.",
            ));
        }
    }
    out.push_str(&format!(
        "<h2>Send a Test Email</h2><p>Send a test email to make sure your <strong>{}</strong> mailer is configured correctly.</p>",
        esc(&mailer_title(&current.mailer()))
    ));
    out.push_str(&format!(
        "<form method=\"post\" action=\"{}\">{}",
        esc(&page_url(PAGE_TOOLS, "tab=test")),
        nonce_field(cx, NONCE_TOOLS)
    ));
    out.push_str("<table class=\"form-table\" role=\"presentation\"><tbody>");
    out.push_str(&format!(
        "<tr><th scope=\"row\"><label for=\"wp-mail-smtp-test-to\">Send To</label></th><td><input type=\"email\" name=\"wp-mail-smtp-test-to\" id=\"wp-mail-smtp-test-to\" value=\"{}\" class=\"regular-text\" required=\"required\" spellcheck=\"false\" /><p class=\"description\">Enter email address where test email will be sent.</p></td></tr>",
        esc(&to)
    ));
    out.push_str(&format!(
        "<tr><th scope=\"row\">HTML</th><td><label for=\"wp-mail-smtp-test-html\"><input type=\"checkbox\" name=\"wp-mail-smtp-test-html\" id=\"wp-mail-smtp-test-html\" value=\"1\"{} /> Send this email in HTML or in plain text format</label></td></tr>",
        if html { " checked=\"checked\"" } else { "" }
    ));
    out.push_str("</tbody></table><p class=\"submit\"><button type=\"submit\" name=\"wpms_action\" value=\"test\" class=\"button button-primary\">Send Email</button></p></form>");
    if let Some((result, _, _)) = &result
        && !result.sent
    {
        let suggestions = result.suggestions();
        if !suggestions.is_empty() {
            out.push_str("<div class=\"postbox\"><div class=\"postbox-header\"><h2 class=\"hndle\">How to fix it</h2></div><div class=\"inside\"><ol>");
            for s in suggestions {
                out.push_str(&format!("<li>{}</li>", esc(s)));
            }
            out.push_str("</ol></div></div>");
        }
    }
    if let Some((result, _, _)) = &result {
        out.push_str(&format!(
            "<div class=\"postbox\"><div class=\"postbox-header\"><h2 class=\"hndle\">Debug Information</h2></div><div class=\"inside\"><pre class=\"wpms-pre\">{}</pre></div></div>",
            esc(&result.diagnostics())
        ));
    }
    out
}

fn render_export<C: PluginHost>(cx: &mut C) -> String {
    let nonce = cx.host_create_nonce(NONCE_LOGS);
    let mut mailers = String::from("<option value=\"\">All mailers</option>");
    for def in MAILERS {
        mailers.push_str(&format!(
            "<option value=\"{}\">{}</option>",
            def.slug,
            esc(def.title)
        ));
    }
    format!(
        "<h2>Export Email Logs</h2><p>Export the email log as a CSV file. Individual emails can be exported as <code>.eml</code> from the email's detail screen.</p>\
         <form method=\"get\" action=\"admin.php\"><input type=\"hidden\" name=\"page\" value=\"{PAGE_LOGS}\" /><input type=\"hidden\" name=\"action\" value=\"export\" /><input type=\"hidden\" name=\"format\" value=\"csv\" /><input type=\"hidden\" name=\"_wpnonce\" value=\"{}\" />\
         <table class=\"form-table\" role=\"presentation\"><tbody>\
         <tr><th scope=\"row\"><label for=\"wpms-export-status\">Status</label></th><td><select name=\"status\" id=\"wpms-export-status\"><option value=\"\">All</option><option value=\"sent\">Sent</option><option value=\"failed\">Failed</option></select></td></tr>\
         <tr><th scope=\"row\"><label for=\"wpms-export-mailer\">Mailer</label></th><td><select name=\"mailer\" id=\"wpms-export-mailer\">{mailers}</select></td></tr>\
         <tr><th scope=\"row\">Date Range</th><td><label for=\"wpms-export-from\" class=\"screen-reader-text\">From</label><input type=\"date\" name=\"date_from\" id=\"wpms-export-from\" /> &ndash; <label for=\"wpms-export-to\" class=\"screen-reader-text\">To</label><input type=\"date\" name=\"date_to\" id=\"wpms-export-to\" /><p class=\"description\">Leave empty to export every email.</p></td></tr>\
         <tr><th scope=\"row\"><label for=\"wpms-export-search\">Search</label></th><td><input type=\"search\" name=\"s\" id=\"wpms-export-search\" class=\"regular-text\" /></td></tr>\
         </tbody></table><p class=\"submit\"><button type=\"submit\" class=\"button button-primary\">Download CSV</button></p></form>",
        esc(&nonce)
    )
}

fn render_settings_export<C: PluginHost>(cx: &mut C) -> String {
    let nonce = nonce_field(cx, NONCE_TOOLS);
    format!(
        "<h2>Export Settings</h2><p>Download your plugin settings as a JSON file. API keys, passwords and OAuth tokens are never included.</p>\
         <form method=\"post\" action=\"{url}\">{nonce}<p><button type=\"submit\" name=\"wpms_action\" value=\"export_settings\" class=\"button button-primary\">Export Settings</button></p></form>\
         <h2>Import Settings</h2><p>Paste the contents of an exported settings file. Saved secrets are kept when the import does not include them.</p>\
         <form method=\"post\" action=\"{url}\">{nonce}<p><label for=\"wpms-import-json\" class=\"screen-reader-text\">Settings JSON</label><textarea name=\"wpms_import_json\" id=\"wpms-import-json\" class=\"large-text code\" rows=\"10\"></textarea></p><p><button type=\"submit\" name=\"wpms_action\" value=\"import_settings\" class=\"button\">Import Settings</button></p></form>",
        url = esc(&page_url(PAGE_TOOLS, "tab=settings-export")),
    )
}

fn render_tasks<C: PluginHost>(cx: &mut C) -> String {
    let _ = tasks::ensure_scheduled(cx);
    let list = store::list_tasks(cx).unwrap_or_default();
    let mut out = String::from(
        "<h2>Scheduled Actions</h2><p>Background tasks for log retention and the weekly email summary. Due actions run automatically while the site receives traffic.</p>",
    );
    out.push_str("<table class=\"wp-list-table widefat fixed striped\"><thead><tr><th scope=\"col\" class=\"column-primary\">Hook</th><th scope=\"col\">Status</th><th scope=\"col\">Scheduled / Completed (UTC)</th><th scope=\"col\">Recurrence</th><th scope=\"col\">Last Run</th><th scope=\"col\">Log</th></tr></thead><tbody>");
    if list.is_empty() {
        out.push_str(
            "<tr class=\"no-items\"><td colspan=\"6\">No scheduled actions found.</td></tr>",
        );
    }
    for task in &list {
        let recurrence = match task.data.interval {
            0 => "Non-repeating".to_owned(),
            86_400 => "Every day".to_owned(),
            604_800 => "Every week".to_owned(),
            n => format!("Every {n} seconds"),
        };
        out.push_str(&format!(
            "<tr><td class=\"column-primary\"><strong>{}</strong><br /><code>{}</code></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(tasks::action_label(&task.action)),
            esc(&task.action),
            esc(&task.data.status),
            esc(&task.date),
            esc(&recurrence),
            esc(if task.data.last_run.is_empty() { "—" } else { &task.data.last_run }),
            esc(&task.data.last_message),
        ));
    }
    out.push_str("</tbody></table>");
    out.push_str(&format!(
        "<form method=\"post\" action=\"{}\">{}<p class=\"submit\"><button type=\"submit\" name=\"wpms_action\" value=\"run_tasks\" class=\"button\">Run pending actions now</button></p></form>",
        esc(&page_url(PAGE_TOOLS, "tab=action-scheduler")),
        nonce_field(cx, NONCE_TOOLS)
    ));
    out
}

fn render_debug_events<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> String {
    let kind = match req.get_str("type").as_deref() {
        Some("error") => Some(store::EVENT_ERROR),
        Some("debug") => Some(store::EVENT_DEBUG),
        _ => None,
    };
    let search = req.get_str("s").unwrap_or_default();
    let page: u64 = req
        .get_str("paged")
        .and_then(|p| p.parse().ok())
        .unwrap_or(1);
    let (events, total) =
        store::list_debug_events(cx, kind, &search, page, EVENTS_PER_PAGE).unwrap_or_default();
    let mut out = String::from(
        "<h2>Debug Events</h2><p>Errors from failed email deliveries are always recorded. Enable <em>Debug Email Sending</em> in Misc settings to record successful deliveries too.</p>",
    );
    let current_type = req.get_str("type").unwrap_or_default();
    out.push_str("<ul class=\"subsubsub\">");
    for (i, (slug, label)) in [("", "All"), ("error", "Errors"), ("debug", "Debug")]
        .iter()
        .enumerate()
    {
        let url = page_url(
            PAGE_TOOLS,
            &if slug.is_empty() {
                "tab=debug-events".to_owned()
            } else {
                format!("tab=debug-events&type={slug}")
            },
        );
        out.push_str(&format!(
            "<li><a href=\"{}\"{}>{label}</a>{}</li>",
            esc(&url),
            if current_type == *slug {
                " class=\"current\" aria-current=\"page\""
            } else {
                ""
            },
            if i < 2 { " |" } else { "" }
        ));
    }
    out.push_str("</ul>");
    out.push_str(&format!(
        "<form method=\"get\" action=\"admin.php\"><input type=\"hidden\" name=\"page\" value=\"{PAGE_TOOLS}\" /><input type=\"hidden\" name=\"tab\" value=\"debug-events\" /><input type=\"hidden\" name=\"type\" value=\"{}\" /><p class=\"search-box\"><label class=\"screen-reader-text\" for=\"wpms-events-search\">Search Events:</label><input type=\"search\" id=\"wpms-events-search\" name=\"s\" value=\"{}\" /><input type=\"submit\" class=\"button\" value=\"Search Events\" /></p></form>",
        esc(&current_type),
        esc(&search)
    ));
    let pages = total.div_ceil(EVENTS_PER_PAGE).max(1);
    let page = page.clamp(1, pages);
    let mut pager = format!(
        "<div class=\"tablenav top\"><div class=\"tablenav-pages{}\"><span class=\"displaying-num\">{total} {}</span>",
        if pages <= 1 { " one-page" } else { "" },
        if total == 1 { "item" } else { "items" }
    );
    if pages > 1 {
        let link = |p: u64| {
            esc(&page_url(
                PAGE_TOOLS,
                &format!(
                    "tab=debug-events&type={}&s={}&paged={p}",
                    urlencode(&current_type),
                    urlencode(&search)
                ),
            ))
        };
        pager.push_str("<span class=\"pagination-links\">");
        if page > 1 {
            pager.push_str(&format!(
                "<a class=\"prev-page button\" href=\"{}\"><span class=\"screen-reader-text\">Previous page</span><span aria-hidden=\"true\">&lsaquo;</span></a> ",
                link(page - 1)
            ));
        }
        pager.push_str(&format!(
            "<span class=\"paging-input\">{page} of <span class=\"total-pages\">{pages}</span></span>"
        ));
        if page < pages {
            pager.push_str(&format!(
                " <a class=\"next-page button\" href=\"{}\"><span class=\"screen-reader-text\">Next page</span><span aria-hidden=\"true\">&rsaquo;</span></a>",
                link(page + 1)
            ));
        }
        pager.push_str("</span>");
    }
    pager.push_str("</div><br class=\"clear\" /></div>");
    out.push_str(&pager);
    out.push_str("<table class=\"wp-list-table widefat fixed striped table-view-list\"><thead><tr><th scope=\"col\" style=\"width:90px\">Type</th><th scope=\"col\" class=\"column-primary\">Event</th><th scope=\"col\" style=\"width:220px\">Source</th><th scope=\"col\" style=\"width:160px\">Date (UTC)</th></tr></thead><tbody>");
    if events.is_empty() {
        out.push_str("<tr class=\"no-items\"><td colspan=\"4\">No events found.</td></tr>");
    }
    for event in &events {
        out.push_str(&format!(
            "<tr><td><span class=\"wpms-status wpms-status-{}\">{}</span></td><td class=\"column-primary\"><pre class=\"wpms-pre\" style=\"max-height:200px\">{}</pre></td><td>{}</td><td>{}</td></tr>",
            if event.event_type == store::EVENT_ERROR { "failed" } else { "waiting" },
            esc(event.type_label()),
            esc(&event.content),
            esc(&event.initiator),
            esc(&event.created_at),
        ));
    }
    out.push_str("</tbody></table>");
    if total > 0 {
        out.push_str(&format!(
            "<form method=\"post\" action=\"{}\" onsubmit=\"return window.confirm('Delete all debug events?');\">{}<p><button type=\"submit\" name=\"wpms_action\" value=\"clear_debug_events\" class=\"button button-link-delete\">Delete All Events</button></p></form>",
            esc(&page_url(PAGE_TOOLS, "tab=debug-events")),
            nonce_field(cx, NONCE_TOOLS)
        ));
    }
    out
}
