//! Dashboard widget: last 7 days of sent/failed emails with quick links.

use super::{PAGE_LOGS, PAGE_REPORTS, PAGE_TOOLS, esc, page_url};
use crate::mailers::defs::mailer_title;
use crate::reports;
use crate::settings;
use wprs_sdk::PluginHost;

/// Widget body HTML.
pub fn render<C: PluginHost>(cx: &mut C) -> String {
    let current = settings::load(cx);
    let counts = reports::recent_counts(cx, 7);
    let mut out = String::from(
        "<style>.wpms-widget-counts{display:grid;grid-template-columns:1fr 1fr;gap:12px;margin-bottom:12px}.wpms-widget-count{border:1px solid #dcdcde;border-radius:4px;padding:10px 12px}.wpms-widget-count strong{display:block;font-size:22px;line-height:1.3}</style>",
    );
    out.push_str(&format!(
        "<p>Mailer: <strong>{}</strong>{}</p>",
        esc(&mailer_title(&current.mailer())),
        if current.bool("general", "do_not_send") {
            " &mdash; <span style=\"color:#b32d2e\">Do Not Send is enabled</span>"
        } else {
            ""
        }
    ));
    out.push_str(&format!(
        "<div class=\"wpms-widget-counts\"><div class=\"wpms-widget-count\"><span>Sent (7 days)</span><strong style=\"color:#007017\">{}</strong></div><div class=\"wpms-widget-count\"><span>Failed (7 days)</span><strong style=\"color:#b32d2e\">{}</strong></div></div>",
        counts.sent, counts.failed
    ));
    if !current.bool("logs", "enabled") {
        out.push_str(
            "<p class=\"description\">Email logging is disabled, so counts are not recorded.</p>",
        );
    }
    out.push_str(&format!(
        "<p><a href=\"{}\" class=\"button button-primary\">Send Test Email</a> <a href=\"{}\" class=\"button\">View Email Log</a> <a href=\"{}\">Email Reports</a></p>",
        esc(&page_url(PAGE_TOOLS, "tab=test")),
        esc(&page_url(PAGE_LOGS, "")),
        esc(&page_url(PAGE_REPORTS, "")),
    ));
    out
}
