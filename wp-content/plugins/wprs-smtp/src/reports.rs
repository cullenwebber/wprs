//! Email Reports: sent/failed statistics by day, week or month, top subjects
//! and mailers, and the weekly Email Summary.

use crate::delivery;
use crate::mailers::defs::mailer_title;
use crate::settings;
use crate::store;
use chrono::{Datelike, Duration, NaiveDate};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use wprs_sdk::PluginHost;

/// Aggregated counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    pub total: u64,
    pub sent: u64,
    pub failed: u64,
}

impl Counts {
    fn add(&mut self, status: i64) {
        self.total += 1;
        if status == store::STATUS_FAILED {
            self.failed += 1;
        } else {
            self.sent += 1;
        }
    }

    /// Delivery success rate (0–100).
    pub fn rate(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            (self.sent as f64) * 100.0 / (self.total as f64)
        }
    }

    pub fn to_json(&self) -> Json {
        json!({
            "total": self.total,
            "sent": self.sent,
            "failed": self.failed,
            "rate": (self.rate() * 10.0).round() / 10.0,
        })
    }
}

/// A built report.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub days: i64,
    pub grouping: String,
    pub totals: Counts,
    /// Chronological buckets `(label, counts)`.
    pub series: Vec<(String, Counts)>,
    /// Subjects sorted by volume.
    pub by_subject: Vec<(String, Counts)>,
    /// Mailers sorted by volume.
    pub by_mailer: Vec<(String, Counts)>,
}

impl Report {
    pub fn to_json(&self) -> Json {
        let pairs = |items: &[(String, Counts)], key: &str| {
            items
                .iter()
                .map(|(label, c)| {
                    let mut v = c.to_json();
                    v[key] = Json::String(label.clone());
                    v
                })
                .collect::<Vec<_>>()
        };
        json!({
            "days": self.days,
            "grouping": self.grouping,
            "totals": self.totals.to_json(),
            "series": pairs(&self.series, "label"),
            "by_subject": pairs(&self.by_subject, "subject"),
            "by_mailer": pairs(&self.by_mailer, "mailer"),
        })
    }
}

fn bucket_key(date: NaiveDate, grouping: &str) -> NaiveDate {
    match grouping {
        "week" => date - Duration::days(i64::from(date.weekday().num_days_from_monday())),
        "month" => NaiveDate::from_ymd_opt(date.year(), date.month(), 1).unwrap_or(date),
        _ => date,
    }
}

fn bucket_label(date: NaiveDate, grouping: &str) -> String {
    match grouping {
        "month" => date.format("%b %Y").to_string(),
        "week" => format!("Week of {}", date.format("%b %-d")),
        _ => date.format("%b %-d").to_string(),
    }
}

/// Build the report for the last `days` days ending `now`.
pub fn build<C: PluginHost>(cx: &mut C, days: i64, grouping: &str) -> Result<Report, String> {
    let days = days.clamp(1, 366);
    let grouping = match grouping {
        "week" | "month" => grouping,
        _ => "day",
    };
    let now = cx.host_now();
    let today = chrono::DateTime::from_timestamp(now, 0)
        .unwrap_or_default()
        .date_naive();
    let start = today - Duration::days(days - 1);
    let since = format!("{} 00:00:00", start.format("%Y-%m-%d"));
    let rows = store::report_rows(cx, &since)?;

    let mut buckets: BTreeMap<NaiveDate, Counts> = BTreeMap::new();
    let mut day = start;
    while day <= today {
        buckets.entry(bucket_key(day, grouping)).or_default();
        day += Duration::days(1);
    }
    let mut totals = Counts::default();
    let mut subjects: BTreeMap<String, Counts> = BTreeMap::new();
    let mut mailers: BTreeMap<String, Counts> = BTreeMap::new();
    for (date_sent, status, mailer, subject) in rows {
        let Ok(dt) = chrono::NaiveDateTime::parse_from_str(&date_sent, "%Y-%m-%d %H:%M:%S") else {
            continue;
        };
        totals.add(status);
        buckets
            .entry(bucket_key(dt.date(), grouping))
            .or_default()
            .add(status);
        subjects.entry(subject).or_default().add(status);
        mailers
            .entry(mailer_title(&mailer))
            .or_default()
            .add(status);
    }
    let sort = |map: BTreeMap<String, Counts>| {
        let mut v: Vec<(String, Counts)> = map.into_iter().collect();
        v.sort_by(|a, b| b.1.total.cmp(&a.1.total).then(a.0.cmp(&b.0)));
        v
    };
    Ok(Report {
        days,
        grouping: grouping.to_owned(),
        totals,
        series: buckets
            .into_iter()
            .map(|(d, c)| (bucket_label(d, grouping), c))
            .collect(),
        by_subject: sort(subjects),
        by_mailer: sort(mailers),
    })
}

/// Counts for the last `days` days.
pub fn recent_counts<C: PluginHost>(cx: &mut C, days: i64) -> Counts {
    build(cx, days, "day").map(|r| r.totals).unwrap_or_default()
}

/// Weekly Email Summary HTML body.
pub fn summary_html(site: &str, report: &Report) -> String {
    let esc = delivery::esc;
    let mut rows = String::new();
    for (subject, c) in report.by_subject.iter().take(10) {
        rows.push_str(&format!(
            "<tr><td style=\"padding:6px 8px;border-bottom:1px solid #dcdcde;\">{}</td><td style=\"padding:6px 8px;border-bottom:1px solid #dcdcde;text-align:right;\">{}</td><td style=\"padding:6px 8px;border-bottom:1px solid #dcdcde;text-align:right;\">{}</td></tr>",
            esc(subject),
            c.sent,
            c.failed
        ));
    }
    if rows.is_empty() {
        rows.push_str("<tr><td colspan=\"3\" style=\"padding:6px 8px;\">No emails were sent this week.</td></tr>");
    }
    format!(
        "<!doctype html><html><body style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;color:#1d2327;\">\
         <h1 style=\"font-size:20px;\">Your weekly email summary for {}</h1>\
         <p>Total emails: <strong>{}</strong> &middot; Sent: <strong>{}</strong> &middot; Failed: <strong>{}</strong> &middot; Success rate: <strong>{:.1}%</strong></p>\
         <table style=\"border-collapse:collapse;width:100%;max-width:640px;\"><thead><tr>\
         <th style=\"text-align:left;padding:6px 8px;border-bottom:2px solid #1d2327;\">Subject</th>\
         <th style=\"text-align:right;padding:6px 8px;border-bottom:2px solid #1d2327;\">Sent</th>\
         <th style=\"text-align:right;padding:6px 8px;border-bottom:2px solid #1d2327;\">Failed</th></tr></thead><tbody>{rows}</tbody></table>\
         <p style=\"color:#646970;font-size:12px;\">You can disable these summaries under WP Mail SMTP &rsaquo; Settings &rsaquo; Misc.</p>\
         </body></html>",
        esc(site),
        report.totals.total,
        report.totals.sent,
        report.totals.failed,
        report.totals.rate()
    )
}

/// Send the weekly Email Summary to the site admin.
pub fn send_summary<C: PluginHost>(cx: &mut C) -> Result<String, String> {
    let current = settings::load(cx);
    if current.bool("general", "summary_report_email_disabled") {
        return Ok("Email summaries are disabled.".into());
    }
    let admin = cx.host_admin_email();
    if admin.is_empty() {
        return Err("The site has no admin email address.".into());
    }
    let report = build(cx, 7, "day")?;
    let site = cx.host_blog_name();
    let body = summary_html(&site, &report);
    let subject = format!("WPRS Mail SMTP Weekly Email Summary for {site}");
    let sent = delivery::with_initiator("WPRS Mail SMTP", "Email Summary", 0, || {
        cx.host_wp_mail(
            std::slice::from_ref(&admin),
            &subject,
            &body,
            &["Content-Type: text/html; charset=UTF-8".to_owned()],
            &[],
        )
    })?;
    let _ = delivery::take_last_report();
    if sent {
        Ok(format!("Summary sent to {admin}."))
    } else {
        Err("The summary email could not be sent.".into())
    }
}
