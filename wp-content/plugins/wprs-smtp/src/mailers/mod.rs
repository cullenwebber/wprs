//! Mailer implementations: the server transport, SMTP relay and HTTP APIs.

pub mod api;
pub mod defs;
pub mod oauth;
pub mod ses;

use crate::settings::{self, Settings};
use std::sync::Arc;
use wprs_mail::{MailAddress, MailConfig, OutgoingMail, Tls, TransportKind};
use wprs_sdk::{HostHttpRequest, PluginHost};

/// Provider-neutral message used by the API payload builders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Email {
    pub from_email: String,
    pub from_name: String,
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    pub bcc: Vec<MailAddress>,
    pub reply_to: Vec<MailAddress>,
    pub subject: String,
    pub html: Option<String>,
    pub text: Option<String>,
    pub headers: Vec<(String, String)>,
    /// Raw RFC 5322 message (for Gmail and SES raw sends).
    pub raw: Vec<u8>,
}

impl Email {
    /// Build from the message `wp_mail()` assembled.
    pub fn from_outgoing(mail: &OutgoingMail) -> Self {
        let (html, text) = if mail.is_html() {
            (Some(mail.body.clone()), None)
        } else {
            (None, Some(mail.body.clone()))
        };
        Self {
            from_email: mail.from_email.clone(),
            from_name: mail.from_name.clone(),
            to: mail.to.clone(),
            cc: mail.cc.clone(),
            bcc: mail.bcc.clone(),
            reply_to: mail.reply_to.clone(),
            subject: mail.subject.clone(),
            html,
            text,
            headers: mail.headers.clone(),
            raw: mail.raw_message.clone(),
        }
    }
}

/// `[mail]` transport settings for the "Other SMTP" mailer.
pub fn smtp_config<C: PluginHost>(
    cx: &mut C,
    current: &Settings,
    timeout: Option<u64>,
) -> Result<MailConfig, String> {
    let host = current.str("smtp", "host").trim().to_owned();
    if host.is_empty() {
        return Err("SMTP Host is not configured.".into());
    }
    let encryption = current.str("smtp", "encryption").to_ascii_lowercase();
    let autotls = current.bool("smtp", "autotls");
    let tls = match encryption.as_str() {
        "ssl" => Tls::Tls,
        "tls" => Tls::Starttls,
        _ if autotls => Tls::Opportunistic,
        _ => Tls::None,
    };
    let port = u16::try_from(current.int("smtp", "port"))
        .ok()
        .filter(|p| *p > 0);
    let (username, password) = if current.bool("smtp", "auth") {
        let user = current.str("smtp", "user");
        let pass = settings::secret(cx, current, "smtp", "pass");
        (Some(user), Some(pass))
    } else {
        (None, None)
    };
    Ok(MailConfig {
        transport: TransportKind::Smtp,
        host: Some(host),
        port,
        username,
        password,
        tls,
        timeout_seconds: timeout.or(Some(30)),
        ..Default::default()
    })
}

fn http<C: PluginHost>(
    cx: &mut C,
    slug: &str,
    request: HostHttpRequest,
    log: &mut Vec<String>,
) -> Result<Option<String>, String> {
    log.push(format!("Request: {} {}", request.method, request.url));
    let response = cx.host_http_request(&request).map_err(|e| {
        log.push(format!("Transport error: {e}"));
        format!("Could not reach the {} API: {e}", defs::mailer_title(slug))
    })?;
    log.push(format!("Response: HTTP {}", response.status));
    let result = api::parse_response(slug, &response);
    match &result {
        Ok(Some(id)) => log.push(format!("Accepted. Message ID: {id}")),
        Ok(None) => log.push("Accepted.".into()),
        Err(e) => log.push(format!("Rejected: {e}")),
    }
    result
}

fn require(value: String, label: &str, slug: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        Err(format!(
            "{} {label} is not configured.",
            defs::mailer_title(slug)
        ))
    } else {
        Ok(value.trim().to_owned())
    }
}

/// UTC `YYYYMMDDTHHMMSSZ` for `now`.
pub fn amz_date(now: i64) -> String {
    chrono::DateTime::from_timestamp(now, 0)
        .unwrap_or_default()
        .format("%Y%m%dT%H%M%SZ")
        .to_string()
}

/// Deliver `mail` with mailer `slug`. Returns the provider message ID.
/// Each step is appended to `log` (shown by the Email Test diagnostics and
/// stored in debug events); secrets are never written to it.
pub fn deliver<C: PluginHost>(
    cx: &mut C,
    current: &Settings,
    slug: &str,
    mail: &OutgoingMail,
    log: &mut Vec<String>,
) -> Result<Option<String>, String> {
    let slug = defs::normalize_slug(slug);
    log.push(format!("Mailer: {}", defs::mailer_title(slug)));
    let email = Email::from_outgoing(mail);
    let secret = |cx: &mut C, key: &str| settings::secret(cx, current, slug, key);
    match slug {
        "mail" => {
            let transport = match mail.default_config().transport {
                TransportKind::Log => "log",
                TransportKind::Smtp => "smtp",
                TransportKind::Sendmail => "sendmail",
            };
            log.push(format!(
                "Delivering through the server [mail] transport ({transport})."
            ));
            mail.send_default().map(|()| None).inspect_err(|e| {
                log.push(format!("Transport error: {e}"));
            })
        }
        "smtp" => {
            let config = smtp_config(cx, current, None)?;
            log.push(format!(
                "SMTP host: {}:{} (encryption: {}, auto TLS: {}, auth: {})",
                config.host.as_deref().unwrap_or_default(),
                config
                    .port
                    .unwrap_or(if config.tls == Tls::Tls { 465 } else { 587 }),
                current.str("smtp", "encryption"),
                if current.bool("smtp", "autotls") {
                    "on"
                } else {
                    "off"
                },
                match &config.username {
                    Some(user) => format!("on, user {user}"),
                    None => "off".into(),
                }
            ));
            mail.send_with_config(&config)
                .map(|()| {
                    log.push("SMTP server accepted the message.".into());
                    None
                })
                .inspect_err(|e| log.push(format!("SMTP error: {e}")))
        }
        "sendgrid" => {
            let key = require(secret(cx, "api_key"), "API Key", slug)?;
            http(cx, slug, api::sendgrid_request(&email, &key), log)
        }
        "mailgun" => {
            let key = require(secret(cx, "api_key"), "API Key", slug)?;
            let domain = require(current.str(slug, "domain"), "Domain Name", slug)?;
            let region = current.str(slug, "region");
            let req = api::try_mailgun_request(&email, &key, &domain, &region)?;
            http(cx, slug, req, log)
        }
        "postmark" => {
            let key = require(secret(cx, "api_key"), "Server API Token", slug)?;
            let stream = current.str(slug, "message_stream");
            http(cx, slug, api::postmark_request(&email, &key, &stream), log)
        }
        "brevo" => {
            let key = require(secret(cx, "api_key"), "API Key", slug)?;
            http(cx, slug, api::brevo_request(&email, &key), log)
        }
        "resend" => {
            let key = require(secret(cx, "api_key"), "API Key", slug)?;
            http(cx, slug, api::resend_request(&email, &key), log)
        }
        "cloudflare" => {
            let account_id = require(current.str(slug, "account_id"), "Account ID", slug)?;
            if !defs::is_valid_cloudflare_account_id(&account_id) {
                return Err("Cloudflare Email Account ID contains invalid characters.".into());
            }
            let token = require(secret(cx, "api_token"), "API Token", slug)?;
            let req = api::try_cloudflare_request(&email, &account_id, &token)?;
            http(cx, slug, req, log)
        }
        "sparkpost" => {
            let key = require(secret(cx, "api_key"), "API Key", slug)?;
            let region = current.str(slug, "region");
            http(cx, slug, api::sparkpost_request(&email, &key, &region), log)
        }
        "sendlayer" => {
            let key = require(secret(cx, "api_key"), "API Key", slug)?;
            http(cx, slug, api::sendlayer_request(&email, &key), log)
        }
        "amazonses" => {
            let access = require(current.str(slug, "client_id"), "Access Key ID", slug)?;
            let secret_key = require(secret(cx, "client_secret"), "Secret Access Key", slug)?;
            let region = current.str(slug, "region");
            let now = cx.host_now();
            let req = ses::try_ses_request(&email, &access, &secret_key, &region, &amz_date(now))?;
            http(cx, slug, req, log)
        }
        "gmail" => {
            let token = oauth::access_token(cx, current, slug, log)?;
            http(cx, slug, api::gmail_request(&email, &token), log)
        }
        "outlook" => {
            let token = oauth::access_token(cx, current, slug, log)?;
            http(cx, slug, api::outlook_request(&email, &token), log)
        }
        other => Err(format!("Unknown mailer \"{other}\".")),
    }
}

/// An empty message carrying the server transport (for building test mail).
pub fn blank_outgoing(config: Arc<MailConfig>) -> OutgoingMail {
    OutgoingMail::new(config)
}
