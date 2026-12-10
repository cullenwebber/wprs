//! wp-includes/pluggable.php::wp_mail and the PHPMailer message it builds,
//! delivered by SMTP, a local sendmail binary, or written to a log file
//! (development and the differential harness), per `[mail]` in wprs.toml.
//!
//! Attachments, embedded images and `phpmailer_init` callbacks (which receive
//! the PHPMailer object by reference) are refused explicitly.
#![forbid(unsafe_code)]

pub mod class_pop3;
pub mod class_wp_phpmailer;
pub mod delivery;
pub mod dsn;
mod mailer_mime;
pub mod mailer_obj;
pub mod mailer_send;
mod mailer_tables;
pub mod notify;
pub mod oauth;
pub mod phpmailer;
pub mod phpmailer_lib;
pub mod pop3;
pub mod smtp_state;
pub mod transport;

use phpmailer::{AddError, BuildError, Exception, Mailer, Mode};
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value};

pub use delivery::{DeliveryOutcome, DeliveryResult, MailAddress, OutgoingMail};
pub use transport::{MailConfig, Tls, TransportKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailError {
    /// A wp_mail branch this port does not implement.
    Unsupported(&'static str),
    /// Reading an option or another request service failed.
    Context(String),
}

impl std::fmt::Display for MailError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(what) => write!(f, "not implemented: {what}"),
            Self::Context(what) => write!(f, "mail context error: {what}"),
        }
    }
}
impl std::error::Error for MailError {}

/// The request services wp_mail needs.
pub trait MailContext: HookContext {
    fn mail_config(&self) -> std::sync::Arc<MailConfig>;
    /// network_home_url() on a single site: home_url() after its filters.
    fn network_home_url(&mut self) -> Result<Vec<u8>, MailError>;
    /// get_bloginfo( 'charset' ).
    fn blog_charset(&mut self) -> Result<Vec<u8>, MailError>;
    /// The current Unix time, as the request reads it.
    fn mail_time(&mut self) -> i64;
    /// `$_SERVER['SERVER_NAME']`, for the Message-ID host.
    fn server_name(&self) -> Vec<u8>;
    /// A compiled-in mailer plugin's delivery handler. `None` (the default)
    /// delivers through the `[mail]` transport; `Some` replaces the
    /// transport step with the handler's outcome.
    fn mail_delivery_override(&mut self, _mail: &OutgoingMail) -> Option<DeliveryResult> {
        None
    }
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}
fn text(bytes: &[u8]) -> Value {
    Value::String(bytes.to_vec())
}

/// PHP string conversion for scalar wp_mail arguments.
fn scalar(value: &Value, what: &'static str) -> Result<Vec<u8>, MailError> {
    match value {
        Value::String(v) => Ok(v.clone()),
        Value::Null | Value::Bool(false) => Ok(Vec::new()),
        Value::Bool(true) => Ok(b"1".to_vec()),
        Value::Int(i) => Ok(i.to_string().into_bytes()),
        _ => Err(MailError::Unsupported(what)),
    }
}

fn explode(separator: &[u8], value: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = value;
    while let Some(at) = rest.windows(separator.len()).position(|w| w == separator) {
        out.push(rest[..at].to_vec());
        rest = &rest[at + separator.len()..];
    }
    out.push(rest.to_vec());
    out
}

fn list_values(value: &Value, what: &'static str) -> Result<Vec<Vec<u8>>, MailError> {
    match value {
        Value::Array(list) => list.iter().map(|(_, v)| scalar(v, what)).collect(),
        other => Ok(vec![scalar(other, what)?]),
    }
}

fn crlf_to_lf(value: &[u8]) -> Vec<u8> {
    explode(b"\r\n", value).join(&b"\n"[..])
}

fn to_array(list: &[Vec<u8>]) -> Value {
    let mut array = PhpArray::new();
    for (index, item) in list.iter().enumerate() {
        array.insert(Key::Int(index as i64), text(item));
    }
    Value::Array(array)
}

fn wp_error(message: &[u8], data: PhpArray) -> Value {
    let mut errors = PhpArray::new();
    let mut messages = PhpArray::new();
    messages.insert(Key::Int(0), text(message));
    errors.insert(key("wp_mail_failed"), Value::Array(messages));
    let mut error_data = PhpArray::new();
    error_data.insert(key("wp_mail_failed"), Value::Array(data));
    let mut properties = PhpArray::new();
    properties.insert(key("errors"), Value::Array(errors));
    properties.insert(key("error_data"), Value::Array(error_data));
    properties.insert(key("additional_data"), Value::Array(PhpArray::new()));
    Value::Object {
        class: "WP_Error".into(),
        properties,
    }
}

struct Validate<'a, C>(&'a mut C);
impl<C: HookContext> phpmailer::Validator for Validate<'_, C> {
    fn is_email(&mut self, address: &[u8]) -> bool {
        wprs_formatting::email::is_email(self.0, address).to_bool()
    }
}

/// The parsed headers argument.
#[derive(Default)]
struct Parsed {
    from_name: Option<Vec<u8>>,
    from_email: Option<Vec<u8>>,
    content_type: Option<Vec<u8>>,
    charset: Option<Vec<u8>>,
    cc: Vec<Vec<u8>>,
    bcc: Vec<Vec<u8>>,
    reply_to: Vec<Vec<u8>>,
    /// `$headers[ trim( $name ) ] = trim( $content )`, in PHP array order.
    custom: Vec<(Vec<u8>, Vec<u8>)>,
}

fn stripos(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

fn str_replace_all(value: &[u8], needles: &[&[u8]], with: &[u8]) -> Vec<u8> {
    let mut current = value.to_vec();
    for needle in needles {
        current = explode(needle, &current).join(with);
    }
    current
}

fn trim(value: &[u8]) -> Vec<u8> {
    phpmailer::php_trim(value).to_vec()
}

fn parse_headers(headers: &Value) -> Result<Parsed, MailError> {
    let mut parsed = Parsed::default();
    if !headers.to_bool() {
        return Ok(parsed);
    }
    let lines = match headers {
        Value::Array(_) => list_values(headers, "non-scalar mail headers")?,
        other => explode(
            b"\n",
            &crlf_to_lf(&scalar(other, "non-scalar mail headers")?),
        ),
    };
    for header in lines {
        if !header.contains(&b':') {
            // A bare boundary= line only sets the unused $boundary.
            continue;
        }
        let trimmed = trim(&header);
        let at = trimmed
            .iter()
            .position(|b| *b == b':')
            .unwrap_or(trimmed.len());
        let name = trim(&trimmed[..at]);
        let content = trim(trimmed.get(at + 1..).unwrap_or_default());
        match name.to_ascii_lowercase().as_slice() {
            b"from" => {
                if let Some(bracket) = content.iter().position(|b| *b == b'<') {
                    if bracket > 0 {
                        let from_name: Vec<u8> = content[..bracket]
                            .iter()
                            .copied()
                            .filter(|b| *b != b'"')
                            .collect();
                        parsed.from_name = Some(trim(&from_name));
                    }
                    let email: Vec<u8> = content[bracket + 1..]
                        .iter()
                        .copied()
                        .filter(|b| *b != b'>')
                        .collect();
                    parsed.from_email = Some(trim(&email));
                } else if !content.is_empty() {
                    parsed.from_email = Some(content.clone());
                }
            }
            b"content-type" => {
                if content.contains(&b';') {
                    let parts = explode(b";", &content);
                    let mut content_type = trim(&parts[0]);
                    let charset_content = &parts[1];
                    if stripos(charset_content, b"charset=").is_some() {
                        let raw_cs = trim(&str_replace_all(
                            charset_content,
                            &[b"charset=", b"\""],
                            b"",
                        ));
                        let clean_cs: Vec<u8> = raw_cs
                            .into_iter()
                            .take_while(|&b| !matches!(b, b'\r' | b'\n' | b';' | b' ' | b'\t'))
                            .collect();
                        parsed.charset = Some(clean_cs);
                    } else if stripos(charset_content, b"boundary=").is_some() {
                        let boundary = trim(&str_replace_all(
                            charset_content,
                            &[b"BOUNDARY=", b"boundary=", b"\""],
                            b"",
                        ));
                        parsed.charset = Some(Vec::new());
                        // preg_match( '~^multipart/(\S+)~', ... )
                        if let Some(rest) = content_type.strip_prefix(b"multipart/") {
                            let subtype: Vec<u8> = rest
                                .iter()
                                .copied()
                                .take_while(|b| !b" \t\n\r\x0b\x0c".contains(b))
                                .collect();
                            if !subtype.is_empty() {
                                content_type = [
                                    b"multipart/".as_slice(),
                                    &subtype.to_ascii_lowercase(),
                                    b"; boundary=\"",
                                    &boundary,
                                    b"\"",
                                ]
                                .concat();
                            }
                        }
                    }
                    parsed.content_type = Some(content_type);
                } else if !content.is_empty() {
                    parsed.content_type = Some(content.clone());
                }
            }
            b"cc" => parsed.cc.extend(explode(b",", &content)),
            b"bcc" => parsed.bcc.extend(explode(b",", &content)),
            b"reply-to" => parsed.reply_to.extend(explode(b",", &content)),
            _ => {
                let name = trim(&name);
                if let Some(slot) = parsed.custom.iter_mut().find(|(n, _)| *n == name) {
                    slot.1 = content;
                } else {
                    parsed.custom.push((name, content));
                }
            }
        }
    }
    Ok(parsed)
}

/// `preg_match( '/(.*)<(.+)>/', $address, $matches )`: (name, address).
fn split_recipient(address: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    for line in address.split(|b| *b == b'\n') {
        for lt in (0..line.len()).rev() {
            if line[lt] != b'<' {
                continue;
            }
            if let Some(gt) = line.iter().rposition(|b| *b == b'>')
                && gt >= lt + 2
            {
                return Some((line[..lt].to_vec(), line[lt + 1..gt].to_vec()));
            }
        }
    }
    None
}

/// What wp_mail() returned: PHP's `bool` (or a pre_wp_mail short-circuit).
pub type Sent = Value;

/// pluggable.php::wp_mail( $to, $subject, $message, $headers, $attachments ).
pub fn wp_mail<C: MailContext>(
    ctx: &mut C,
    to: Value,
    subject: Value,
    message: Value,
    headers: Value,
    attachments: Value,
) -> Result<Sent, MailError> {
    if ctx.hooks().has("phpmailer_init", None, None).to_bool() {
        return Err(MailError::Unsupported("phpmailer_init callbacks"));
    }
    let mut atts = PhpArray::new();
    atts.insert(key("to"), to.clone());
    atts.insert(key("subject"), subject.clone());
    atts.insert(key("message"), message.clone());
    atts.insert(key("headers"), headers.clone());
    atts.insert(key("attachments"), attachments.clone());
    atts.insert(key("embeds"), Value::Array(PhpArray::new()));
    let atts = apply_filters(ctx, "wp_mail", Value::Array(atts), &[]);
    let pre = apply_filters(ctx, "pre_wp_mail", Value::Null, std::slice::from_ref(&atts));
    if pre != Value::Null {
        return Ok(pre);
    }
    let atts = match atts {
        Value::Array(atts) => atts,
        _ => return Err(MailError::Unsupported("non-array wp_mail filter results")),
    };
    // isset() is false for null entries.
    let pick = |name: &str, default: Value| match atts.get(&key(name)) {
        Some(Value::Null) | None => default,
        Some(value) => value.clone(),
    };
    let to = pick("to", to);
    let to = match &to {
        Value::Array(_) => list_values(&to, "non-scalar recipients")?,
        other => explode(b",", &scalar(other, "non-scalar recipients")?),
    };
    let subject = scalar(&pick("subject", subject), "non-scalar subjects")?;
    let message = scalar(&pick("message", message), "non-scalar messages")?;
    let headers = pick("headers", headers);
    let attachments = match pick("attachments", attachments) {
        value @ Value::Array(_) => list_values(&value, "non-scalar attachments")?,
        other => explode(
            b"\n",
            &crlf_to_lf(&scalar(&other, "non-scalar attachments")?),
        ),
    };
    let embeds = match pick("embeds", Value::Array(PhpArray::new())) {
        value @ Value::Array(_) => list_values(&value, "non-scalar embeds")?,
        other => explode(b"\n", &crlf_to_lf(&scalar(&other, "non-scalar embeds")?)),
    };
    // addAttachment('') and addEmbeddedImage('') fail and are skipped.
    if attachments.iter().any(|a| !a.is_empty()) {
        return Err(MailError::Unsupported("mail attachments"));
    }
    if embeds.iter().any(|e| !e.is_empty()) {
        return Err(MailError::Unsupported("embedded mail images"));
    }

    let parsed = parse_headers(&headers)?;
    let mut mailer = Mailer::default();
    let from_name = parsed.from_name.clone().unwrap_or_else(|| b"WPRS".to_vec());
    let from_email = match parsed.from_email.clone() {
        Some(email) => email,
        None => {
            let home = ctx.network_home_url()?;
            // wp_parse_url( $url, PHP_URL_HOST ).
            let host = match wprs_formatting::url_parse::wp_parse_url(&home, 1) {
                Value::String(host) => Some(host),
                _ => None,
            };
            let mut email = b"wordpress@".to_vec();
            if let Some(host) = host {
                email.extend_from_slice(host.strip_prefix(b"www.").unwrap_or(&host));
            }
            email
        }
    };
    let from_email = scalar(
        &apply_filters(ctx, "wp_mail_from", text(&from_email), &[]),
        "non-scalar wp_mail_from results",
    )?;
    let from_name = scalar(
        &apply_filters(ctx, "wp_mail_from_name", text(&from_name), &[]),
        "non-scalar wp_mail_from_name results",
    )?;
    let custom_headers = {
        let mut array = PhpArray::new();
        for (name, value) in &parsed.custom {
            array.insert(Key::from_bytes(name.clone()), text(value));
        }
        Value::Array(array)
    };
    let attachments_value = to_array(&attachments);
    let failure_data = |to: &[Vec<u8>]| {
        let mut data = PhpArray::new();
        data.insert(key("to"), to_array(to));
        data.insert(key("subject"), text(&subject));
        data.insert(key("message"), text(&message));
        data.insert(key("headers"), custom_headers.clone());
        data.insert(key("attachments"), attachments_value.clone());
        data
    };
    match mailer.set_from(&mut Validate(ctx), &from_email, &from_name) {
        Ok(()) => {}
        Err(AddError::Mail(error)) => return Err(error),
        Err(AddError::Exception(exception)) => {
            let mut data = failure_data(&to);
            data.insert(key("phpmailer_exception_code"), Value::Int(exception.code));
            let error = wp_error(&exception.message, data);
            do_action(ctx, "wp_mail_failed", &[error]);
            return Ok(Value::Bool(false));
        }
    }
    mailer.subject = subject.clone();
    mailer.body = message.clone();
    for (kind, list) in [
        ("to", &to),
        ("cc", &parsed.cc),
        ("bcc", &parsed.bcc),
        ("Reply-To", &parsed.reply_to),
    ] {
        for address in list {
            let (name, address) = match split_recipient(address) {
                Some((name, address)) => (name, address),
                None => (Vec::new(), address.clone()),
            };
            match mailer.add_address(&mut Validate(ctx), kind, &address, &name) {
                Ok(_) | Err(AddError::Exception(_)) => {}
                Err(AddError::Mail(error)) => return Err(error),
            }
        }
    }
    let content_type = parsed
        .content_type
        .clone()
        .unwrap_or_else(|| b"text/plain".to_vec());
    let content_type = scalar(
        &apply_filters(ctx, "wp_mail_content_type", text(&content_type), &[]),
        "non-scalar wp_mail_content_type results",
    )?;
    mailer.content_type = content_type;
    let charset = match parsed.charset.clone() {
        Some(charset) => charset,
        None => ctx.blog_charset()?,
    };
    mailer.charset = scalar(
        &apply_filters(ctx, "wp_mail_charset", text(&charset), &[]),
        "non-scalar wp_mail_charset results",
    )?;
    for (name, value) in &parsed.custom {
        if name == b"MIME-Version" || name == b"X-Mailer" {
            continue;
        }
        let line = [name.as_slice(), b": ", value].concat();
        let _ = mailer.add_custom_header(&line);
    }
    // do_action_ref_array( 'phpmailer_init', array( &$phpmailer ) ): no
    // callbacks are registered (refused above); count the action.
    do_action(
        ctx,
        "phpmailer_init",
        &[Value::Object {
            class: "WP_PHPMailer".into(),
            properties: PhpArray::new(),
        }],
    );
    let mut mail_data = PhpArray::new();
    mail_data.insert(key("to"), to_array(&to));
    mail_data.insert(key("subject"), text(&subject));
    mail_data.insert(key("message"), text(&message));
    mail_data.insert(key("headers"), custom_headers.clone());
    mail_data.insert(key("attachments"), attachments_value.clone());
    mail_data.insert(key("embeds"), to_array(&embeds));

    let config = ctx.mail_config();
    let mode = match config.transport {
        TransportKind::Sendmail => Mode::Sendmail,
        TransportKind::Smtp | TransportKind::Log => Mode::Smtp,
    };
    let date = phpmailer::rfc_date(ctx.mail_time());
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|_| MailError::Context("random source".into()))?;
    let unique_id = phpmailer::generate_id(&random);
    let host = ctx.server_name();
    let host = if host.is_empty() {
        b"localhost.localdomain".to_vec()
    } else {
        host
    };
    let result = match mailer.build(mode, &date, &unique_id, &host) {
        Ok(built) => {
            let outgoing = OutgoingMail::from_parts(
                &mailer,
                &parsed.custom,
                &attachments,
                &built,
                mode,
                std::sync::Arc::clone(&config),
            );
            match ctx.mail_delivery_override(&outgoing) {
                Some(Ok(DeliveryOutcome::Sent)) => Ok(()),
                Some(Ok(DeliveryOutcome::Suppressed)) => return Ok(Value::Bool(false)),
                Some(Err(message)) => Err(Exception {
                    message: message.into_bytes(),
                    code: 2,
                }),
                None => transport::deliver(&config, mode, &built).map_err(|message| Exception {
                    message: message.into_bytes(),
                    code: 2,
                }),
            }
        }
        Err(BuildError::Mail(error)) => return Err(error),
        Err(BuildError::Exception(exception)) => Err(exception),
    };
    match result {
        Ok(()) => {
            do_action(ctx, "wp_mail_succeeded", &[Value::Array(mail_data)]);
            Ok(Value::Bool(true))
        }
        Err(exception) => {
            mail_data.insert(key("phpmailer_exception_code"), Value::Int(exception.code));
            let error = wp_error(&exception.message, mail_data);
            do_action(ctx, "wp_mail_failed", &[error]);
            Ok(Value::Bool(false))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_strings_parse_like_wp_mail() {
        let parsed = parse_headers(&text(
            b"From: \"Site\" <site@example.test>\r\nCc: a@example.test, b@example.test\r\nContent-Type: text/html; charset=\"ISO-8859-1\"\r\nX-Thing: one\nX-Thing: two\nboundary=x",
        ))
        .unwrap();
        assert_eq!(parsed.from_name.as_deref(), Some(&b"Site"[..]));
        assert_eq!(
            parsed.from_email.as_deref(),
            Some(&b"site@example.test"[..])
        );
        assert_eq!(
            parsed.cc,
            vec![b"a@example.test".to_vec(), b" b@example.test".to_vec()]
        );
        assert_eq!(parsed.content_type.as_deref(), Some(&b"text/html"[..]));
        assert_eq!(parsed.charset.as_deref(), Some(&b"ISO-8859-1"[..]));
        assert_eq!(parsed.custom, vec![(b"X-Thing".to_vec(), b"two".to_vec())]);
    }

    #[test]
    fn recipients_split_like_the_pinned_regex() {
        assert_eq!(
            split_recipient(b"Jo <jo@example.test>"),
            Some((b"Jo ".to_vec(), b"jo@example.test".to_vec()))
        );
        assert_eq!(split_recipient(b"jo@example.test"), None);
        assert_eq!(split_recipient(b"<>"), None);
    }

    #[test]
    fn header_parsing_handles_arrays_reply_to_bcc_and_multipart() {
        let mut arr = PhpArray::new();
        arr.insert(Key::Int(0), text(b"From: plain@example.test"));
        arr.insert(
            Key::Int(1),
            text(b"Reply-To: \"Help\" <help@example.test>, desk@example.test"),
        );
        arr.insert(Key::Int(2), text(b"Bcc: secret@example.test"));
        arr.insert(
            Key::Int(3),
            text(b"Content-Type: multipart/Alternative; boundary=\"abc123\""),
        );
        let parsed = parse_headers(&Value::Array(arr)).unwrap();
        assert_eq!(parsed.from_name, None);
        assert_eq!(
            parsed.from_email.as_deref(),
            Some(&b"plain@example.test"[..])
        );
        assert_eq!(
            parsed.reply_to,
            vec![
                b"\"Help\" <help@example.test>".to_vec(),
                b" desk@example.test".to_vec()
            ]
        );
        assert_eq!(parsed.bcc, vec![b"secret@example.test".to_vec()]);
        assert_eq!(
            parsed.content_type.as_deref(),
            Some(&b"multipart/alternative; boundary=\"abc123\""[..])
        );
        assert_eq!(parsed.charset.as_deref(), Some(&b""[..]));
    }
}
