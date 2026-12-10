//! Cryptographic helpers for WPRS Commerce:
//! - CSPRNG token generation (session keys, order keys, REST API `ck_`/`cs_` keys)
//! - SHA-256 hashing for consumer keys
//! - HMAC-SHA256 signing & constant-time verification for outbound webhooks and
//!   inbound Stripe `Stripe-Signature` headers.

use base64::Engine as _;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

/// Generate `num_bytes` of cryptographically secure random hex (length = `2 * num_bytes`).
///
/// Fails closed if the OS CSPRNG is unavailable rather than falling back to weak entropy.
pub fn random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    getrandom::fill(&mut buf).expect("OS CSPRNG unavailable for random_hex");
    hex_encode(&buf)
}

/// Generate a WooCommerce-style order key (`wc_order_<16 hex>`).
pub fn generate_order_key() -> String {
    format!("wc_order_{}", random_hex(8))
}

/// Generate a guest cart session key (`wcs_<32 hex>`).
pub fn generate_session_key() -> String {
    format!("wcs_{}", random_hex(16))
}

/// Generate a WooCommerce-compatible REST API keypair `(consumer_key, consumer_secret)`.
pub fn generate_api_keypair() -> (String, String) {
    (
        format!("ck_{}", random_hex(20)),
        format!("cs_{}", random_hex(20)),
    )
}

/// SHA-256 lowercase hex digest of `input`.
pub fn sha256_hex(input: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hex_encode(&hasher.finalize())
}

/// Compute HMAC-SHA256 digest bytes.
pub fn hmac_sha256_bytes(secret: &[u8], message: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(message);
    mac.finalize().into_bytes().to_vec()
}

/// WooCommerce outbound webhook signature: `base64(HMAC-SHA256(secret, body))`.
pub fn sign_webhook_base64(secret: &str, payload: &[u8]) -> String {
    let mac = hmac_sha256_bytes(secret.as_bytes(), payload);
    base64::engine::general_purpose::STANDARD.encode(mac)
}

/// Compute lowercase hex HMAC-SHA256 (used by Stripe `Stripe-Signature`).
pub fn hmac_sha256_hex(secret: &str, message: &[u8]) -> String {
    hex_encode(&hmac_sha256_bytes(secret.as_bytes(), message))
}

/// Verify a Stripe `Stripe-Signature` header (`t=<ts>,v1=<hex>,...`) against
/// `webhook_secret`, `payload`, and `now_unix` (allowing +/- 300s clock skew).
pub fn verify_stripe_signature(
    header: &str,
    payload: &[u8],
    webhook_secret: &str,
    now_unix: i64,
) -> Result<(), String> {
    if webhook_secret.is_empty() {
        return Err("Stripe webhook secret is not configured".into());
    }
    let mut timestamp: Option<i64> = None;
    let mut signatures: Vec<&str> = Vec::new();
    for part in header.split(',') {
        let mut kv = part.trim().splitn(2, '=');
        let k = kv.next().unwrap_or("");
        let v = kv.next().unwrap_or("");
        match k {
            "t" => {
                timestamp = v.parse::<i64>().ok();
            }
            "v1" if !v.is_empty() => signatures.push(v),
            _ => {}
        }
    }
    let ts = timestamp.ok_or_else(|| "Missing timestamp in Stripe-Signature".to_string())?;
    if signatures.is_empty() {
        return Err("Missing v1 signature in Stripe-Signature".into());
    }
    if (now_unix - ts).abs() > 300 {
        return Err("Stripe webhook timestamp outside 5-minute tolerance window".into());
    }
    let mut signed_payload = Vec::with_capacity(32 + payload.len());
    signed_payload.extend_from_slice(ts.to_string().as_bytes());
    signed_payload.push(b'.');
    signed_payload.extend_from_slice(payload);
    let expected = hmac_sha256_hex(webhook_secret, &signed_payload);
    if signatures
        .iter()
        .any(|sig| constant_time_eq(sig.as_bytes(), expected.as_bytes()))
    {
        Ok(())
    } else {
        Err("Invalid Stripe-Signature digest".into())
    }
}

/// Parse an HTTP `Authorization: Basic <base64>` header into `(username, password)`.
pub fn parse_basic_auth(header: &str) -> Option<(String, String)> {
    let encoded = header
        .trim()
        .strip_prefix("Basic ")
        .or_else(|| header.trim().strip_prefix("basic "))?
        .trim();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let text = String::from_utf8(decoded).ok()?;
    let (user, pass) = text.split_once(':')?;
    Some((user.to_owned(), pass.to_owned()))
}

/// Constant-time byte slice comparison.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}
