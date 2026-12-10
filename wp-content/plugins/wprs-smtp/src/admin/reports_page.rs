//! WP Mail SMTP › Email Reports (`admin.php?page=wp-mail-smtp-reports`).

use super::{PAGE_REPORTS, PAGE_SETTINGS, STYLE, esc, heading, notice, page_url};
use crate::reports::{self, Counts, Report};
use crate::settings;
use wprs_sdk::{AdminPageRequest, AdminPageResponse, PluginHost};

const PERIODS: &[(i64, &str)] = &[
    (7, "Last 7 days"),
    (14, "Last 14 days"),
    (30, "Last 30 days"),
    (90, "Last 90 days"),
    (365, "Last 12 months"),
];
const GROUPINGS: &[(&str, &str)] = &[("day", "Daily"), ("week", "Weekly"), ("month", "Monthly")];

/// Render the reports screen.
pub fn handle<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    let days = req
        .get_str("period")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|d| PERIODS.iter().any(|(p, _)| p == d))
        .unwrap_or(30);
    let grouping = req
        .get_str("grouping")
        .filter(|g| GROUPINGS.iter().any(|(s, _)| s == g))
        .unwrap_or_else(|| {
            if days > 90 {
                "month".into()
            } else {
                "day".into()
            }
        });
    let current = settings::load(cx);
    let mut out = String::with_capacity(16 * 1024);
    out.push_str(STYLE);
    out.push_str("<div class=\"wrap wp-mail-smtp-wrap\">");
    out.push_str(&heading("Email Reports", ""));
    let report = match reports::build(cx, days, &grouping) {
        Ok(r) => r,
        Err(e) => {
            out.push_str(&notice(
                "error",
                &esc(&format!("Could not load reports: {e}")),
            ));
            out.push_str("</div>");
            return AdminPageResponse::Html(out);
        }
    };
    if !current.bool("logs", "enabled") {
        out.push_str(&notice(
            "info",
            &format!(
                "Reports are built from the email log, which is disabled. <a href=\"{}\">Enable email logging</a>.",
                esc(&page_url(PAGE_SETTINGS, "tab=logs"))
            ),
        ));
    }

    // Period form.
    out.push_str(&format!(
        "<form method=\"get\" action=\"admin.php\" class=\"wpms-report-filter\"><input type=\"hidden\" name=\"page\" value=\"{PAGE_REPORTS}\" /><div class=\"tablenav top\"><div class=\"alignleft actions\"><label for=\"wpms-period\" class=\"screen-reader-text\">Period</label><select name=\"period\" id=\"wpms-period\">"
    ));
    for (d, label) in PERIODS {
        out.push_str(&format!(
            "<option value=\"{d}\"{}>{}</option>",
            if *d == days {
                " selected=\"selected\""
            } else {
                ""
            },
            esc(label)
        ));
    }
    out.push_str("</select><label for=\"wpms-grouping\" class=\"screen-reader-text\">Group by</label><select name=\"grouping\" id=\"wpms-grouping\">");
    for (g, label) in GROUPINGS {
        out.push_str(&format!(
            "<option value=\"{g}\"{}>{}</option>",
            if *g == grouping {
                " selected=\"selected\""
            } else {
                ""
            },
            esc(label)
        ));
    }
    out.push_str("</select><input type=\"submit\" class=\"button\" value=\"Apply\" /></div><br class=\"clear\" /></div></form>");

    out.push_str(&kpis(&report.totals));
    out.push_str(&format!(
        "<div class=\"postbox\"><div class=\"postbox-header\"><h2 class=\"hndle\">Emails over time</h2></div><div class=\"inside\">{}<div class=\"wpms-chart-legend\"><span class=\"wpms-legend-sent\">Sent</span><span class=\"wpms-legend-failed\">Failed</span></div></div></div>",
        chart_svg(&report)
    ));
    out.push_str(&breakdown_table(
        "Top subjects",
        "Subject",
        &report.by_subject,
    ));
    out.push_str(&breakdown_table("By mailer", "Mailer", &report.by_mailer));
    out.push_str(&format!(
        "<p class=\"description\">The weekly email summary is {}. <a href=\"{}\">Change in Misc settings</a>.</p>",
        if current.bool("general", "summary_report_email_disabled") {
            "disabled"
        } else {
            "enabled"
        },
        esc(&page_url(PAGE_SETTINGS, "tab=misc"))
    ));
    out.push_str("</div>");
    AdminPageResponse::Html(out)
}

/// KPI postboxes.
pub fn kpis(totals: &Counts) -> String {
    let card = |label: &str, value: String, class: &str| {
        format!(
            "<div class=\"postbox\"><div class=\"inside\"><div class=\"wpms-kpi-label\">{}</div><div class=\"wpms-kpi-value{class}\">{}</div></div></div>",
            esc(label),
            esc(&value)
        )
    };
    format!(
        "<div class=\"wpms-kpis\">{}{}{}{}</div>",
        card("Total Emails", totals.total.to_string(), ""),
        card("Sent", totals.sent.to_string(), " is-sent"),
        card("Failed", totals.failed.to_string(), " is-failed"),
        card("Success Rate", format!("{:.1}%", totals.rate()), ""),
    )
}

/// Grouped bar chart of sent/failed per bucket (inline SVG).
pub fn chart_svg(report: &Report) -> String {
    let width = 960.0_f64;
    let height = 260.0_f64;
    let left = 40.0;
    let bottom = 32.0;
    let top = 12.0;
    let plot_w = width - left - 12.0;
    let plot_h = height - bottom - top;
    let max = report
        .series
        .iter()
        .map(|(_, c)| c.sent.max(c.failed))
        .max()
        .unwrap_or(0)
        .max(1);
    // Round the axis up to a "nice" number.
    let step = [
        1u64, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2500, 5000, 10_000,
    ]
    .into_iter()
    .find(|s| max.div_ceil(*s) <= 5)
    .unwrap_or(max.div_ceil(5));
    let axis_max = (max.div_ceil(step) * step).max(1);
    let n = report.series.len().max(1) as f64;
    let slot = plot_w / n;
    let bar = (slot * 0.36).clamp(2.0, 28.0);
    let mut svg = format!(
        "<svg class=\"wpms-chart\" viewBox=\"0 0 {width} {height}\" role=\"img\" aria-label=\"Sent and failed emails per period\" xmlns=\"http://www.w3.org/2000/svg\">"
    );
    let mut tick = 0;
    while tick <= axis_max {
        let y = top + plot_h - (tick as f64 / axis_max as f64) * plot_h;
        svg.push_str(&format!(
            "<line x1=\"{left}\" x2=\"{}\" y1=\"{y:.1}\" y2=\"{y:.1}\" stroke=\"#dcdcde\" stroke-width=\"1\" /><text x=\"{}\" y=\"{:.1}\" font-size=\"11\" fill=\"#646970\" text-anchor=\"end\">{tick}</text>",
            left + plot_w,
            left - 6.0,
            y + 4.0
        ));
        tick += step;
    }
    let label_every = ((n / 12.0).ceil() as usize).max(1);
    for (i, (label, counts)) in report.series.iter().enumerate() {
        let x0 = left + slot * i as f64 + (slot - bar * 2.0 - 2.0) / 2.0;
        for (j, (value, color, name)) in [
            (counts.sent, "#2271b1", "sent"),
            (counts.failed, "#d63638", "failed"),
        ]
        .iter()
        .enumerate()
        {
            let h = (*value as f64 / axis_max as f64) * plot_h;
            let x = x0 + j as f64 * (bar + 2.0);
            svg.push_str(&format!(
                "<rect x=\"{x:.1}\" y=\"{:.1}\" width=\"{bar:.1}\" height=\"{h:.1}\" rx=\"2\" fill=\"{color}\"><title>{}: {value} {name}</title></rect>",
                top + plot_h - h,
                esc(label)
            ));
        }
        if i % label_every == 0 {
            svg.push_str(&format!(
                "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"11\" fill=\"#646970\" text-anchor=\"middle\">{}</text>",
                left + slot * i as f64 + slot / 2.0,
                height - 10.0,
                esc(label)
            ));
        }
    }
    svg.push_str(&format!(
        "<line x1=\"{left}\" x2=\"{}\" y1=\"{:.1}\" y2=\"{:.1}\" stroke=\"#8c8f94\" stroke-width=\"1\" /></svg>",
        left + plot_w,
        top + plot_h,
        top + plot_h
    ));
    svg
}

fn breakdown_table(title: &str, label: &str, rows: &[(String, Counts)]) -> String {
    let mut out = format!(
        "<h2>{}</h2><table class=\"wp-list-table widefat fixed striped\"><thead><tr><th scope=\"col\" class=\"column-primary\">{}</th><th scope=\"col\">Total</th><th scope=\"col\">Sent</th><th scope=\"col\">Failed</th><th scope=\"col\">Success Rate</th></tr></thead><tbody>",
        esc(title),
        esc(label)
    );
    if rows.is_empty() {
        out.push_str(
            "<tr class=\"no-items\"><td colspan=\"5\">No emails in this period.</td></tr>",
        );
    }
    for (name, c) in rows.iter().take(20) {
        out.push_str(&format!(
            "<tr><td class=\"column-primary\">{}</td><td>{}</td><td>{}</td><td>{}</td><td>{:.1}%</td></tr>",
            esc(if name.is_empty() { "(no subject)" } else { name }),
            c.total,
            c.sent,
            c.failed,
            c.rate()
        ));
    }
    out.push_str("</tbody></table>");
    out
}
