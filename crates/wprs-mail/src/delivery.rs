//! Delivery override for compiled-in mailer plugins (`phpmailer_init` +
//! `pre_wp_mail` style interception without exposing a PHPMailer object).
//!
//! When the request context installs a delivery handler
//! ([`crate::MailContext::mail_delivery_override`]), `wp_mail()` still runs
//! every core filter (`wp_mail`, `pre_wp_mail`, `wp_mail_from`,
//! `wp_mail_from_name`, `wp_mail_content_type`, `wp_mail_charset`) and
//! assembles the exact PHPMailer message, then hands the structured message
//! plus the raw MIME bytes to the handler instead of the `[mail]` transport.
//! The handler decides whether to send through the default transport, an
//! HTTP API, a different SMTP relay, or not at all.

use crate::phpmailer::{Built, Mode};
use crate::transport::{self, MailConfig};
use std::sync::Arc;

/// One parsed address: `(email, display name)`.
pub type MailAddress = (String, String);

/// A message `wp_mail()` built and is about to deliver.
#[derive(Clone)]
pub struct OutgoingMail {
    pub from_email: String,
    pub from_name: String,
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    pub bcc: Vec<MailAddress>,
    pub reply_to: Vec<MailAddress>,
    pub subject: String,
    pub body: String,
    /// Final `Content-Type` after `wp_mail_content_type` (e.g. `text/html`).
    pub content_type: String,
    pub charset: String,
    /// Custom headers in `wp_mail()` order (excluding From/To/Cc/Bcc/Reply-To/Content-Type).
    pub headers: Vec<(String, String)>,
    /// Attachment paths passed to `wp_mail()`.
    pub attachments: Vec<String>,
    /// SMTP `MAIL FROM` (PHPMailer `Sender`, or `From`).
    pub envelope_from: String,
    /// SMTP `RCPT TO` list (to, cc, bcc).
    pub recipients: Vec<String>,
    /// The fully assembled RFC 5322 message (headers + body) with CRLF line endings.
    pub raw_message: Vec<u8>,
    mode: Mode,
    default_config: Arc<MailConfig>,
}

impl std::fmt::Debug for OutgoingMail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutgoingMail")
            .field("from_email", &self.from_email)
            .field("to", &self.to)
            .field("subject", &self.subject)
            .field("content_type", &self.content_type)
            .finish_non_exhaustive()
    }
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl OutgoingMail {
    /// Build from the PHPMailer state `wp_mail()` assembled.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        mailer: &crate::phpmailer::Mailer,
        headers: &[(Vec<u8>, Vec<u8>)],
        attachments: &[Vec<u8>],
        built: &Built,
        mode: Mode,
        default_config: Arc<MailConfig>,
    ) -> Self {
        let list = |items: &[(Vec<u8>, Vec<u8>)]| -> Vec<MailAddress> {
            items
                .iter()
                .map(|(address, name)| (lossy(address), lossy(name)))
                .collect()
        };
        Self {
            from_email: lossy(&mailer.from),
            from_name: lossy(&mailer.from_name),
            to: list(&mailer.to),
            cc: list(&mailer.cc),
            bcc: list(&mailer.bcc),
            reply_to: list(&mailer.reply_to),
            subject: lossy(&mailer.subject),
            body: lossy(&mailer.body),
            content_type: lossy(&mailer.content_type),
            charset: lossy(&mailer.charset),
            headers: headers
                .iter()
                .filter(|(name, _)| name != b"MIME-Version" && name != b"X-Mailer")
                .map(|(name, value)| (lossy(name), lossy(value)))
                .collect(),
            attachments: attachments
                .iter()
                .filter(|a| !a.is_empty())
                .map(|a| lossy(a))
                .collect(),
            envelope_from: lossy(&built.envelope_from),
            recipients: built.recipients.iter().map(|r| lossy(r)).collect(),
            raw_message: built.message.clone(),
            mode,
            default_config,
        }
    }

    /// Construct a message directly (tests, resend tooling). Delivery through
    /// [`OutgoingMail::send_default`] uses `default_config`.
    pub fn new(default_config: Arc<MailConfig>) -> Self {
        Self {
            from_email: String::new(),
            from_name: String::new(),
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            reply_to: Vec::new(),
            subject: String::new(),
            body: String::new(),
            content_type: "text/plain".into(),
            charset: "UTF-8".into(),
            headers: Vec::new(),
            attachments: Vec::new(),
            envelope_from: String::new(),
            recipients: Vec::new(),
            raw_message: Vec::new(),
            mode: Mode::Smtp,
            default_config,
        }
    }

    /// True when the message body is HTML (`Content-Type: text/html`).
    pub fn is_html(&self) -> bool {
        self.content_type
            .to_ascii_lowercase()
            .starts_with("text/html")
    }

    /// The `[mail]` transport configured in wprs.toml.
    pub fn default_config(&self) -> &Arc<MailConfig> {
        &self.default_config
    }

    /// Deliver through the server's configured `[mail]` transport (log, smtp
    /// or sendmail), exactly as core `wp_mail()` would without an override.
    pub fn send_default(&self) -> Result<(), String> {
        self.send_with_config(&self.default_config)
    }

    /// Deliver the raw message with an explicit transport configuration
    /// (used by plugin SMTP mailers that relay through their own host).
    pub fn send_with_config(&self, config: &MailConfig) -> Result<(), String> {
        let built = Built {
            envelope_from: self.envelope_from.clone().into_bytes(),
            recipients: self
                .recipients
                .iter()
                .map(|r| r.clone().into_bytes())
                .collect(),
            message: self.raw_message.clone(),
        };
        let mode = if config.transport == transport::TransportKind::Sendmail {
            Mode::Sendmail
        } else {
            self.mode
        };
        transport::deliver(config, mode, &built)
    }
}

/// What a delivery handler did with a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryOutcome {
    /// Delivered; `wp_mail()` fires `wp_mail_succeeded` and returns `true`.
    Sent,
    /// Intentionally not sent (e.g. "Do Not Send" or an email control);
    /// `wp_mail()` returns `false` without firing `wp_mail_failed`.
    Suppressed,
}

/// Result of a delivery handler: `Err` is the failure message `wp_mail()`
/// reports through `wp_mail_failed`.
pub type DeliveryResult = Result<DeliveryOutcome, String>;
