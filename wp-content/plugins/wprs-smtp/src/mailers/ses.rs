//! Amazon SES v2 `SendEmail` (raw MIME) signed with AWS Signature Version 4.

use super::Email;
use base64::Engine;
use ring::{digest, hmac};
use serde_json::json;
use wprs_sdk::HostHttpRequest;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(data: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, data).as_ref())
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    hmac::sign(&key, data).as_ref().to_vec()
}

/// Inputs for one SigV4 signature.
pub struct SigV4<'a> {
    pub access_key: &'a str,
    pub secret_key: &'a str,
    pub region: &'a str,
    pub service: &'a str,
    pub method: &'a str,
    pub host: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    /// Extra signed headers (lower-case names), besides `host` and `x-amz-date`.
    pub headers: &'a [(&'a str, &'a str)],
    pub payload: &'a [u8],
    /// `YYYYMMDDTHHMMSSZ`.
    pub amz_date: &'a str,
}

impl SigV4<'_> {
    /// `(Authorization header value, signature)`.
    pub fn sign(&self) -> (String, String) {
        let date = &self.amz_date[..8];
        let mut headers: Vec<(String, String)> = self
            .headers
            .iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_owned()))
            .collect();
        headers.push(("host".into(), self.host.to_owned()));
        headers.push(("x-amz-date".into(), self.amz_date.to_owned()));
        headers.sort();
        let canonical_headers: String = headers.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
        let signed_headers = headers
            .iter()
            .map(|(k, _)| k.as_str())
            .collect::<Vec<_>>()
            .join(";");
        let canonical_request = format!(
            "{}\n{}\n{}\n{}\n{}\n{}",
            self.method,
            self.path,
            self.query,
            canonical_headers,
            signed_headers,
            sha256_hex(self.payload)
        );
        let scope = format!("{date}/{}/{}/aws4_request", self.region, self.service);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{}\n{scope}\n{}",
            self.amz_date,
            sha256_hex(canonical_request.as_bytes())
        );
        let k_date = hmac_sha256(
            format!("AWS4{}", self.secret_key).as_bytes(),
            date.as_bytes(),
        );
        let k_region = hmac_sha256(&k_date, self.region.as_bytes());
        let k_service = hmac_sha256(&k_region, self.service.as_bytes());
        let k_signing = hmac_sha256(&k_service, b"aws4_request");
        let signature = hex(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
        (
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
                self.access_key
            ),
            signature,
        )
    }
}

/// Validated SES v2 `POST /v2/email/outbound-emails` with `Content.Raw`.
pub fn try_ses_request(
    email: &Email,
    access_key: &str,
    secret_key: &str,
    region: &str,
    amz_date: &str,
) -> Result<HostHttpRequest, String> {
    let trimmed = region.trim();
    let region = if trimmed.is_empty() {
        "us-east-1"
    } else if super::defs::is_valid_ses_region(trimmed) {
        trimmed
    } else {
        return Err(
            "Amazon SES Region must be a valid AWS region identifier (e.g. us-east-1).".into(),
        );
    };
    let host = format!("email.{region}.amazonaws.com");
    let to: Vec<&String> = email.to.iter().map(|(e, _)| e).collect();
    let cc: Vec<&String> = email.cc.iter().map(|(e, _)| e).collect();
    let bcc: Vec<&String> = email.bcc.iter().map(|(e, _)| e).collect();
    let body = json!({
        "FromEmailAddress": super::api::format_address(&(email.from_email.clone(), email.from_name.clone())),
        "Destination": {
            "ToAddresses": to,
            "CcAddresses": cc,
            "BccAddresses": bcc,
        },
        "Content": {
            "Raw": { "Data": base64::engine::general_purpose::STANDARD.encode(&email.raw) }
        }
    });
    let payload = serde_json::to_vec(&body).unwrap_or_default();
    let (authorization, _) = SigV4 {
        access_key: access_key.trim(),
        secret_key: secret_key.trim(),
        region,
        service: "ses",
        method: "POST",
        host: &host,
        path: "/v2/email/outbound-emails",
        query: "",
        headers: &[("content-type", "application/json")],
        payload: &payload,
        amz_date,
    }
    .sign();
    Ok(HostHttpRequest {
        method: "POST".into(),
        url: format!("https://{host}/v2/email/outbound-emails"),
        headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("X-Amz-Date".into(), amz_date.to_owned()),
            ("Authorization".into(), authorization),
        ],
        body: payload,
        timeout: super::api::TIMEOUT,
    })
}

/// SES v2 `POST /v2/email/outbound-emails` with `Content.Raw`.
///
/// Panics if `region` is not a valid AWS region identifier; prefer
/// [`try_ses_request`] on untrusted input.
pub fn ses_request(
    email: &Email,
    access_key: &str,
    secret_key: &str,
    region: &str,
    amz_date: &str,
) -> HostHttpRequest {
    try_ses_request(email, access_key, secret_key, region, amz_date)
        .expect("Amazon SES region must be valid")
}
