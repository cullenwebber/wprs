//! WP Mail SMTP › Email Log (`admin.php?page=wp-mail-smtp-logs`): a native
//! `WP_List_Table` with search, status/mailer/date filters, bulk delete,
//! pagination and CSV export, plus the single email view with resend and
//! `.eml` export.

use super::{
    NONCE_LOGS, PAGE_LOGS, PAGE_SETTINGS, STYLE, esc, heading, list_param, nonce_failure, notice,
    page_url, verify_nonce,
};
use crate::delivery;
use crate::mailers::api::urlencode;
use crate::mailers::defs::{MAILERS, mailer_title};
use crate::settings;
use crate::store::{self, LogEntry, LogFilter};
use wprs_sdk::{AdminPageRequest, AdminPageResponse, PluginHost};

const PER_PAGE: u64 = 25;

/// CSS class suffix for a status.
pub fn status_class(status: i64) -> &'static str {
    match status {
        store::STATUS_SENT => "sent",
        store::STATUS_DELIVERED => "delivered",
        store::STATUS_WAITING => "waiting",
        _ => "failed",
    }
}

/// Status pill markup.
pub fn status_pill(status: i64) -> String {
    format!(
        "<span class=\"wpms-status wpms-status-{}\">{}</span>",
        status_class(status),
        esc(store::status_label(status))
    )
}

/// Filters from the request query.
pub fn filter_from_request(req: &AdminPageRequest) -> LogFilter {
    let status = match req.get_str("status").as_deref() {
        Some("sent") => Some(store::STATUS_SENT),
        Some("failed") => Some(store::STATUS_FAILED),
        Some("delivered") => Some(store::STATUS_DELIVERED),
        Some("waiting") => Some(store::STATUS_WAITING),
        _ => None,
    };
    LogFilter {
        search: req.get_str("s").unwrap_or_default(),
        status,
        mailer: req.get_str("mailer").filter(|m| !m.is_empty()),
        date_from: req.get_str("date_from").filter(|d| !d.is_empty()),
        date_to: req.get_str("date_to").filter(|d| !d.is_empty()),
        page: req
            .get_str("paged")
            .and_then(|p| p.parse().ok())
            .unwrap_or(1),
        per_page: PER_PAGE,
    }
}

fn filter_query(filter: &LogFilter, status_slug: &str) -> String {
    let mut parts = Vec::new();
    if !filter.search.is_empty() {
        parts.push(format!("s={}", urlencode(&filter.search)));
    }
    if !status_slug.is_empty() {
        parts.push(format!("status={status_slug}"));
    }
    if let Some(m) = &filter.mailer {
        parts.push(format!("mailer={}", urlencode(m)));
    }
    if let Some(d) = &filter.date_from {
        parts.push(format!("date_from={}", urlencode(d)));
    }
    if let Some(d) = &filter.date_to {
        parts.push(format!("date_to={}", urlencode(d)));
    }
    parts.join("&")
}

fn status_slug(filter: &LogFilter) -> &'static str {
    match filter.status {
        Some(store::STATUS_SENT) => "sent",
        Some(store::STATUS_FAILED) => "failed",
        Some(store::STATUS_DELIVERED) => "delivered",
        Some(store::STATUS_WAITING) => "waiting",
        _ => "",
    }
}

fn back_to_list<C: PluginHost>(cx: &mut C, message: &str) -> AdminPageResponse {
    AdminPageResponse::Redirect(
        cx.host_admin_url(&page_url(PAGE_LOGS, &format!("message={message}"))),
    )
}

/// Dispatch GET/POST for the Email Log screen.
pub fn handle<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(e) = store::ensure_tables(cx) {
        return AdminPageResponse::Html(format!(
            "<div class=\"wrap\"><h1>Email Log</h1>{}</div>",
            notice(
                "error",
                &esc(&format!("The email log tables could not be created: {e}"))
            )
        ));
    }
    let email_id: i64 = req
        .param_str("email_id")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    if req.is_post() {
        if !verify_nonce(cx, req, NONCE_LOGS) {
            return nonce_failure();
        }
        match req.post_str("wpms_action").as_deref() {
            Some("resend") => {
                let recipients = req
                    .post_str("resend_to")
                    .map(|v| {
                        v.split(',')
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                    })
                    .filter(|v| !v.is_empty());
                let message = match delivery::resend(cx, email_id, recipients) {
                    Ok(report) if report.sent => "resent",
                    Ok(_) => "resend_failed",
                    Err(_) => "resend_unavailable",
                };
                return AdminPageResponse::Redirect(cx.host_admin_url(&page_url(
                    PAGE_LOGS,
                    &format!("mode=view&email_id={email_id}&message={message}"),
                )));
            }
            Some("delete_all") => {
                let _ = store::clear_logs(cx);
                return back_to_list(cx, "deleted_all");
            }
            _ => {}
        }
    }

    let action = req
        .param_str("action")
        .filter(|a| a != "-1")
        .or_else(|| req.param_str("action2").filter(|a| a != "-1"));
    match action.as_deref() {
        Some("delete") => {
            if !verify_nonce(cx, req, NONCE_LOGS) {
                return nonce_failure();
            }
            let mut ids: Vec<i64> = list_param(req, "log_ids")
                .iter()
                .filter_map(|v| v.parse().ok())
                .collect();
            if email_id > 0 {
                ids.push(email_id);
            }
            let deleted = store::delete_logs(cx, &ids).unwrap_or(0);
            return back_to_list(cx, &format!("deleted_{deleted}"));
        }
        Some("export") => {
            if !verify_nonce(cx, req, NONCE_LOGS) {
                return nonce_failure();
            }
            let format = req.get_str("format").unwrap_or_else(|| "csv".into());
            if format == "eml" {
                return match store::get_log(cx, email_id) {
                    Ok(Some(entry)) => AdminPageResponse::Download {
                        content_type: "message/rfc822".into(),
                        filename: format!("email-{}.eml", entry.id),
                        body: eml(&entry),
                    },
                    _ => AdminPageResponse::Error {
                        status: 404,
                        message: "Email log entry not found.".into(),
                    },
                };
            }
            let mut filter = filter_from_request(req);
            filter.page = 1;
            filter.per_page = 500;
            let mut all = Vec::new();
            while let Ok((rows, total)) = store::list_logs(cx, &filter) {
                let done = rows.is_empty() || (filter.page * filter.per_page) >= total;
                all.extend(rows);
                if done {
                    break;
                }
                filter.page += 1;
            }
            let now = cx.host_now();
            return AdminPageResponse::Download {
                content_type: "text/csv; charset=UTF-8".into(),
                filename: format!(
                    "wp-mail-smtp-email-logs-{}.csv",
                    store::mysql_date(now).get(..10).unwrap_or("export")
                ),
                body: csv(&all).into_bytes(),
            };
        }
        _ => {}
    }

    if req.get_str("mode").as_deref() == Some("view") && email_id > 0 {
        return AdminPageResponse::Html(render_view(cx, req, email_id));
    }
    AdminPageResponse::Html(render_list(cx, req))
}

fn csv_field(value: &str) -> String {
    // Neutralize spreadsheet formula injection.
    let value = if value.starts_with(['=', '+', '-', '@']) {
        format!("'{value}")
    } else {
        value.to_owned()
    };
    format!("\"{}\"", value.replace('"', "\"\""))
}

/// CSV export of log rows.
pub fn csv(entries: &[LogEntry]) -> String {
    let mut out = String::from(
        "ID,Subject,From,To,Cc,Bcc,Status,Mailer,Date Sent,Error,Initiator,Message ID\r\n",
    );
    for e in entries {
        let row = [
            e.id.to_string(),
            e.subject.clone(),
            e.people.from.clone(),
            e.people.to.join(", "),
            e.people.cc.join(", "),
            e.people.bcc.join(", "),
            store::status_label(e.status).to_owned(),
            mailer_title(&e.mailer),
            e.date_sent.clone(),
            e.error_text.clone(),
            e.initiator_name.clone(),
            e.message_id.clone(),
        ];
        out.push_str(
            &row.iter()
                .map(|v| csv_field(v))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push_str("\r\n");
    }
    out
}

/// RFC 5322 `.eml` reconstruction of a logged email.
pub fn eml(entry: &LogEntry) -> Vec<u8> {
    let mut out = String::new();
    let has = |name: &str| {
        entry
            .headers
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case(name))
    };
    let mut lines: Vec<(String, String)> = entry
        .headers
        .iter()
        .filter(|(n, _)| !n.eq_ignore_ascii_case("Content-Transfer-Encoding"))
        .cloned()
        .collect();
    if !has("From") && !entry.people.from.is_empty() {
        lines.insert(0, ("From".into(), entry.people.from.clone()));
    }
    if !has("To") && !entry.people.to.is_empty() {
        lines.push(("To".into(), entry.people.to.join(", ")));
    }
    if !has("Bcc") && !entry.people.bcc.is_empty() {
        lines.push(("Bcc".into(), entry.people.bcc.join(", ")));
    }
    if !has("Subject") {
        lines.push(("Subject".into(), entry.subject.clone()));
    }
    let html = !entry.content_html.is_empty();
    if !has("Content-Type") {
        lines.push((
            "Content-Type".into(),
            format!(
                "{}; charset=UTF-8",
                if html { "text/html" } else { "text/plain" }
            ),
        ));
    }
    lines.push(("Content-Transfer-Encoding".into(), "8bit".into()));
    for (name, value) in &lines {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    let body = if html {
        &entry.content_html
    } else {
        &entry.content_plain
    };
    out.push_str(&body.replace("\r\n", "\n").replace('\n', "\r\n"));
    out.into_bytes()
}

fn list_message(code: &str) -> Option<(String, &'static str)> {
    if let Some(n) = code.strip_prefix("deleted_") {
        if n == "all" {
            return Some(("All email log entries were deleted.".into(), "success"));
        }
        return Some((format!("{n} email log entries were deleted."), "success"));
    }
    match code {
        "resent" => Some(("The email was resent successfully.".into(), "success")),
        "resend_failed" => Some((
            "The email could not be resent. See the new log entry and Tools › Debug Events for details."
                .into(),
            "error",
        )),
        "resend_unavailable" => Some((
            "This email cannot be resent because its content was not logged.".into(),
            "error",
        )),
        _ => None,
    }
}

fn render_list<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> String {
    let filter = filter_from_request(req);
    let current = settings::load(cx);
    let nonce = cx.host_create_nonce(NONCE_LOGS);
    let (entries, total) = store::list_logs(cx, &filter).unwrap_or_default();
    let count_for = |cx: &mut C, status: Option<i64>| {
        let f = LogFilter {
            status,
            per_page: 1,
            page: 1,
            ..Default::default()
        };
        store::list_logs(cx, &f).map(|(_, t)| t).unwrap_or(0)
    };
    let all_count = count_for(cx, None);
    let sent_count = count_for(cx, Some(store::STATUS_SENT));
    let failed_count = count_for(cx, Some(store::STATUS_FAILED));

    let export_url = page_url(
        PAGE_LOGS,
        &format!(
            "action=export&format=csv&_wpnonce={}&{}",
            urlencode(&nonce),
            filter_query(&filter, status_slug(&filter))
        ),
    );
    let mut out = String::with_capacity(32 * 1024);
    out.push_str(STYLE);
    out.push_str("<div class=\"wrap wp-mail-smtp-wrap\">");
    out.push_str(&heading(
        "Email Log",
        &format!(
            "<a href=\"{}\" class=\"page-title-action\">Export CSV</a>",
            esc(&export_url)
        ),
    ));
    if let Some(code) = req.get_str("message")
        && let Some((msg, kind)) = list_message(&code)
    {
        out.push_str(&notice(kind, &esc(&msg)));
    }
    if !current.bool("logs", "enabled") {
        out.push_str(&notice(
            "warning",
            &format!(
                "Email logging is disabled. <a href=\"{}\">Enable it in the Email Log settings</a>.",
                esc(&page_url(PAGE_SETTINGS, "tab=logs"))
            ),
        ));
    }

    // Status views.
    let views = [
        ("", "All", all_count),
        ("sent", "Sent", sent_count),
        ("failed", "Failed", failed_count),
    ];
    let current_status = status_slug(&filter);
    out.push_str(
        "<h2 class=\"screen-reader-text\">Filter email log list</h2><ul class=\"subsubsub\">",
    );
    for (i, (slug, label, count)) in views.iter().enumerate() {
        let url = page_url(
            PAGE_LOGS,
            &if slug.is_empty() {
                String::new()
            } else {
                format!("status={slug}")
            },
        );
        let current = if *slug == current_status {
            " class=\"current\" aria-current=\"page\""
        } else {
            ""
        };
        out.push_str(&format!(
            "<li class=\"{}\"><a href=\"{}\"{current}>{label} <span class=\"count\">({count})</span></a>{}</li>",
            if slug.is_empty() { "all" } else { slug },
            esc(&url),
            if i + 1 < views.len() { " |" } else { "" }
        ));
    }
    out.push_str("</ul>");

    out.push_str(&format!(
        "<form id=\"wp-mail-smtp-logs-filter\" method=\"get\" action=\"admin.php\"><input type=\"hidden\" name=\"page\" value=\"{PAGE_LOGS}\" /><input type=\"hidden\" name=\"_wpnonce\" value=\"{}\" />",
        esc(&nonce)
    ));
    if !current_status.is_empty() {
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"status\" value=\"{current_status}\" />"
        ));
    }
    out.push_str(&format!(
        "<p class=\"search-box\"><label class=\"screen-reader-text\" for=\"wpms-log-search-input\">Search Emails:</label><input type=\"search\" id=\"wpms-log-search-input\" name=\"s\" value=\"{}\" /><input type=\"submit\" id=\"search-submit\" class=\"button\" value=\"Search Emails\" /></p>",
        esc(&filter.search)
    ));
    out.push_str(&tablenav(&filter, total, "top"));
    out.push_str("<table class=\"wp-list-table widefat fixed striped table-view-list\"><thead>");
    out.push_str(&header_row("1"));
    out.push_str("</thead><tbody id=\"the-list\">");
    if entries.is_empty() {
        out.push_str("<tr class=\"no-items\"><td class=\"colspanchange\" colspan=\"7\">No emails found.</td></tr>");
    }
    for entry in &entries {
        out.push_str(&list_row(entry, &nonce));
    }
    out.push_str("</tbody><tfoot>");
    out.push_str(&header_row("2"));
    out.push_str("</tfoot></table>");
    out.push_str(&tablenav(&filter, total, "bottom"));
    out.push_str("</form>");

    if all_count > 0 {
        out.push_str(&format!(
            "<form method=\"post\" action=\"{}\" onsubmit=\"return window.confirm('Are you sure you want to permanently delete all email logs?');\"><input type=\"hidden\" name=\"_wpnonce\" value=\"{}\" /><p><button type=\"submit\" name=\"wpms_action\" value=\"delete_all\" class=\"button button-link-delete\">Delete All Logs</button></p></form>",
            esc(&page_url(PAGE_LOGS, "")),
            esc(&nonce)
        ));
    }
    out.push_str("</div>");
    out
}

fn header_row(suffix: &str) -> String {
    format!(
        "<tr><td id=\"cb\" class=\"manage-column column-cb check-column\"><label class=\"screen-reader-text\" for=\"cb-select-all-{suffix}\">Select All</label><input id=\"cb-select-all-{suffix}\" type=\"checkbox\" /></td><th scope=\"col\" class=\"manage-column column-subject column-primary\">Subject</th><th scope=\"col\" class=\"manage-column column-status\">Status</th><th scope=\"col\" class=\"manage-column column-to\">To</th><th scope=\"col\" class=\"manage-column column-from\">From</th><th scope=\"col\" class=\"manage-column column-mailer\">Mailer</th><th scope=\"col\" class=\"manage-column column-date\">Date Sent</th></tr>"
    )
}

fn list_row(entry: &LogEntry, nonce: &str) -> String {
    let view = page_url(PAGE_LOGS, &format!("mode=view&email_id={}", entry.id));
    let delete = page_url(
        PAGE_LOGS,
        &format!(
            "action=delete&email_id={}&_wpnonce={}",
            entry.id,
            urlencode(nonce)
        ),
    );
    let subject = if entry.subject.is_empty() {
        "(no subject)".to_owned()
    } else {
        entry.subject.clone()
    };
    format!(
        "<tr id=\"email-{id}\"><th scope=\"row\" class=\"check-column\"><label class=\"screen-reader-text\" for=\"cb-select-{id}\">Select {subj}</label><input id=\"cb-select-{id}\" type=\"checkbox\" name=\"log_ids[]\" value=\"{id}\" /></th>\
         <td class=\"subject column-subject has-row-actions column-primary\" data-colname=\"Subject\"><strong><a class=\"row-title\" href=\"{view}\">{subj}</a></strong>\
         <div class=\"row-actions\"><span class=\"view\"><a href=\"{view}\">View</a> | </span><span class=\"delete\"><a class=\"submitdelete\" href=\"{delete}\" onclick=\"return window.confirm('Delete this email log entry?');\">Delete</a></span></div>\
         <button type=\"button\" class=\"toggle-row\"><span class=\"screen-reader-text\">Show more details</span></button></td>\
         <td class=\"status column-status\" data-colname=\"Status\">{status}</td>\
         <td class=\"to column-to\" data-colname=\"To\">{to}</td>\
         <td class=\"from column-from\" data-colname=\"From\">{from}</td>\
         <td class=\"mailer column-mailer\" data-colname=\"Mailer\">{mailer}</td>\
         <td class=\"date column-date\" data-colname=\"Date Sent\">{date}</td></tr>",
        id = entry.id,
        subj = esc(&subject),
        view = esc(&view),
        delete = esc(&delete),
        status = status_pill(entry.status),
        to = esc(&entry.people.to.join(", ")),
        from = esc(&entry.people.from),
        mailer = esc(&mailer_title(&entry.mailer)),
        date = esc(&entry.date_sent),
    )
}

fn tablenav(filter: &LogFilter, total: u64, which: &str) -> String {
    let mut out = format!("<div class=\"tablenav {which}\">");
    let action_name = if which == "top" { "action" } else { "action2" };
    out.push_str(&format!(
        "<div class=\"alignleft actions bulkactions\"><label for=\"bulk-action-selector-{which}\" class=\"screen-reader-text\">Select bulk action</label><select name=\"{action_name}\" id=\"bulk-action-selector-{which}\"><option value=\"-1\">Bulk actions</option><option value=\"delete\">Delete</option></select><input type=\"submit\" class=\"button action\" value=\"Apply\" /></div>"
    ));
    if which == "top" {
        let mut mailers = String::from("<option value=\"\">All mailers</option>");
        for def in MAILERS {
            mailers.push_str(&format!(
                "<option value=\"{}\"{}>{}</option>",
                def.slug,
                if filter.mailer.as_deref() == Some(def.slug) {
                    " selected=\"selected\""
                } else {
                    ""
                },
                esc(def.title)
            ));
        }
        out.push_str(&format!(
            "<div class=\"alignleft actions\"><label for=\"filter-by-mailer\" class=\"screen-reader-text\">Filter by mailer</label><select name=\"mailer\" id=\"filter-by-mailer\">{mailers}</select><label for=\"filter-date-from\" class=\"screen-reader-text\">From date</label><input type=\"date\" id=\"filter-date-from\" name=\"date_from\" value=\"{}\" /><label for=\"filter-date-to\" class=\"screen-reader-text\">To date</label><input type=\"date\" id=\"filter-date-to\" name=\"date_to\" value=\"{}\" /><input type=\"submit\" name=\"filter_action\" class=\"button\" value=\"Filter\" /></div>",
            esc(filter.date_from.as_deref().unwrap_or_default()),
            esc(filter.date_to.as_deref().unwrap_or_default()),
        ));
    }
    let per_page = filter.per_page.max(1);
    let pages = total.div_ceil(per_page).max(1);
    let page = filter.page.clamp(1, pages);
    let base = filter_query(filter, status_slug(filter));
    let link = |p: u64| {
        esc(&page_url(
            PAGE_LOGS,
            &if base.is_empty() {
                format!("paged={p}")
            } else {
                format!("{base}&paged={p}")
            },
        ))
    };
    let nav_button = |enabled: bool, p: u64, class: &str, label: &str, symbol: &str| {
        if enabled {
            format!(
                "<a class=\"{class} button\" href=\"{}\"><span class=\"screen-reader-text\">{label}</span><span aria-hidden=\"true\">{symbol}</span></a> ",
                link(p)
            )
        } else {
            format!(
                "<span class=\"tablenav-pages-navspan button disabled\" aria-hidden=\"true\">{symbol}</span> "
            )
        }
    };
    out.push_str(&format!(
        "<div class=\"tablenav-pages{}\"><span class=\"displaying-num\">{total} {}</span><span class=\"pagination-links\">{}{}<span class=\"screen-reader-text\">Current Page</span><span id=\"table-paging\" class=\"paging-input\"><span class=\"tablenav-paging-text\">{page} of <span class=\"total-pages\">{pages}</span></span></span> {}{}</span></div>",
        if pages <= 1 { " one-page" } else { "" },
        if total == 1 { "item" } else { "items" },
        nav_button(page > 1, 1, "first-page", "First page", "&laquo;"),
        nav_button(page > 1, page.saturating_sub(1).max(1), "prev-page", "Previous page", "&lsaquo;"),
        nav_button(page < pages, (page + 1).min(pages), "next-page", "Next page", "&rsaquo;"),
        nav_button(page < pages, pages, "last-page", "Last page", "&raquo;"),
    ));
    out.push_str("<br class=\"clear\" /></div>");
    out
}

fn render_view<C: PluginHost>(cx: &mut C, req: &AdminPageRequest, id: i64) -> String {
    let nonce = cx.host_create_nonce(NONCE_LOGS);
    let mut out = String::with_capacity(16 * 1024);
    out.push_str(STYLE);
    out.push_str("<div class=\"wrap wp-mail-smtp-wrap\">");
    out.push_str(&heading(
        "Email Details",
        &format!(
            "<a href=\"{}\" class=\"page-title-action\">Back to Email Log</a>",
            esc(&page_url(PAGE_LOGS, ""))
        ),
    ));
    let Some(entry) = store::get_log(cx, id).ok().flatten() else {
        out.push_str(&notice("error", "Email log entry not found."));
        out.push_str("</div>");
        return out;
    };
    if let Some(code) = req.get_str("message")
        && let Some((msg, kind)) = list_message(&code)
    {
        out.push_str(&notice(kind, &esc(&msg)));
    }
    let view = req.get_str("view").unwrap_or_else(|| {
        if !entry.content_html.is_empty() {
            "html".into()
        } else {
            "plain".into()
        }
    });
    let tab = |slug: &str, label: &str| {
        format!(
            "<a href=\"{}\" class=\"nav-tab{}\">{}</a>",
            esc(&page_url(
                PAGE_LOGS,
                &format!("mode=view&email_id={id}&view={slug}")
            )),
            if view == slug { " nav-tab-active" } else { "" },
            esc(label)
        )
    };
    out.push_str("<div id=\"poststuff\"><div id=\"post-body\" class=\"metabox-holder columns-2\"><div id=\"post-body-content\">");
    out.push_str(&format!(
        "<div class=\"postbox\"><div class=\"postbox-header\"><h2 class=\"hndle\">{}</h2></div><div class=\"inside\">",
        esc(if entry.subject.is_empty() {
            "(no subject)"
        } else {
            &entry.subject
        })
    ));
    out.push_str(&format!(
        "<nav class=\"nav-tab-wrapper wp-clearfix\">{}{}{}{}</nav>",
        tab("html", "HTML"),
        tab("plain", "Plain Text"),
        tab("headers", "Headers"),
        tab(
            "attachments",
            &format!("Attachments ({})", entry.attachments)
        ),
    ));
    out.push_str("<div style=\"padding-top:12px\">");
    let no_content = "<p class=\"description\">Email content was not logged. Enable <strong>Log Email Content</strong> in the Email Log settings to store it.</p>";
    match view.as_str() {
        "html" => {
            if entry.content_html.is_empty() && entry.content_plain.is_empty() {
                out.push_str(no_content);
            } else if entry.content_html.is_empty() {
                out.push_str("<p class=\"description\">This email has no HTML version.</p>");
            } else {
                out.push_str(&format!(
                    "<iframe class=\"wpms-preview\" sandbox=\"\" title=\"Email HTML preview\" srcdoc=\"{}\"></iframe>",
                    esc(&entry.content_html)
                ));
            }
        }
        "plain" => {
            if entry.content_plain.is_empty() && entry.content_html.is_empty() {
                out.push_str(no_content);
            } else {
                let text = if entry.content_plain.is_empty() {
                    strip_tags(&entry.content_html)
                } else {
                    entry.content_plain.clone()
                };
                out.push_str(&format!("<pre class=\"wpms-pre\">{}</pre>", esc(&text)));
            }
        }
        "headers" => {
            out.push_str("<table class=\"widefat striped\"><tbody>");
            for (name, value) in &entry.headers {
                out.push_str(&format!(
                    "<tr><th scope=\"row\" style=\"width:200px\"><code>{}</code></th><td>{}</td></tr>",
                    esc(name),
                    esc(value)
                ));
            }
            if entry.headers.is_empty() {
                out.push_str("<tr><td>No headers recorded.</td></tr>");
            }
            out.push_str("</tbody></table>");
        }
        _ => {
            if entry.attachments_meta.is_empty() {
                out.push_str("<p>This email has no attachments.</p>");
            } else {
                out.push_str("<table class=\"widefat striped\"><thead><tr><th>File</th><th>Path</th><th>Size</th></tr></thead><tbody>");
                for a in &entry.attachments_meta {
                    out.push_str(&format!(
                        "<tr><td>{}</td><td><code>{}</code></td><td>{} bytes</td></tr>",
                        esc(&a.filename),
                        esc(&a.path),
                        a.size
                    ));
                }
                out.push_str("</tbody></table>");
            }
        }
    }
    out.push_str("</div></div></div>");
    if !entry.error_text.is_empty() {
        out.push_str(&format!(
            "<div class=\"postbox\"><div class=\"postbox-header\"><h2 class=\"hndle\">Error</h2></div><div class=\"inside\"><pre class=\"wpms-pre\">{}</pre></div></div>",
            esc(&entry.error_text)
        ));
    }
    out.push_str("</div><div id=\"postbox-container-1\" class=\"postbox-container\">");
    let row = |label: &str, value: &str| {
        format!(
            "<tr><th scope=\"row\" style=\"width:90px\">{}</th><td>{}</td></tr>",
            esc(label),
            value
        )
    };
    out.push_str("<div class=\"postbox\"><div class=\"postbox-header\"><h2 class=\"hndle\">Details</h2></div><div class=\"inside\"><table class=\"widefat striped\"><tbody>");
    out.push_str(&row("Status", &status_pill(entry.status)));
    out.push_str(&row("Date", &esc(&entry.date_sent)));
    out.push_str(&row("Mailer", &esc(&mailer_title(&entry.mailer))));
    out.push_str(&row("From", &esc(&entry.people.from)));
    out.push_str(&row("To", &esc(&entry.people.to.join(", "))));
    if !entry.people.cc.is_empty() {
        out.push_str(&row("Cc", &esc(&entry.people.cc.join(", "))));
    }
    if !entry.people.bcc.is_empty() {
        out.push_str(&row("Bcc", &esc(&entry.people.bcc.join(", "))));
    }
    if !entry.people.reply_to.is_empty() {
        out.push_str(&row("Reply-To", &esc(&entry.people.reply_to.join(", "))));
    }
    let source = if entry.initiator_file.is_empty() {
        entry.initiator_name.clone()
    } else {
        format!("{} ({})", entry.initiator_name, entry.initiator_file)
    };
    out.push_str(&row("Source", &esc(&source)));
    if !entry.message_id.is_empty() {
        out.push_str(&row(
            "Message ID",
            &format!("<code>{}</code>", esc(&entry.message_id)),
        ));
    }
    if entry.parent_id > 0 {
        out.push_str(&row(
            "Resent from",
            &format!(
                "<a href=\"{}\">#{}</a>",
                esc(&page_url(
                    PAGE_LOGS,
                    &format!("mode=view&email_id={}", entry.parent_id)
                )),
                entry.parent_id
            ),
        ));
    }
    out.push_str("</tbody></table></div></div>");

    let can_resend = !(entry.content_html.is_empty() && entry.content_plain.is_empty());
    out.push_str("<div class=\"postbox\"><div class=\"postbox-header\"><h2 class=\"hndle\">Actions</h2></div><div class=\"inside\">");
    if can_resend {
        out.push_str(&format!(
            "<form method=\"post\" action=\"{}\"><input type=\"hidden\" name=\"_wpnonce\" value=\"{}\" /><input type=\"hidden\" name=\"email_id\" value=\"{id}\" /><p><label for=\"wpms-resend-to\">Recipients</label><br /><input type=\"text\" id=\"wpms-resend-to\" name=\"resend_to\" class=\"widefat\" value=\"{}\" /></p><p class=\"description\">Separate multiple addresses with commas.</p><p><button type=\"submit\" name=\"wpms_action\" value=\"resend\" class=\"button button-primary\">Resend</button></p></form>",
            esc(&page_url(PAGE_LOGS, "")),
            esc(&nonce),
            esc(&entry.people.to.join(", ")),
        ));
        out.push_str(&format!(
            "<p><a class=\"button\" href=\"{}\">Export .eml</a></p>",
            esc(&page_url(
                PAGE_LOGS,
                &format!(
                    "action=export&format=eml&email_id={id}&_wpnonce={}",
                    urlencode(&nonce)
                )
            ))
        ));
    } else {
        out.push_str("<p class=\"description\">Resend and .eml export need the email content, which was not logged.</p>");
    }
    out.push_str(&format!(
        "<p><a class=\"button-link-delete\" href=\"{}\" onclick=\"return window.confirm('Delete this email log entry?');\">Delete log entry</a></p>",
        esc(&page_url(
            PAGE_LOGS,
            &format!("action=delete&email_id={id}&_wpnonce={}", urlencode(&nonce))
        ))
    ));
    out.push_str("</div></div></div></div><br class=\"clear\" /></div></div>");
    out
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.trim().to_owned()
}
