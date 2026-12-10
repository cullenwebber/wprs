//! The `wp_mail()` interception pipeline: From overrides, Email Controls,
//! Do Not Send, Smart Routing, Backup Connection failover, email logging,
//! debug events, test emails and resends.

use crate::mailers;
use crate::routing::{classify_core_email, connection_chain};
use crate::settings::{self, Settings};
use crate::store::{self, AttachmentMeta, LogEntry, People};
use serde_json::{Value as Json, json};
use std::cell::RefCell;
use wprs_mail::{DeliveryOutcome, DeliveryResult, MailAddress, OutgoingMail};
use wprs_php::Value;
use wprs_sdk::PluginHost;

/// One delivery attempt through one mailer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attempt {
    pub mailer: String,
    pub ok: bool,
    pub error: String,
    pub message_id: String,
    /// Step-by-step diagnostic lines (no secrets).
    pub log: Vec<String>,
}

/// Outcome of the most recent message handled on this thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeliveryReport {
    pub sent: bool,
    /// Why the message was intentionally not sent (Do Not Send, an Email Control).
    pub suppressed: Option<String>,
    pub attempts: Vec<Attempt>,
    pub log_id: Option<i64>,
    pub subject: String,
    pub to: Vec<String>,
}

impl DeliveryReport {
    /// The mailer that delivered the message (or the last one tried).
    pub fn mailer_used(&self) -> String {
        self.attempts
            .iter()
            .find(|a| a.ok)
            .or_else(|| self.attempts.last())
            .map(|a| a.mailer.clone())
            .unwrap_or_default()
    }

    /// Final error text (empty on success).
    pub fn error(&self) -> String {
        if self.sent {
            return String::new();
        }
        self.attempts
            .iter()
            .map(|a| format!("{}: {}", mailers::defs::mailer_title(&a.mailer), a.error))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn to_json(&self) -> Json {
        json!({
            "sent": self.sent,
            "suppressed": self.suppressed,
            "mailer": self.mailer_used(),
            "log_id": self.log_id,
            "error": self.error(),
            "attempts": self.attempts.iter().map(|a| json!({
                "mailer": a.mailer,
                "ok": a.ok,
                "error": a.error,
                "message_id": a.message_id,
                "log": a.log,
            })).collect::<Vec<_>>(),
        })
    }
}

thread_local! {
    static INITIATOR: RefCell<Option<(String, String, i64)>> = const { RefCell::new(None) };
    static LAST_REPORT: RefCell<Option<DeliveryReport>> = const { RefCell::new(None) };
}

/// Run `f` with the email log initiator (and resend parent ID) set.
pub fn with_initiator<R>(name: &str, file: &str, parent_id: i64, f: impl FnOnce() -> R) -> R {
    let previous =
        INITIATOR.with(|i| i.replace(Some((name.to_owned(), file.to_owned(), parent_id))));
    let result = f();
    INITIATOR.with(|i| *i.borrow_mut() = previous);
    result
}

/// Take the report of the last message handled on this thread.
pub fn take_last_report() -> Option<DeliveryReport> {
    LAST_REPORT.with(|r| r.borrow_mut().take())
}

fn store_report(report: DeliveryReport) {
    LAST_REPORT.with(|r| *r.borrow_mut() = Some(report));
}

fn host_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = if host.starts_with('[') {
        host
    } else {
        host.split(':').next().unwrap_or(host)
    };
    host.to_ascii_lowercase()
}

/// `wordpress@<site host without www.>` (wp_mail's default From address).
pub fn default_from_email<C: PluginHost>(cx: &mut C) -> String {
    let host = host_of(&cx.host_site_url());
    format!("wordpress@{}", host.strip_prefix("www.").unwrap_or(&host))
}

/// `wp_mail_from` filter (upstream `Processor::filter_mail_from_email`).
pub fn filter_from_email<C: PluginHost>(cx: &mut C, current: &str) -> String {
    let settings = settings::load(cx);
    filter_from_email_with_settings(cx, &settings, current)
}

fn filter_from_email_with_settings<C: PluginHost>(
    cx: &mut C,
    settings: &Settings,
    current: &str,
) -> String {
    let from = settings.str("mail", "from_email");
    if from.trim().is_empty() || !from.contains('@') {
        return current.to_owned();
    }
    if settings.bool("mail", "from_email_force") {
        return from;
    }
    if current.eq_ignore_ascii_case(&default_from_email(cx)) || current.is_empty() {
        return from;
    }
    current.to_owned()
}

/// `wp_mail_from_name` filter (upstream `Processor::filter_mail_from_name`).
pub fn filter_from_name<C: PluginHost>(cx: &mut C, current: &str) -> String {
    let settings = settings::load(cx);
    filter_from_name_with_settings(&settings, current)
}

fn filter_from_name_with_settings(settings: &Settings, current: &str) -> String {
    let name = settings.str("mail", "from_name");
    if name.trim().is_empty() {
        return current.to_owned();
    }
    if settings.bool("mail", "from_name_force") {
        return name;
    }
    if matches!(current, "WordPress" | "WPRS" | "") {
        return name;
    }
    current.to_owned()
}

/// Rewrite the `From:` header inside a raw RFC 5322 message while preserving
/// all other headers and the body bytes verbatim.
fn rewrite_raw_from_header(raw: &mut Vec<u8>, from_email: &str, from_name: &str) {
    if raw.is_empty() {
        return;
    }
    let clean_email: String = from_email
        .chars()
        .filter(|&c| c != '\r' && c != '\n')
        .collect();
    let clean_name: String = from_name
        .chars()
        .filter(|&c| c != '\r' && c != '\n')
        .collect();
    let formatted = mailers::api::format_address(&(clean_email, clean_name));

    let (head, body, eol): (&[u8], Option<&[u8]>, &[u8]) =
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            (&raw[..pos], Some(&raw[pos + 4..]), b"\r\n")
        } else if let Some(pos) = raw.windows(2).position(|w| w == b"\n\n") {
            (&raw[..pos], Some(&raw[pos + 2..]), b"\n")
        } else {
            let eol = if raw.windows(2).any(|w| w == b"\r\n") {
                b"\r\n".as_slice()
            } else {
                b"\n".as_slice()
            };
            (raw.as_slice(), None, eol)
        };

    let mut out = Vec::with_capacity(raw.len() + formatted.len() + 8);
    let mut replaced = false;
    let mut skipping_from = false;

    for raw_line in head.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if skipping_from && matches!(line.first(), Some(b' ' | b'\t')) {
            continue;
        }
        skipping_from = false;
        if line.len() >= 5 && line[..5].eq_ignore_ascii_case(b"from:") {
            if !replaced {
                out.extend_from_slice(b"From: ");
                out.extend_from_slice(formatted.as_bytes());
                out.extend_from_slice(eol);
                replaced = true;
            }
            skipping_from = true;
            continue;
        }
        out.extend_from_slice(line);
        out.extend_from_slice(eol);
    }

    if !replaced {
        let mut with_from = Vec::with_capacity(out.len() + formatted.len() + 8);
        with_from.extend_from_slice(b"From: ");
        with_from.extend_from_slice(formatted.as_bytes());
        with_from.extend_from_slice(eol);
        with_from.extend_from_slice(&out);
        out = with_from;
    }

    if let Some(body) = body {
        out.extend_from_slice(eol);
        out.extend_from_slice(body);
    }

    *raw = out;
}

/// Header block of the raw message as `(name, value)` pairs (folded lines joined).
pub fn raw_headers(raw: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(raw);
    let head = text
        .split("\r\n\r\n")
        .next()
        .unwrap_or_default()
        .split("\n\n")
        .next()
        .unwrap_or_default()
        .to_owned();
    let mut out: Vec<(String, String)> = Vec::new();
    for line in head.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with([' ', '\t']) {
            if let Some(last) = out.last_mut() {
                last.1.push(' ');
                last.1.push_str(line.trim());
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            out.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    out
}

fn address_list(list: &[MailAddress]) -> Vec<String> {
    list.iter().map(mailers::api::format_address).collect()
}

fn attachment_meta(paths: &[String]) -> Vec<AttachmentMeta> {
    paths
        .iter()
        .map(|p| AttachmentMeta {
            path: p.clone(),
            filename: std::path::Path::new(p)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.clone()),
            size: std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
        })
        .collect()
}

fn debug_initiator() -> String {
    INITIATOR
        .with(|i| i.borrow().clone())
        .map(|(name, file, _)| {
            if file.is_empty() {
                name
            } else {
                format!("{name} ({file})")
            }
        })
        .unwrap_or_else(|| "WPRS Core".into())
}

/// The installed `wp_mail()` delivery handler.
pub fn handle_mail<C: PluginHost>(cx: &mut C, mail: &OutgoingMail) -> DeliveryResult {
    let settings = settings::load(cx);
    let mut report = DeliveryReport {
        subject: mail.subject.clone(),
        to: mail.to.iter().map(|(e, _)| e.clone()).collect(),
        ..Default::default()
    };

    // Test emails bypass Do Not Send and Email Controls (as upstream).
    let is_test = INITIATOR.with(|i| {
        i.borrow()
            .as_ref()
            .is_some_and(|(_, file, _)| file == "Email Test")
    });

    // Email Controls: suppress disabled core notifications.
    let blogname = cx.host_blog_name();
    let admin_email = cx.host_admin_email();
    if !is_test
        && let Some(control) =
            classify_core_email(&mail.subject, &blogname, &report.to, &admin_email)
        && settings.bool("control", control)
    {
        let reason = format!("Blocked by Email Controls ({control}).");
        if settings.bool("debug_events", "email_debug") {
            let _ = store::add_debug_event(
                cx,
                &format!("{reason} Subject: {}", mail.subject),
                &debug_initiator(),
                store::EVENT_DEBUG,
            );
        }
        report.suppressed = Some(reason);
        store_report(report);
        return Ok(DeliveryOutcome::Suppressed);
    }

    // Do Not Send.
    if !is_test && settings.bool("general", "do_not_send") {
        let reason = "Email sending is disabled (Do Not Send).".to_owned();
        if settings.bool("debug_events", "email_debug") {
            let _ = store::add_debug_event(
                cx,
                &format!("{reason} Subject: {}", mail.subject),
                &debug_initiator(),
                store::EVENT_DEBUG,
            );
        }
        report.suppressed = Some(reason);
        store_report(report);
        return Ok(DeliveryOutcome::Suppressed);
    }

    // Apply From Email / From Name overrides (after any user-registered
    // `wp_mail_from` / `wp_mail_from_name` filters already ran in `wp_mail()`),
    // reusing the single `settings::load(cx)` above.
    let mut mail = mail.clone();
    let new_from_email = filter_from_email_with_settings(cx, &settings, &mail.from_email);
    let new_from_name = filter_from_name_with_settings(&settings, &mail.from_name);
    if new_from_email != mail.from_email || new_from_name != mail.from_name {
        if mail.envelope_from.is_empty()
            || mail.envelope_from.eq_ignore_ascii_case(&mail.from_email)
        {
            mail.envelope_from = new_from_email.clone();
        }
        mail.from_email = new_from_email;
        mail.from_name = new_from_name;
        rewrite_raw_from_header(&mut mail.raw_message, &mail.from_email, &mail.from_name);
    }

    // Return-Path: envelope sender matches the From address.
    if settings.bool("mail", "return_path") {
        mail.envelope_from = mail.from_email.clone();
    }

    for slug in connection_chain(&settings, &mail) {
        let mut log = Vec::new();
        let result = mailers::deliver(cx, &settings, &slug, &mail, &mut log);
        let attempt = match result {
            Ok(id) => Attempt {
                mailer: slug.clone(),
                ok: true,
                message_id: id.unwrap_or_default(),
                log,
                ..Default::default()
            },
            Err(error) => Attempt {
                mailer: slug.clone(),
                ok: false,
                error,
                log,
                ..Default::default()
            },
        };
        let ok = attempt.ok;
        if !ok {
            let _ = store::add_debug_event(
                cx,
                &format!("{}\n\n{}", attempt.error, attempt.log.join("\n")),
                &debug_initiator(),
                store::EVENT_ERROR,
            );
        } else if settings.bool("debug_events", "email_debug") {
            let _ = store::add_debug_event(
                cx,
                &attempt.log.join("\n"),
                &debug_initiator(),
                store::EVENT_DEBUG,
            );
        }
        report.attempts.push(attempt);
        if ok {
            report.sent = true;
            break;
        }
    }

    if settings.bool("logs", "enabled") {
        report.log_id = log_email(cx, &settings, &mail, &report).ok();
    }

    let error = report.error();
    let sent = report.sent;
    store_report(report);
    if sent {
        Ok(DeliveryOutcome::Sent)
    } else {
        Err(error)
    }
}

fn log_email<C: PluginHost>(
    cx: &mut C,
    settings: &Settings,
    mail: &OutgoingMail,
    report: &DeliveryReport,
) -> Result<i64, String> {
    let (initiator_name, initiator_file, parent_id) = INITIATOR
        .with(|i| i.borrow().clone())
        .unwrap_or_else(|| ("WPRS Core".into(), String::new(), 0));
    let with_content = settings.bool("logs", "log_email_content");
    let (plain, html) = if !with_content {
        (String::new(), String::new())
    } else if mail.is_html() {
        (String::new(), mail.body.clone())
    } else {
        (mail.body.clone(), String::new())
    };
    let now = cx.host_now();
    let attachments = attachment_meta(&mail.attachments);
    let entry = LogEntry {
        message_id: report
            .attempts
            .iter()
            .find(|a| a.ok)
            .map(|a| a.message_id.clone())
            .unwrap_or_default(),
        subject: mail.subject.clone(),
        people: People {
            from: mailers::api::format_address(&(mail.from_email.clone(), mail.from_name.clone())),
            to: address_list(&mail.to),
            cc: address_list(&mail.cc),
            bcc: address_list(&mail.bcc),
            reply_to: address_list(&mail.reply_to),
        },
        headers: raw_headers(&mail.raw_message),
        error_text: report.error(),
        content_plain: plain,
        content_html: html,
        status: if report.sent {
            store::STATUS_SENT
        } else {
            store::STATUS_FAILED
        },
        date_sent: store::mysql_date(now),
        mailer: report.mailer_used(),
        attachments: attachments.len() as i64,
        attachments_meta: attachments,
        initiator_name,
        initiator_file,
        parent_id,
        ..Default::default()
    };
    store::insert_log(cx, &entry)
}

/// Result of an Email Test.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestResult {
    pub sent: bool,
    pub report: Option<DeliveryReport>,
    /// Error raised before delivery (invalid address, wp_mail refusal).
    pub error: String,
}

impl TestResult {
    /// Full diagnostic text for the Email Test screen and WP-CLI.
    pub fn diagnostics(&self) -> String {
        let mut out = Vec::new();
        if !self.error.is_empty() {
            out.push(format!("Error: {}", self.error));
        }
        if let Some(report) = &self.report {
            if let Some(reason) = &report.suppressed {
                out.push(reason.clone());
            }
            for (i, attempt) in report.attempts.iter().enumerate() {
                out.push(format!(
                    "Attempt {} — {}: {}",
                    i + 1,
                    mailers::defs::mailer_title(&attempt.mailer),
                    if attempt.ok { "success" } else { "failed" }
                ));
                for line in &attempt.log {
                    out.push(format!("  {line}"));
                }
                if !attempt.ok {
                    out.push(format!("  Error: {}", attempt.error));
                }
            }
            if let Some(id) = report.log_id {
                out.push(format!("Email log entry #{id}"));
            }
        }
        out.join("\n")
    }

    /// Troubleshooting hints derived from the error text.
    pub fn suggestions(&self) -> Vec<&'static str> {
        let text = format!(
            "{} {}",
            self.error,
            self.report
                .as_ref()
                .map(DeliveryReport::error)
                .unwrap_or_default()
        )
        .to_ascii_lowercase();
        let mut out = Vec::new();
        if text.contains("could not connect") || text.contains("connection") {
            out.push("Confirm the SMTP host and port, and that your host allows outbound connections on that port.");
            out.push("Try a different encryption type: TLS on port 587 or SSL on port 465.");
        }
        if text.contains("auth") || text.contains("535") || text.contains("401") {
            out.push(
                "Double-check the username, password or API key. Re-generate the key if unsure.",
            );
        }
        if text.contains("403") || text.contains("forbidden") || text.contains("not verified") {
            out.push("Verify the From Email domain/sender with your provider, and check the key's permissions.");
        }
        if text.contains("not configured") || text.contains("not connected") {
            out.push("Complete the mailer settings on the Settings > General tab and save.");
        }
        if text.contains("certificate") || text.contains("tls") || text.contains("ssl") {
            out.push(
                "Disable Auto TLS or switch encryption if the server's TLS certificate is invalid.",
            );
        }
        if out.is_empty() && !self.sent {
            out.push(
                "Enable Debug Email Sending under Settings > Misc and review Tools > Debug Events.",
            );
        }
        out
    }
}

/// Send the Email Test message.
pub fn send_test_email<C: PluginHost>(cx: &mut C, to: &str, html: bool) -> TestResult {
    let to = to.trim();
    if to.is_empty() || !to.contains('@') {
        return TestResult {
            error: "Please enter a valid email address in the Send To field.".into(),
            ..Default::default()
        };
    }
    let site = cx.host_blog_name();
    let site = if site.is_empty() { "WPRS".into() } else { site };
    let subject = format!("WPRS Mail SMTP: Test Email to {to}");
    let (body, headers) = if html {
        (
            format!(
                "<!doctype html><html><body style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;color:#1d2327;\">\
                 <h1 style=\"font-size:20px;\">Congrats, test email was sent successfully!</h1>\
                 <p>Thank you for using WPRS Mail SMTP on <strong>{}</strong>. This HTML test email confirms your mailer is configured correctly.</p>\
                 </body></html>",
                esc(&site)
            ),
            vec!["Content-Type: text/html; charset=UTF-8".to_owned()],
        )
    } else {
        (
            format!(
                "Congrats, test email was sent successfully!\n\nThank you for using WPRS Mail SMTP on {site}. This plain text test email confirms your mailer is configured correctly."
            ),
            Vec::new(),
        )
    };
    let _ = take_last_report();
    let result = with_initiator("WPRS Mail SMTP", "Email Test", 0, || {
        cx.host_wp_mail(&[to.to_owned()], &subject, &body, &headers, &[])
    });
    let report = take_last_report();
    match result {
        Ok(sent) => TestResult {
            sent,
            report,
            error: String::new(),
        },
        Err(error) => TestResult {
            sent: false,
            report,
            error,
        },
    }
}

/// Resend a logged email (requires logged content). Returns the delivery report.
pub fn resend<C: PluginHost>(
    cx: &mut C,
    id: i64,
    recipients: Option<Vec<String>>,
) -> Result<DeliveryReport, String> {
    let entry = store::get_log(cx, id)?.ok_or("Email log entry not found.")?;
    if entry.content_plain.is_empty() && entry.content_html.is_empty() {
        return Err(
            "This email cannot be resent because its content was not logged. Enable \"Log Email Content\" to resend future emails."
                .into(),
        );
    }
    let mut headers = Vec::new();
    if !entry.people.from.is_empty() {
        headers.push(format!("From: {}", entry.people.from));
    }
    let to = recipients.unwrap_or_else(|| entry.people.to.clone());
    if recipients_empty(&to) {
        return Err("No recipients to resend to.".into());
    }
    if !entry.people.cc.is_empty() {
        headers.push(format!("Cc: {}", entry.people.cc.join(", ")));
    }
    if !entry.people.bcc.is_empty() {
        headers.push(format!("Bcc: {}", entry.people.bcc.join(", ")));
    }
    if !entry.people.reply_to.is_empty() {
        headers.push(format!("Reply-To: {}", entry.people.reply_to.join(", ")));
    }
    let body = if entry.content_html.is_empty() {
        entry.content_plain.clone()
    } else {
        headers.push("Content-Type: text/html; charset=UTF-8".into());
        entry.content_html.clone()
    };
    let _ = take_last_report();
    let result = with_initiator("WPRS Mail SMTP", "Resend", entry.id, || {
        cx.host_wp_mail(&to, &entry.subject, &body, &headers, &[])
    });
    let report = take_last_report().unwrap_or_default();
    match result {
        Ok(_) => Ok(report),
        Err(e) => Err(e),
    }
}

fn recipients_empty(list: &[String]) -> bool {
    list.iter().all(|r| r.trim().is_empty())
}

/// `wp_mail_from` / `wp_mail_from_name` filter values as PHP strings.
pub fn php_string(value: &[Value]) -> String {
    match value.first() {
        Some(Value::String(s)) => String::from_utf8_lossy(s).into_owned(),
        Some(other) => String::from_utf8_lossy(&other.to_string_bytes()).into_owned(),
        None => String::new(),
    }
}

/// Minimal HTML escaping.
pub fn esc(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}
