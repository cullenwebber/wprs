//! Settings persistence, secret encryption, constants, mailer payload
//! builders, SigV4, OAuth helpers and routing rules.

use super::TestCtx;
use crate::crypto::{self, SecretKey};
use crate::mailers::{self, Email, api, oauth, ses};
use crate::routing::{self, Condition, Route};
use crate::settings::{self, Settings};
use serde_json::{Value as Json, json};
use std::sync::Arc;
use wprs_mail::{MailConfig, OutgoingMail, Tls, TransportKind};
use wprs_php::Value;
use wprs_sdk::HostHttpResponse;

fn email() -> Email {
    Email {
        from_email: "site@example.com".into(),
        from_name: "Example Site".into(),
        to: vec![("jo@example.net".into(), "Jo Doe".into())],
        cc: vec![("cc@example.net".into(), String::new())],
        bcc: vec![("bcc@example.net".into(), String::new())],
        reply_to: vec![("help@example.com".into(), "Help".into())],
        subject: "Hello".into(),
        html: Some("<p>Hi</p>".into()),
        text: None,
        headers: vec![("X-Campaign".into(), "welcome".into())],
        raw: b"From: Example Site <site@example.com>\r\nSubject: Hello\r\n\r\n<p>Hi</p>\r\n"
            .to_vec(),
    }
}

fn body_json(req: &wprs_sdk::HostHttpRequest) -> Json {
    serde_json::from_slice(&req.body).expect("JSON body")
}

fn header<'a>(req: &'a wprs_sdk::HostHttpRequest, name: &str) -> &'a str {
    req.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
        .unwrap_or_default()
}

#[test]
fn settings_round_trip_as_php_array_with_defaults_and_aliases() {
    let mut cx = TestCtx::new();
    let mut s = Settings::defaults();
    assert_eq!(s.mailer(), "mail");
    assert!(s.bool("logs", "enabled"));
    assert_eq!(s.int("smtp", "port"), 587);
    s.set("mail", "from_email", json!("noreply@example.com"));
    s.set("mail", "mailer", json!("sendinblue"));
    s.set("mail", "from_email_force", json!("1"));
    settings::save(&mut cx, &s).unwrap();

    // Stored as a PHP array, like the upstream option.
    let stored = wprs_options::get(&mut cx, settings::OPTION_NAME, None).unwrap();
    let Value::Array(arr) = stored else {
        panic!("wp_mail_smtp must be stored as an array");
    };
    assert!(
        arr.get(&wprs_php::Key::from_bytes(b"mail".to_vec()))
            .is_some()
    );

    let loaded = settings::load(&mut cx);
    assert_eq!(loaded.str("mail", "from_email"), "noreply@example.com");
    assert_eq!(loaded.mailer(), "brevo", "sendinblue alias normalizes");
    assert!(loaded.bool("mail", "from_email_force"));
    assert!(loaded.get("brevo", "api_key").is_some());
}

#[test]
fn secrets_are_encrypted_at_rest_and_decrypt_with_the_site_key() {
    let mut cx = TestCtx::new();
    cx.constants
        .insert("AUTH_KEY".into(), "auth-key-one".into());
    cx.constants
        .insert("NONCE_KEY".into(), "nonce-key-one".into());
    cx.configure(|s| {
        s.set("smtp", "pass", json!("hunter2-smtp-password"));
        s.set("sendgrid", "api_key", json!("SG.secret-api-key"));
    });
    let raw = format!("{:?}", cx.options.get(b"wp_mail_smtp".as_slice()));
    assert!(!raw.contains("hunter2-smtp-password"));
    assert!(!raw.contains("SG.secret-api-key"));
    let stored = settings::load_stored(&mut cx);
    assert!(crypto::is_encrypted(&stored.str("smtp", "pass")));
    assert_eq!(
        settings::secret(&mut cx, &stored, "smtp", "pass"),
        "hunter2-smtp-password"
    );
    assert_eq!(
        settings::secret(&mut cx, &stored, "sendgrid", "api_key"),
        "SG.secret-api-key"
    );
    // Re-saving keeps a single layer of encryption.
    settings::save(&mut cx, &stored).unwrap();
    let again = settings::load_stored(&mut cx);
    assert_eq!(
        settings::secret(&mut cx, &again, "smtp", "pass"),
        "hunter2-smtp-password"
    );
    // A rotated AUTH_KEY cannot decrypt (yields empty, never garbage).
    cx.constants.insert("AUTH_KEY".into(), "rotated".into());
    assert_eq!(settings::secret(&mut cx, &again, "smtp", "pass"), "");
    // Redacted JSON never exposes secrets.
    let redacted = again.redacted().to_string();
    assert!(!redacted.contains("wprs-enc"));
    assert_eq!(again.redacted()["smtp"]["pass_set"], json!(true));
}

#[test]
fn crypto_round_trip_tamper_detection_and_masking() {
    let key = SecretKey::derive("a", "b");
    let sealed = crypto::encrypt(&key, "top secret").unwrap();
    assert!(sealed.starts_with(crypto::PREFIX));
    assert_ne!(
        sealed,
        crypto::encrypt(&key, "top secret").unwrap(),
        "random nonce"
    );
    assert_eq!(crypto::decrypt(&key, &sealed).unwrap(), "top secret");
    assert_eq!(crypto::decrypt(&key, "plain value").unwrap(), "plain value");
    let mut tampered = sealed.clone();
    tampered.pop();
    tampered.push(if sealed.ends_with('A') { 'B' } else { 'A' });
    assert!(crypto::decrypt(&key, &tampered).is_err());
    assert!(crypto::decrypt(&SecretKey::derive("x", "b"), &sealed).is_err());
    assert_eq!(crypto::encrypt(&key, "").unwrap(), "");
    assert_eq!(crypto::mask("abcdefghijkl"), "••••••••ijkl");
    assert_eq!(crypto::mask("short"), "••••••••");
    assert_eq!(format!("{key:?}"), "SecretKey(<redacted>)");
}

#[test]
fn wpms_constants_override_settings_only_when_wpms_on() {
    let mut cx = TestCtx::new();
    cx.constants.insert("WPMS_MAILER".into(), "smtp".into());
    cx.constants
        .insert("WPMS_SMTP_HOST".into(), "smtp.const.test".into());
    cx.constants.insert("WPMS_SSL".into(), String::new());
    cx.constants.insert("WPMS_SMTP_PORT".into(), "2525".into());
    cx.constants
        .insert("WPMS_SMTP_PASS".into(), "const-pass".into());
    cx.constants
        .insert("WPMS_MAIL_FROM_FORCE".into(), "true".into());
    assert_eq!(
        settings::load(&mut cx).mailer(),
        "mail",
        "ignored without WPMS_ON"
    );
    cx.constants.insert("WPMS_ON".into(), "1".into());
    let s = settings::load(&mut cx);
    assert_eq!(s.mailer(), "smtp");
    assert_eq!(s.str("smtp", "host"), "smtp.const.test");
    assert_eq!(s.str("smtp", "encryption"), "none");
    assert_eq!(s.int("smtp", "port"), 2525);
    assert!(s.bool("mail", "from_email_force"));
    assert_eq!(settings::secret(&mut cx, &s, "smtp", "pass"), "const-pass");
    assert!(settings::is_constant_defined(&mut cx, "smtp", "host"));
    assert!(!settings::is_constant_defined(&mut cx, "smtp", "user"));
    assert_eq!(
        settings::constant_name("sendgrid", "api_key"),
        Some("WPMS_SENDGRID_API_KEY")
    );
    assert_eq!(
        settings::constant_name("brevo", "api_key"),
        Some("WPMS_SENDINBLUE_API_KEY")
    );
}

#[test]
fn smtp_config_maps_encryption_auth_and_port() {
    let mut cx = TestCtx::new();
    let mut s = Settings::defaults();
    assert!(mailers::smtp_config(&mut cx, &s, None).is_err());
    s.set("smtp", "host", json!("smtp.example.com"));
    s.set("smtp", "encryption", json!("ssl"));
    s.set("smtp", "port", json!(465));
    s.set("smtp", "user", json!("mailer"));
    s.set("smtp", "pass", json!("pw"));
    let c = mailers::smtp_config(&mut cx, &s, Some(5)).unwrap();
    assert_eq!(c.transport, TransportKind::Smtp);
    assert_eq!(c.tls, Tls::Tls);
    assert_eq!(c.port, Some(465));
    assert_eq!(c.username.as_deref(), Some("mailer"));
    assert_eq!(c.password.as_deref(), Some("pw"));
    assert_eq!(c.timeout_seconds, Some(5));
    s.set("smtp", "encryption", json!("tls"));
    assert_eq!(
        mailers::smtp_config(&mut cx, &s, None).unwrap().tls,
        Tls::Starttls
    );
    s.set("smtp", "encryption", json!("none"));
    assert_eq!(
        mailers::smtp_config(&mut cx, &s, None).unwrap().tls,
        Tls::Opportunistic
    );
    s.set("smtp", "autotls", json!(false));
    s.set("smtp", "auth", json!(false));
    let c = mailers::smtp_config(&mut cx, &s, None).unwrap();
    assert_eq!(c.tls, Tls::None);
    assert!(c.username.is_none() && c.password.is_none());
}

#[test]
fn sendgrid_payload() {
    let req = api::sendgrid_request(&email(), "SG.key");
    assert_eq!(req.url, "https://api.sendgrid.com/v3/mail/send");
    assert_eq!(header(&req, "Authorization"), "Bearer SG.key");
    let b = body_json(&req);
    assert_eq!(
        b["personalizations"][0]["to"][0],
        json!({"email": "jo@example.net", "name": "Jo Doe"})
    );
    assert_eq!(b["personalizations"][0]["cc"][0]["email"], "cc@example.net");
    assert_eq!(
        b["personalizations"][0]["bcc"][0]["email"],
        "bcc@example.net"
    );
    assert_eq!(
        b["from"],
        json!({"email": "site@example.com", "name": "Example Site"})
    );
    assert_eq!(b["reply_to"]["email"], "help@example.com");
    assert_eq!(
        b["content"][0],
        json!({"type": "text/html", "value": "<p>Hi</p>"})
    );
    assert_eq!(b["headers"]["X-Campaign"], "welcome");
}

#[test]
fn mailgun_payload_is_form_encoded_with_region_host() {
    let req = api::mailgun_request(&email(), "key-123", "mg.example.com", "EU");
    assert_eq!(
        req.url,
        "https://api.eu.mailgun.net/v3/mg.example.com/messages"
    );
    assert_eq!(header(&req, "Authorization"), "Basic YXBpOmtleS0xMjM=");
    let body = String::from_utf8(req.body.clone()).unwrap();
    assert!(body.contains("from=Example+Site+%3Csite%40example.com%3E"));
    assert!(body.contains("to=Jo+Doe+%3Cjo%40example.net%3E"));
    assert!(body.contains("bcc=bcc%40example.net"));
    assert!(body.contains("html=%3Cp%3EHi%3C%2Fp%3E"));
    assert!(body.contains("h%3AReply-To=Help+%3Chelp%40example.com%3E"));
    assert!(body.contains("h%3AX-Campaign=welcome"));
    let us = api::mailgun_request(&email(), "k", "d.test", "US");
    assert!(us.url.starts_with("https://api.mailgun.net/"));
}

#[test]
fn postmark_brevo_resend_payloads() {
    let pm = api::postmark_request(&email(), "pm-token", "");
    assert_eq!(header(&pm, "X-Postmark-Server-Token"), "pm-token");
    let b = body_json(&pm);
    assert_eq!(b["From"], "Example Site <site@example.com>");
    assert_eq!(b["To"], "Jo Doe <jo@example.net>");
    assert_eq!(b["HtmlBody"], "<p>Hi</p>");
    assert_eq!(b["MessageStream"], "outbound");
    assert_eq!(
        b["Headers"][0],
        json!({"Name": "X-Campaign", "Value": "welcome"})
    );

    let br = api::brevo_request(&email(), "xkeysib");
    assert_eq!(br.url, "https://api.brevo.com/v3/smtp/email");
    assert_eq!(header(&br, "api-key"), "xkeysib");
    let b = body_json(&br);
    assert_eq!(b["sender"]["email"], "site@example.com");
    assert_eq!(b["to"][0]["name"], "Jo Doe");
    assert_eq!(b["replyTo"]["email"], "help@example.com");
    assert_eq!(b["htmlContent"], "<p>Hi</p>");

    let rs = api::resend_request(&email(), "re_key");
    assert_eq!(header(&rs, "Authorization"), "Bearer re_key");
    let b = body_json(&rs);
    assert_eq!(b["from"], "Example Site <site@example.com>");
    assert_eq!(b["to"], json!(["Jo Doe <jo@example.net>"]));
    assert_eq!(b["bcc"], json!(["bcc@example.net"]));
    assert_eq!(b["reply_to"], json!(["Help <help@example.com>"]));

    let mut cf_mail = email();
    cf_mail
        .headers
        .push(("Return-Path".into(), "bounce@example.com".into()));
    cf_mail
        .headers
        .push(("Reply-To".into(), "dup@example.com".into()));
    let cf = api::cloudflare_request(&cf_mail, "023e105f4ecef8ad9ca31a8372d0c353", "cf_token");
    assert_eq!(
        cf.url,
        "https://api.cloudflare.com/client/v4/accounts/023e105f4ecef8ad9ca31a8372d0c353/email/sending/send"
    );
    assert_eq!(header(&cf, "Authorization"), "Bearer cf_token");
    let b = body_json(&cf);
    assert_eq!(
        b["from"],
        json!({"address": "site@example.com", "name": "Example Site"})
    );
    assert_eq!(
        b["to"],
        json!([{"address": "jo@example.net", "name": "Jo Doe"}])
    );
    assert_eq!(b["cc"], json!(["cc@example.net"]));
    assert_eq!(b["bcc"], json!(["bcc@example.net"]));
    assert_eq!(
        b["reply_to"],
        json!({"address": "help@example.com", "name": "Help"})
    );
    assert_eq!(b["subject"], "Hello");
    assert_eq!(b["html"], "<p>Hi</p>");
    assert_eq!(b["headers"]["X-Campaign"], "welcome");
    assert!(b["headers"].get("Return-Path").is_none());
    assert!(b["headers"].get("Reply-To").is_none());
}

#[test]
fn sparkpost_sendlayer_outlook_gmail_payloads() {
    let sp = api::sparkpost_request(&email(), "sp-key", "EU");
    assert_eq!(sp.url, "https://api.eu.sparkpost.com/api/v1/transmissions");
    assert_eq!(header(&sp, "Authorization"), "sp-key");
    let b = body_json(&sp);
    assert_eq!(b["recipients"].as_array().unwrap().len(), 3);
    assert_eq!(
        b["recipients"][1]["address"]["header_to"],
        "Jo Doe <jo@example.net>"
    );
    assert_eq!(b["content"]["headers"]["CC"], "cc@example.net");

    let sl = api::sendlayer_request(&email(), "sl-key");
    let b = body_json(&sl);
    assert_eq!(b["ContentType"], "HTML");
    assert_eq!(b["To"][0]["email"], "jo@example.net");
    assert_eq!(b["BCC"][0]["email"], "bcc@example.net");

    let ol = api::outlook_request(&email(), "ms-token");
    assert_eq!(ol.url, "https://graph.microsoft.com/v1.0/me/sendMail");
    let b = body_json(&ol);
    assert_eq!(b["message"]["body"]["contentType"], "HTML");
    assert_eq!(
        b["message"]["toRecipients"][0]["emailAddress"]["address"],
        "jo@example.net"
    );
    assert_eq!(
        b["message"]["internetMessageHeaders"][0]["name"],
        "X-Campaign"
    );
    assert_eq!(b["saveToSentItems"], true);

    let gm = api::gmail_request(&email(), "g-token");
    assert_eq!(header(&gm, "Authorization"), "Bearer g-token");
    let raw = body_json(&gm)["raw"].as_str().unwrap().to_owned();
    use base64::Engine;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(raw)
        .unwrap();
    let decoded = String::from_utf8(decoded).unwrap();
    assert!(decoded.starts_with("Bcc: bcc@example.net\r\n"));
    assert!(decoded.contains("Subject: Hello"));
}

#[test]
fn aws_sigv4_matches_the_published_get_vanilla_vector() {
    let (auth, signature) = ses::SigV4 {
        access_key: "AKIDEXAMPLE",
        secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
        region: "us-east-1",
        service: "service",
        method: "GET",
        host: "example.amazonaws.com",
        path: "/",
        query: "",
        headers: &[],
        payload: b"",
        amz_date: "20150830T123600Z",
    }
    .sign();
    assert_eq!(
        signature,
        "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
    );
    assert!(auth.starts_with(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature="
    ));
}

#[test]
fn ses_request_is_signed_raw_send() {
    let req = ses::ses_request(&email(), "AKID", "secret", "eu-west-1", "20251205T020000Z");
    assert_eq!(
        req.url,
        "https://email.eu-west-1.amazonaws.com/v2/email/outbound-emails"
    );
    assert!(header(&req, "Authorization").starts_with(
        "AWS4-HMAC-SHA256 Credential=AKID/20251205/eu-west-1/ses/aws4_request, SignedHeaders=content-type;host;x-amz-date, Signature="
    ));
    assert_eq!(header(&req, "X-Amz-Date"), "20251205T020000Z");
    let b = body_json(&req);
    assert_eq!(b["Destination"]["BccAddresses"], json!(["bcc@example.net"]));
    assert!(b["Content"]["Raw"]["Data"].as_str().unwrap().len() > 10);
    assert_eq!(mailers::amz_date(1_764_900_000), "20251205T020000Z");
}

#[test]
fn provider_responses_are_interpreted() {
    let resp = |status: u16, body: &str, headers: Vec<(String, String)>| HostHttpResponse {
        status,
        headers,
        body: body.as_bytes().to_vec(),
    };
    assert_eq!(
        api::parse_response(
            "sendgrid",
            &resp(202, "", vec![("X-Message-Id".into(), "sg-1".into())])
        ),
        Ok(Some("sg-1".into()))
    );
    assert_eq!(
        api::parse_response(
            "mailgun",
            &resp(200, r#"{"id":"<m@mg>","message":"Queued"}"#, vec![])
        ),
        Ok(Some("<m@mg>".into()))
    );
    assert_eq!(
        api::parse_response("brevo", &resp(201, r#"{"messageId":"<b@br>"}"#, vec![])),
        Ok(Some("<b@br>".into()))
    );
    assert_eq!(
        api::parse_response(
            "sparkpost",
            &resp(200, r#"{"results":{"id":"sp-9"}}"#, vec![])
        ),
        Ok(Some("sp-9".into()))
    );
    assert_eq!(
        api::parse_response(
            "cloudflare",
            &resp(
                200,
                r#"{"success":true,"errors":[],"messages":[],"result":{"message_id":"<cf-1@example.com>","delivered":["jo@example.net"],"permanent_bounces":[],"queued":[]}}"#,
                vec![]
            )
        ),
        Ok(Some("<cf-1@example.com>".into()))
    );
    let err = api::parse_response(
        "cloudflare",
        &resp(
            200,
            r#"{"success":false,"errors":[{"code":10000,"message":"Authentication error"}]}"#,
            vec![],
        ),
    )
    .unwrap_err();
    assert!(err.contains("Authentication error"));
    let err = api::parse_response(
        "cloudflare",
        &resp(
            200,
            r#"{"success":true,"errors":[],"result":{"message_id":"<cf-2@example.com>","delivered":[],"queued":[],"permanent_bounces":["bad@example.net"],"suppressed_recipients":["optout@example.net"]}}"#,
            vec![],
        ),
    )
    .unwrap_err();
    assert!(err.contains("bad@example.net") && err.contains("optout@example.net"));
    let err = api::parse_response(
        "cloudflare",
        &resp(
            403,
            r#"{"success":false,"errors":[{"code":9109,"message":"Invalid access token"}]}"#,
            vec![],
        ),
    )
    .unwrap_err();
    assert!(err.contains("HTTP 403") && err.contains("Invalid access token"));
    let err = api::parse_response(
        "sendgrid",
        &resp(
            401,
            r#"{"errors":[{"message":"The provided authorization grant is invalid"}]}"#,
            vec![],
        ),
    )
    .unwrap_err();
    assert!(err.contains("HTTP 401") && err.contains("authorization grant is invalid"));
    let err = api::parse_response(
        "postmark",
        &resp(
            200,
            r#"{"ErrorCode":300,"Message":"Invalid email request"}"#,
            vec![],
        ),
    )
    .unwrap_err();
    assert!(err.contains("Invalid email request"));
}

#[test]
fn oauth_urls_token_requests_and_parsing() {
    let url = oauth::authorize_url(
        &oauth::GOOGLE,
        "cid",
        "https://example.com/wp-admin/admin.php?page=wp-mail-smtp&tab=auth",
        "gmail:n1",
    );
    assert!(url.starts_with(
        "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&client_id=cid"
    ));
    assert!(url.contains("access_type=offline"));
    assert!(url.contains("state=gmail%3An1"));
    let req = oauth::token_request(
        &oauth::MICROSOFT,
        "cid",
        "csecret",
        oauth::Grant::Refresh {
            refresh_token: "rt",
        },
    );
    let body = String::from_utf8(req.body).unwrap();
    assert!(body.contains("grant_type=refresh_token") && body.contains("refresh_token=rt"));
    assert!(body.contains("scope=offline_access"));
    let ok = oauth::parse_token_response(&HostHttpResponse {
        status: 200,
        headers: vec![],
        body: br#"{"access_token":"at","refresh_token":"rt2","expires_in":1800}"#.to_vec(),
    })
    .unwrap();
    assert_eq!(ok.access_token, "at");
    assert_eq!(ok.refresh_token.as_deref(), Some("rt2"));
    assert_eq!(ok.expires_in, 1800);
    let err = oauth::parse_token_response(&HostHttpResponse {
        status: 400,
        headers: vec![],
        body: br#"{"error":"invalid_grant","error_description":"Bad Request"}"#.to_vec(),
    })
    .unwrap_err();
    assert!(err.contains("invalid_grant"));
}

#[test]
fn oauth_access_token_refreshes_and_persists_when_expired() {
    let mut cx = TestCtx::new();
    cx.configure(|s| {
        s.set("gmail", "client_id", json!("cid"));
        s.set("gmail", "client_secret", json!("csecret"));
        s.set("gmail", "refresh_token", json!("refresh-1"));
        s.set("gmail", "access_token", json!("old"));
        s.set("gmail", "expires_at", json!(0));
    });
    cx.reply_with(200, r#"{"access_token":"fresh","expires_in":3600}"#, &[]);
    let current = settings::load(&mut cx);
    let mut log = Vec::new();
    let token = oauth::access_token(&mut cx, &current, "gmail", &mut log).unwrap();
    assert_eq!(token, "fresh");
    assert_eq!(cx.http_log[0].url, oauth::GOOGLE.token_url);
    let stored = settings::load(&mut cx);
    assert_eq!(
        settings::secret(&mut cx, &stored, "gmail", "access_token"),
        "fresh"
    );
    assert_eq!(
        settings::secret(&mut cx, &stored, "gmail", "refresh_token"),
        "refresh-1"
    );
    assert_eq!(stored.int("gmail", "expires_at"), cx.now + 3600);
    // Valid token: no further HTTP.
    let n = cx.http_log.len();
    assert_eq!(
        oauth::access_token(&mut cx, &stored, "gmail", &mut log).unwrap(),
        "fresh"
    );
    assert_eq!(cx.http_log.len(), n);
}

fn outgoing(subject: &str, to: &str) -> OutgoingMail {
    let mut m = OutgoingMail::new(Arc::new(MailConfig::default()));
    m.subject = subject.into();
    m.to = vec![(to.into(), String::new())];
    m.from_email = "site@example.com".into();
    m.headers = vec![("X-Source".into(), "woo-orders".into())];
    m.body = "Order #42 shipped".into();
    m
}

#[test]
fn routing_conditions_and_connection_chain() {
    let cond = |property: &str, operator: &str, value: &str| Condition {
        property: property.into(),
        operator: operator.into(),
        value: value.into(),
    };
    let mail = outgoing("Your order shipped", "buyer@shop.test");
    assert!(cond("subject", "contains", "ORDER").matches(&mail));
    assert!(cond("to", "ends", "@shop.test").matches(&mail));
    assert!(cond("to", "is_not", "other@shop.test").matches(&mail));
    assert!(!cond("to", "not_contains", "buyer").matches(&mail));
    assert!(cond("header", "is", "X-Source: woo-orders").matches(&mail));
    assert!(cond("header", "contains", "X-Source").matches(&mail));
    assert!(!cond("header", "contains", "X-Missing").matches(&mail));
    assert!(cond("message", "starts", "order #").matches(&mail));

    let mut s = Settings::defaults();
    s.set("mail", "mailer", json!("smtp"));
    assert_eq!(
        routing::connection_chain(&s, &mail),
        vec!["smtp".to_owned()]
    );
    s.set("backup_connection", "mailer", json!("sendgrid"));
    assert_eq!(
        routing::connection_chain(&s, &mail),
        vec!["smtp".to_owned(), "sendgrid".to_owned()]
    );
    routing::set_routes(
        &mut s,
        &[
            Route {
                enabled: true,
                mailer: "postmark".into(),
                groups: vec![vec![cond("subject", "contains", "invoice")]],
            },
            Route {
                enabled: true,
                mailer: "mailgun".into(),
                groups: vec![
                    vec![cond("subject", "contains", "nope")],
                    vec![
                        cond("to", "ends", "@shop.test"),
                        cond("subject", "contains", "order"),
                    ],
                ],
            },
        ],
    );
    // Disabled smart routing keeps the primary.
    assert_eq!(routing::connection_chain(&s, &mail)[0], "smtp");
    s.set("smart_routing", "enabled", json!(true));
    assert_eq!(
        routing::connection_chain(&s, &mail),
        vec!["mailgun".to_owned(), "sendgrid".to_owned()]
    );
    // Backup equal to the routed mailer is not repeated.
    s.set("backup_connection", "mailer", json!("mailgun"));
    assert_eq!(
        routing::connection_chain(&s, &mail),
        vec!["mailgun".to_owned()]
    );
}

#[test]
fn core_notifications_are_classified_for_email_controls() {
    let c = |subject: &str, to: &str| {
        routing::classify_core_email(subject, "Test Blog", &[to.to_owned()], "admin@example.com")
    };
    assert_eq!(
        c(
            "[Test Blog] Please moderate: \"Hello\"",
            "admin@example.com"
        ),
        Some("dis_comments_awaiting_moderation")
    );
    assert_eq!(
        c("[Test Blog] Comment: \"Hello\"", "a@b.c"),
        Some("dis_comments_published")
    );
    assert_eq!(
        c("[Test Blog] Password Changed", "admin@example.com"),
        Some("dis_password_changed_admin")
    );
    assert_eq!(
        c("[Test Blog] Password Changed", "user@example.com"),
        Some("dis_user_details_changed")
    );
    assert_eq!(
        c("[Test Blog] New User Registration", "admin@example.com"),
        Some("dis_new_user_created_to_admin")
    );
    assert_eq!(
        c("[Test Blog] Login Details", "new@example.com"),
        Some("dis_new_user_created_to_user")
    );
    assert_eq!(
        c(
            "[Test Blog] Some plugins were automatically updated",
            "admin@example.com"
        ),
        Some("dis_auto_updates_plugin_status")
    );
    assert_eq!(
        c(
            "[Test Blog] Your site has updated to WPRS 7.1",
            "admin@example.com"
        ),
        Some("dis_auto_updates_status")
    );
    assert_eq!(
        c(
            "[Test Blog] Action Confirmed: Export Personal Data",
            "admin@example.com"
        ),
        Some("dis_personal_data_user_confirmed")
    );
    assert_eq!(c("Order shipped", "a@b.c"), None);
}

#[test]
fn fallback_site_key_uses_random_entropy_never_zero_entropy_static_key() {
    let mut cx = TestCtx::new();
    // No AUTH_KEY or NONCE_KEY constants defined.
    let key1 = SecretKey::for_site(&mut cx).expect("random fallback key generated");
    let key2 = SecretKey::for_site(&mut cx).expect("persisted fallback key reused");
    let sealed = crypto::encrypt(&key1, "smtp-secret").unwrap();
    assert_eq!(crypto::decrypt(&key2, &sealed).unwrap(), "smtp-secret");
    // Must NEVER decrypt with the zero-entropy static key SecretKey::derive("", "").
    let zero_key = SecretKey::derive("", "");
    assert!(crypto::decrypt(&zero_key, &sealed).is_err());
    // Must NOT decrypt with host_salt("auth")/host_salt("nonce").
    let salt_key = SecretKey::derive("test-salt-auth", "test-salt-nonce");
    assert!(crypto::decrypt(&salt_key, &sealed).is_err());

    // A second fresh site gets an independent random key.
    let mut cx2 = TestCtx::new();
    let other_key = SecretKey::for_site(&mut cx2).expect("second site key");
    assert!(crypto::decrypt(&other_key, &sealed).is_err());

    // When AUTH_KEY and NONCE_KEY are configured, they take precedence without
    // needing or touching the persisted DB fallback key.
    let mut cx3 = TestCtx::new();
    cx3.constants.insert("AUTH_KEY".into(), "const-auth".into());
    cx3.constants
        .insert("NONCE_KEY".into(), "const-nonce".into());
    let const_key = SecretKey::for_site(&mut cx3).expect("constant key");
    let expected = SecretKey::derive("const-auth", "const-nonce");
    let s3 = crypto::encrypt(&const_key, "hello").unwrap();
    assert_eq!(crypto::decrypt(&expected, &s3).unwrap(), "hello");
    assert!(
        !cx3.options
            .contains_key(crypto::OPTION_FALLBACK_KEY.as_bytes())
    );
}

#[test]
fn sendinblue_legacy_group_is_encrypted_and_redacted_everywhere() {
    let mut cx = TestCtx::new();
    let mut raw = Settings::defaults();
    raw.data.insert(
        "sendinblue".into(),
        json!({ "api_key": "xkeysib-direct-secret" }),
    );
    // Direct redacted() must normalize and hide sendinblue.api_key.
    let red = raw.redacted();
    let red_str = red.to_string();
    assert!(!red_str.contains("xkeysib-direct-secret"));
    assert!(red.get("sendinblue").is_none());
    assert_eq!(red["brevo"]["api_key_set"], json!(true));

    // Direct encrypt_secrets() must fold into brevo and encrypt.
    settings::encrypt_secrets(&mut cx, &mut raw).unwrap();
    assert!(raw.data.get("sendinblue").is_none());
    assert!(crypto::is_encrypted(&raw.str("brevo", "api_key")));
    assert_eq!(
        settings::secret(&mut cx, &raw, "brevo", "api_key"),
        "xkeysib-direct-secret"
    );
}

#[test]
fn ses_region_mailgun_domain_and_cloudflare_account_validation_block_injection() {
    // SES region validation
    assert!(ses::try_ses_request(&email(), "AK", "SK", "us-east-1", "20251205T020000Z").is_ok());
    assert!(
        ses::try_ses_request(&email(), "AK", "SK", "us-gov-west-1", "20251205T020000Z").is_ok()
    );
    for bad in [
        "@127.0.0.1:8080/probe#",
        "us-east-1.evil.com",
        "us-east-1/foo",
        "us-east-1?a=b",
        "US-EAST-1",
        "us-east-10",
    ] {
        assert!(
            ses::try_ses_request(&email(), "AK", "SK", bad, "20251205T020000Z").is_err(),
            "expected SES region {bad:?} to be rejected"
        );
    }

    // Mailgun domain validation
    assert!(api::try_mailgun_request(&email(), "k", "mg.example.com", "US").is_ok());
    for bad in [
        "mg.example.com/../../v4/domains",
        "user@mg.example.com",
        "mg.example.com?foo=bar",
        "mg.example.com#frag",
        "mg.example.com:8080",
        "mg.example.com extra",
        "mg..example.com",
        "127.0.0.1",
        "::1",
        "localhost",
    ] {
        assert!(
            api::try_mailgun_request(&email(), "k", bad, "US").is_err(),
            "expected Mailgun domain {bad:?} to be rejected"
        );
    }

    // Cloudflare account ID validation
    assert!(api::try_cloudflare_request(&email(), "023e105f4ecef8ad9ca31a8372d0c353", "t").is_ok());
    for bad in ["../../evil", "abc/def", "abc?x=1", "abc@evil"] {
        assert!(
            api::try_cloudflare_request(&email(), bad, "t").is_err(),
            "expected Cloudflare account_id {bad:?} to be rejected"
        );
    }
}
