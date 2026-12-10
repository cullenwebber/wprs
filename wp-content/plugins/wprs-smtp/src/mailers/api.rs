//! HTTP API payload builders and response parsers for the transactional
//! email providers. Builders are pure (no I/O) so payloads are unit tested.

use super::Email;
use base64::Engine;
use serde_json::{Map, Value as Json, json};
use wprs_mail::MailAddress;
use wprs_sdk::{HostHttpRequest, HostHttpResponse};

/// Default API timeout in seconds.
pub const TIMEOUT: u64 = 30;

/// `Name <email>` (name quoted when it contains specials).
pub fn format_address(address: &MailAddress) -> String {
    let (email, name) = address;
    let name = name.trim();
    if name.is_empty() {
        return email.clone();
    }
    if name
        .chars()
        .any(|c| matches!(c, ',' | ';' | '<' | '>' | '"' | '(' | ')' | '@' | ':'))
    {
        format!("\"{}\" <{email}>", name.replace('"', "\\\""))
    } else {
        format!("{name} <{email}>")
    }
}

/// `application/x-www-form-urlencoded` component encoding.
pub fn urlencode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn form_body(pairs: &[(String, String)]) -> Vec<u8> {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", urlencode(k), urlencode(v)))
        .collect::<Vec<_>>()
        .join("&")
        .into_bytes()
}

fn json_request(url: &str, headers: Vec<(String, String)>, body: &Json) -> HostHttpRequest {
    let mut all = vec![
        ("Content-Type".to_owned(), "application/json".to_owned()),
        ("Accept".to_owned(), "application/json".to_owned()),
    ];
    all.extend(headers);
    HostHttpRequest {
        method: "POST".into(),
        url: url.into(),
        headers: all,
        body: serde_json::to_vec(body).unwrap_or_default(),
        timeout: TIMEOUT,
    }
}

fn header_map(email: &Email) -> Map<String, Json> {
    let mut map = Map::new();
    for (name, value) in &email.headers {
        map.insert(name.clone(), Json::String(value.clone()));
    }
    map
}

fn obj_list(list: &[MailAddress], email_key: &str, name_key: &str) -> Json {
    Json::Array(
        list.iter()
            .map(|(email, name)| {
                let mut m = Map::new();
                m.insert(email_key.into(), Json::String(email.clone()));
                if !name.trim().is_empty() {
                    m.insert(name_key.into(), Json::String(name.trim().to_owned()));
                }
                Json::Object(m)
            })
            .collect(),
    )
}

/// SendGrid v3 `POST /v3/mail/send`.
pub fn sendgrid_request(email: &Email, api_key: &str) -> HostHttpRequest {
    let mut personalization = Map::new();
    personalization.insert("to".into(), obj_list(&email.to, "email", "name"));
    if !email.cc.is_empty() {
        personalization.insert("cc".into(), obj_list(&email.cc, "email", "name"));
    }
    if !email.bcc.is_empty() {
        personalization.insert("bcc".into(), obj_list(&email.bcc, "email", "name"));
    }
    let mut from = Map::new();
    from.insert("email".into(), Json::String(email.from_email.clone()));
    if !email.from_name.is_empty() {
        from.insert("name".into(), Json::String(email.from_name.clone()));
    }
    let mut content = Vec::new();
    if let Some(text) = &email.text {
        content.push(json!({ "type": "text/plain", "value": text }));
    }
    if let Some(html) = &email.html {
        content.push(json!({ "type": "text/html", "value": html }));
    }
    let mut body = Map::new();
    body.insert(
        "personalizations".into(),
        Json::Array(vec![Json::Object(personalization)]),
    );
    body.insert("from".into(), Json::Object(from));
    body.insert("subject".into(), Json::String(email.subject.clone()));
    body.insert("content".into(), Json::Array(content));
    match email.reply_to.len() {
        0 => {}
        1 => {
            body.insert(
                "reply_to".into(),
                obj_list(&email.reply_to, "email", "name")[0].clone(),
            );
        }
        _ => {
            body.insert(
                "reply_to_list".into(),
                obj_list(&email.reply_to, "email", "name"),
            );
        }
    }
    let headers = header_map(email);
    if !headers.is_empty() {
        body.insert("headers".into(), Json::Object(headers));
    }
    json_request(
        "https://api.sendgrid.com/v3/mail/send",
        vec![("Authorization".into(), format!("Bearer {api_key}"))],
        &Json::Object(body),
    )
}

/// Validated Mailgun `POST /v3/<domain>/messages` (form encoded, Basic `api:<key>`).
pub fn try_mailgun_request(
    email: &Email,
    api_key: &str,
    domain: &str,
    region: &str,
) -> Result<HostHttpRequest, String> {
    let domain = domain.trim();
    if !super::defs::is_valid_mailgun_domain(domain) {
        return Err("Mailgun Domain Name must be a valid DNS hostname.".into());
    }
    let host = if region.eq_ignore_ascii_case("EU") {
        "https://api.eu.mailgun.net"
    } else {
        "https://api.mailgun.net"
    };
    let join = |list: &[MailAddress]| {
        list.iter()
            .map(format_address)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut pairs: Vec<(String, String)> = vec![
        (
            "from".into(),
            format_address(&(email.from_email.clone(), email.from_name.clone())),
        ),
        ("to".into(), join(&email.to)),
        ("subject".into(), email.subject.clone()),
    ];
    if !email.cc.is_empty() {
        pairs.push(("cc".into(), join(&email.cc)));
    }
    if !email.bcc.is_empty() {
        pairs.push(("bcc".into(), join(&email.bcc)));
    }
    if let Some(text) = &email.text {
        pairs.push(("text".into(), text.clone()));
    }
    if let Some(html) = &email.html {
        pairs.push(("html".into(), html.clone()));
    }
    if !email.reply_to.is_empty() {
        pairs.push(("h:Reply-To".into(), join(&email.reply_to)));
    }
    for (name, value) in &email.headers {
        pairs.push((format!("h:{name}"), value.clone()));
    }
    let auth = base64::engine::general_purpose::STANDARD.encode(format!("api:{api_key}"));
    Ok(HostHttpRequest {
        method: "POST".into(),
        url: format!("{host}/v3/{domain}/messages"),
        headers: vec![
            (
                "Content-Type".into(),
                "application/x-www-form-urlencoded".into(),
            ),
            ("Authorization".into(), format!("Basic {auth}")),
        ],
        body: form_body(&pairs),
        timeout: TIMEOUT,
    })
}

/// Mailgun `POST /v3/<domain>/messages` (form encoded, Basic `api:<key>`).
///
/// Panics if `domain` is not a valid DNS hostname; prefer [`try_mailgun_request`].
pub fn mailgun_request(
    email: &Email,
    api_key: &str,
    domain: &str,
    region: &str,
) -> HostHttpRequest {
    try_mailgun_request(email, api_key, domain, region).expect("Mailgun domain must be valid")
}

/// Postmark `POST /email`.
pub fn postmark_request(email: &Email, token: &str, stream: &str) -> HostHttpRequest {
    let join = |list: &[MailAddress]| {
        list.iter()
            .map(format_address)
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut body = Map::new();
    body.insert(
        "From".into(),
        Json::String(format_address(&(
            email.from_email.clone(),
            email.from_name.clone(),
        ))),
    );
    body.insert("To".into(), Json::String(join(&email.to)));
    if !email.cc.is_empty() {
        body.insert("Cc".into(), Json::String(join(&email.cc)));
    }
    if !email.bcc.is_empty() {
        body.insert("Bcc".into(), Json::String(join(&email.bcc)));
    }
    body.insert("Subject".into(), Json::String(email.subject.clone()));
    if let Some(html) = &email.html {
        body.insert("HtmlBody".into(), Json::String(html.clone()));
    }
    if let Some(text) = &email.text {
        body.insert("TextBody".into(), Json::String(text.clone()));
    }
    if !email.reply_to.is_empty() {
        body.insert("ReplyTo".into(), Json::String(join(&email.reply_to)));
    }
    if !email.headers.is_empty() {
        body.insert(
            "Headers".into(),
            Json::Array(
                email
                    .headers
                    .iter()
                    .map(|(n, v)| json!({ "Name": n, "Value": v }))
                    .collect(),
            ),
        );
    }
    let stream = stream.trim();
    body.insert(
        "MessageStream".into(),
        Json::String(
            if stream.is_empty() {
                "outbound"
            } else {
                stream
            }
            .into(),
        ),
    );
    json_request(
        "https://api.postmarkapp.com/email",
        vec![("X-Postmark-Server-Token".into(), token.to_owned())],
        &Json::Object(body),
    )
}

/// Brevo `POST /v3/smtp/email`.
pub fn brevo_request(email: &Email, api_key: &str) -> HostHttpRequest {
    let mut sender = Map::new();
    sender.insert("email".into(), Json::String(email.from_email.clone()));
    if !email.from_name.is_empty() {
        sender.insert("name".into(), Json::String(email.from_name.clone()));
    }
    let mut body = Map::new();
    body.insert("sender".into(), Json::Object(sender));
    body.insert("to".into(), obj_list(&email.to, "email", "name"));
    if !email.cc.is_empty() {
        body.insert("cc".into(), obj_list(&email.cc, "email", "name"));
    }
    if !email.bcc.is_empty() {
        body.insert("bcc".into(), obj_list(&email.bcc, "email", "name"));
    }
    if let Some(first) = email.reply_to.first() {
        body.insert(
            "replyTo".into(),
            obj_list(std::slice::from_ref(first), "email", "name")[0].clone(),
        );
    }
    body.insert("subject".into(), Json::String(email.subject.clone()));
    if let Some(html) = &email.html {
        body.insert("htmlContent".into(), Json::String(html.clone()));
    }
    if let Some(text) = &email.text {
        body.insert("textContent".into(), Json::String(text.clone()));
    }
    let headers = header_map(email);
    if !headers.is_empty() {
        body.insert("headers".into(), Json::Object(headers));
    }
    json_request(
        "https://api.brevo.com/v3/smtp/email",
        vec![("api-key".into(), api_key.to_owned())],
        &Json::Object(body),
    )
}

/// Resend `POST /emails`.
pub fn resend_request(email: &Email, api_key: &str) -> HostHttpRequest {
    let list = |l: &[MailAddress]| {
        Json::Array(l.iter().map(|a| Json::String(format_address(a))).collect())
    };
    let mut body = Map::new();
    body.insert(
        "from".into(),
        Json::String(format_address(&(
            email.from_email.clone(),
            email.from_name.clone(),
        ))),
    );
    body.insert("to".into(), list(&email.to));
    if !email.cc.is_empty() {
        body.insert("cc".into(), list(&email.cc));
    }
    if !email.bcc.is_empty() {
        body.insert("bcc".into(), list(&email.bcc));
    }
    if !email.reply_to.is_empty() {
        body.insert("reply_to".into(), list(&email.reply_to));
    }
    body.insert("subject".into(), Json::String(email.subject.clone()));
    if let Some(html) = &email.html {
        body.insert("html".into(), Json::String(html.clone()));
    }
    if let Some(text) = &email.text {
        body.insert("text".into(), Json::String(text.clone()));
    }
    let headers = header_map(email);
    if !headers.is_empty() {
        body.insert("headers".into(), Json::Object(headers));
    }
    json_request(
        "https://api.resend.com/emails",
        vec![("Authorization".into(), format!("Bearer {api_key}"))],
        &Json::Object(body),
    )
}

/// Validated Cloudflare Email Service `POST /client/v4/accounts/{account_id}/email/sending/send`.
pub fn try_cloudflare_request(
    email: &Email,
    account_id: &str,
    api_token: &str,
) -> Result<HostHttpRequest, String> {
    let account_id = account_id.trim();
    if !super::defs::is_valid_cloudflare_account_id(account_id) {
        return Err("Cloudflare Email Account ID contains invalid characters.".into());
    }
    let cf_addr = |(address, name): &MailAddress| {
        let name = name.trim();
        if name.is_empty() {
            Json::String(address.clone())
        } else {
            json!({ "address": address, "name": name })
        }
    };
    let list = |l: &[MailAddress]| Json::Array(l.iter().map(cf_addr).collect());
    let mut body = Map::new();
    body.insert(
        "from".into(),
        cf_addr(&(email.from_email.clone(), email.from_name.clone())),
    );
    body.insert("to".into(), list(&email.to));
    if !email.cc.is_empty() {
        body.insert("cc".into(), list(&email.cc));
    }
    if !email.bcc.is_empty() {
        body.insert("bcc".into(), list(&email.bcc));
    }
    if let Some(first) = email.reply_to.first() {
        body.insert("reply_to".into(), cf_addr(first));
    }
    body.insert("subject".into(), Json::String(email.subject.clone()));
    if let Some(html) = &email.html {
        body.insert("html".into(), Json::String(html.clone()));
    }
    if let Some(text) = &email.text {
        body.insert("text".into(), Json::String(text.clone()));
    }
    // Cloudflare rejects first-class fields and infrastructure-controlled
    // headers inside the custom `headers` map (`E_HEADER_USE_API_FIELD` /
    // `E_HEADER_NOT_ALLOWED`).
    let mut headers = Map::new();
    for (name, value) in &email.headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "from"
                | "to"
                | "cc"
                | "bcc"
                | "subject"
                | "reply-to"
                | "return-path"
                | "date"
                | "message-id"
                | "mime-version"
                | "content-type"
                | "content-transfer-encoding"
                | "received"
                | "dkim-signature"
                | "sender"
                | "authentication-results"
        ) || lower.starts_with("arc-")
        {
            continue;
        }
        headers.insert(name.clone(), Json::String(value.clone()));
    }
    if !headers.is_empty() {
        body.insert("headers".into(), Json::Object(headers));
    }
    Ok(json_request(
        &format!("https://api.cloudflare.com/client/v4/accounts/{account_id}/email/sending/send",),
        vec![("Authorization".into(), format!("Bearer {api_token}"))],
        &Json::Object(body),
    ))
}

/// Cloudflare Email Service `POST /client/v4/accounts/{account_id}/email/sending/send`.
///
/// Panics if `account_id` contains invalid characters; prefer [`try_cloudflare_request`].
pub fn cloudflare_request(email: &Email, account_id: &str, api_token: &str) -> HostHttpRequest {
    try_cloudflare_request(email, account_id, api_token)
        .expect("Cloudflare Account ID must be valid")
}

/// SparkPost `POST /api/v1/transmissions` (cc/bcc as `header_to` recipients).
pub fn sparkpost_request(email: &Email, api_key: &str, region: &str) -> HostHttpRequest {
    let host = if region.eq_ignore_ascii_case("EU") {
        "https://api.eu.sparkpost.com"
    } else {
        "https://api.sparkpost.com"
    };
    let header_to = email
        .to
        .iter()
        .map(format_address)
        .collect::<Vec<_>>()
        .join(",");
    let mut recipients = Vec::new();
    for (address, name) in &email.to {
        let mut a = Map::new();
        a.insert("email".into(), Json::String(address.clone()));
        if !name.trim().is_empty() {
            a.insert("name".into(), Json::String(name.trim().to_owned()));
        }
        recipients.push(json!({ "address": Json::Object(a) }));
    }
    for (address, _) in email.cc.iter().chain(email.bcc.iter()) {
        recipients.push(json!({ "address": { "email": address, "header_to": header_to } }));
    }
    let mut from = Map::new();
    from.insert("email".into(), Json::String(email.from_email.clone()));
    if !email.from_name.is_empty() {
        from.insert("name".into(), Json::String(email.from_name.clone()));
    }
    let mut content = Map::new();
    content.insert("from".into(), Json::Object(from));
    content.insert("subject".into(), Json::String(email.subject.clone()));
    if let Some(html) = &email.html {
        content.insert("html".into(), Json::String(html.clone()));
    }
    if let Some(text) = &email.text {
        content.insert("text".into(), Json::String(text.clone()));
    }
    if !email.reply_to.is_empty() {
        content.insert(
            "reply_to".into(),
            Json::String(
                email
                    .reply_to
                    .iter()
                    .map(format_address)
                    .collect::<Vec<_>>()
                    .join(","),
            ),
        );
    }
    let mut headers = header_map(email);
    if !email.cc.is_empty() {
        headers.insert(
            "CC".into(),
            Json::String(
                email
                    .cc
                    .iter()
                    .map(format_address)
                    .collect::<Vec<_>>()
                    .join(","),
            ),
        );
    }
    if !headers.is_empty() {
        content.insert("headers".into(), Json::Object(headers));
    }
    let body = json!({
        "options": { "transactional": true },
        "recipients": recipients,
        "content": Json::Object(content),
    });
    json_request(
        &format!("{host}/api/v1/transmissions"),
        vec![("Authorization".into(), api_key.to_owned())],
        &body,
    )
}

/// SendLayer `POST /api/v1/email`.
pub fn sendlayer_request(email: &Email, api_key: &str) -> HostHttpRequest {
    let list = |l: &[MailAddress]| obj_list(l, "email", "name");
    let mut body = Map::new();
    body.insert(
        "From".into(),
        json!({ "name": email.from_name, "email": email.from_email }),
    );
    body.insert("To".into(), list(&email.to));
    if !email.cc.is_empty() {
        body.insert("CC".into(), list(&email.cc));
    }
    if !email.bcc.is_empty() {
        body.insert("BCC".into(), list(&email.bcc));
    }
    if !email.reply_to.is_empty() {
        body.insert("ReplyTo".into(), list(&email.reply_to));
    }
    body.insert("Subject".into(), Json::String(email.subject.clone()));
    if let Some(html) = &email.html {
        body.insert("ContentType".into(), Json::String("HTML".into()));
        body.insert("HTMLContent".into(), Json::String(html.clone()));
        if let Some(text) = &email.text {
            body.insert("PlainContent".into(), Json::String(text.clone()));
        }
    } else {
        body.insert("ContentType".into(), Json::String("plain".into()));
        body.insert(
            "PlainContent".into(),
            Json::String(email.text.clone().unwrap_or_default()),
        );
    }
    let headers = header_map(email);
    if !headers.is_empty() {
        body.insert("Headers".into(), Json::Object(headers));
    }
    json_request(
        "https://console.sendlayer.com/api/v1/email",
        vec![("Authorization".into(), format!("Bearer {api_key}"))],
        &Json::Object(body),
    )
}

/// Gmail API `users.messages.send` with the raw MIME message (Bcc header
/// restored: the Gmail API reads every recipient from the headers).
pub fn gmail_request(email: &Email, access_token: &str) -> HostHttpRequest {
    let mut raw = Vec::new();
    if !email.bcc.is_empty() {
        let bcc = email
            .bcc
            .iter()
            .map(format_address)
            .collect::<Vec<_>>()
            .join(", ");
        raw.extend_from_slice(format!("Bcc: {bcc}\r\n").as_bytes());
    }
    raw.extend_from_slice(&email.raw);
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw);
    json_request(
        "https://gmail.googleapis.com/gmail/v1/users/me/messages/send",
        vec![("Authorization".into(), format!("Bearer {access_token}"))],
        &json!({ "raw": encoded }),
    )
}

/// Microsoft Graph `POST /me/sendMail`.
pub fn outlook_request(email: &Email, access_token: &str) -> HostHttpRequest {
    let recips = |l: &[MailAddress]| {
        Json::Array(
            l.iter()
                .map(|(address, name)| {
                    let mut a = Map::new();
                    a.insert("address".into(), Json::String(address.clone()));
                    if !name.trim().is_empty() {
                        a.insert("name".into(), Json::String(name.trim().to_owned()));
                    }
                    json!({ "emailAddress": Json::Object(a) })
                })
                .collect(),
        )
    };
    let (content_type, content) = match (&email.html, &email.text) {
        (Some(html), _) => ("HTML", html.clone()),
        (None, Some(text)) => ("Text", text.clone()),
        (None, None) => ("Text", String::new()),
    };
    let mut message = Map::new();
    message.insert("subject".into(), Json::String(email.subject.clone()));
    message.insert(
        "body".into(),
        json!({ "contentType": content_type, "content": content }),
    );
    message.insert("toRecipients".into(), recips(&email.to));
    if !email.cc.is_empty() {
        message.insert("ccRecipients".into(), recips(&email.cc));
    }
    if !email.bcc.is_empty() {
        message.insert("bccRecipients".into(), recips(&email.bcc));
    }
    if !email.reply_to.is_empty() {
        message.insert("replyTo".into(), recips(&email.reply_to));
    }
    let custom: Vec<Json> = email
        .headers
        .iter()
        .filter(|(n, _)| n.to_ascii_lowercase().starts_with("x-"))
        .map(|(n, v)| json!({ "name": n, "value": v }))
        .collect();
    if !custom.is_empty() {
        message.insert("internetMessageHeaders".into(), Json::Array(custom));
    }
    json_request(
        "https://graph.microsoft.com/v1.0/me/sendMail",
        vec![("Authorization".into(), format!("Bearer {access_token}"))],
        &json!({ "message": Json::Object(message), "saveToSentItems": true }),
    )
}

fn error_from_json(json: &Json) -> Option<String> {
    let pick = |v: &Json| v.as_str().map(str::to_owned);
    if let Some(errors) = json.get("errors").and_then(Json::as_array) {
        let msgs: Vec<String> = errors
            .iter()
            .filter_map(|e| {
                e.get("message")
                    .and_then(pick)
                    .or_else(|| e.get("description").and_then(pick))
                    .or_else(|| pick(e))
            })
            .collect();
        if !msgs.is_empty() {
            return Some(msgs.join("; "));
        }
    }
    if let Some(err) = json.get("error") {
        if let Some(msg) = err.get("message").and_then(pick) {
            return Some(msg);
        }
        if let Some(msg) = pick(err) {
            let desc = json
                .get("error_description")
                .and_then(pick)
                .map(|d| format!(": {d}"))
                .unwrap_or_default();
            return Some(format!("{msg}{desc}"));
        }
    }
    for key in ["message", "Message", "detail"] {
        if let Some(msg) = json.get(key).and_then(pick) {
            return Some(msg);
        }
    }
    None
}

/// Interpret a provider response: `Ok(message_id)` on success.
pub fn parse_response(slug: &str, response: &HostHttpResponse) -> Result<Option<String>, String> {
    let json: Json = serde_json::from_slice(&response.body).unwrap_or(Json::Null);
    let ok = (200..300).contains(&response.status);
    if !ok {
        let detail = error_from_json(&json).unwrap_or_else(|| {
            let text = String::from_utf8_lossy(&response.body);
            let text = text.trim();
            if text.is_empty() {
                "no response body".to_owned()
            } else {
                text.chars().take(300).collect()
            }
        });
        return Err(format!(
            "{} API returned HTTP {}: {detail}",
            super::defs::mailer_title(slug),
            response.status
        ));
    }
    if slug == "postmark"
        && let Some(code) = json.get("ErrorCode").and_then(Json::as_i64)
        && code != 0
    {
        return Err(format!(
            "Postmark API error {code}: {}",
            error_from_json(&json).unwrap_or_default()
        ));
    }
    if slug == "cloudflare" {
        if json.get("success").and_then(Json::as_bool) == Some(false) {
            return Err(format!(
                "Cloudflare Email API error: {}",
                error_from_json(&json).unwrap_or_else(|| "request rejected".into())
            ));
        }
        if let Some(result) = json.get("result") {
            let list_len = |key: &str| result.get(key).and_then(Json::as_array).map_or(0, Vec::len);
            let list_strs = |key: &str| -> Vec<&str> {
                result
                    .get(key)
                    .and_then(Json::as_array)
                    .map(|arr| arr.iter().filter_map(Json::as_str).collect())
                    .unwrap_or_default()
            };
            let delivered = list_len("delivered");
            let queued = list_len("queued");
            let bounced = list_strs("permanent_bounces");
            let suppressed = list_strs("suppressed_recipients");
            if delivered == 0 && queued == 0 && (!bounced.is_empty() || !suppressed.is_empty()) {
                let mut reasons = Vec::new();
                if !bounced.is_empty() {
                    reasons.push(format!("permanent bounces: {}", bounced.join(", ")));
                }
                if !suppressed.is_empty() {
                    reasons.push(format!("suppressed recipients: {}", suppressed.join(", ")));
                }
                return Err(format!(
                    "Cloudflare Email rejected all recipients ({})",
                    reasons.join("; ")
                ));
            }
        }
    }
    let id = match slug {
        "sendgrid" => response.header("X-Message-Id").map(str::to_owned),
        "mailgun" | "resend" | "gmail" => json.get("id").and_then(Json::as_str).map(str::to_owned),
        "postmark" | "sendlayer" => json
            .get("MessageID")
            .and_then(Json::as_str)
            .map(str::to_owned),
        "brevo" => json
            .get("messageId")
            .and_then(Json::as_str)
            .map(str::to_owned),
        "sparkpost" => json
            .pointer("/results/id")
            .and_then(Json::as_str)
            .map(str::to_owned),
        "amazonses" => json
            .get("MessageId")
            .and_then(Json::as_str)
            .map(str::to_owned),
        "cloudflare" => json
            .pointer("/result/message_id")
            .and_then(Json::as_str)
            .map(str::to_owned),
        "outlook" => response.header("request-id").map(str::to_owned),
        _ => None,
    };
    Ok(id)
}
