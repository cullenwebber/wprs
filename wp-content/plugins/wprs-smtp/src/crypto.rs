//! Encryption at rest for SMTP passwords, API keys and OAuth tokens.
//!
//! Secrets are sealed with AES-256-GCM under a key derived (HKDF-SHA256) from
//! the site's `AUTH_KEY` and `NONCE_KEY` constants in `wp-config.php`, so a
//! database dump alone does not reveal them. Defining strong `AUTH_KEY` and
//! `NONCE_KEY` constants is strongly preferred; when those constants are unset,
//! a cryptographically random 32-byte key is generated via the OS CSPRNG
//! (`ring::rand::SystemRandom` / `getrandom`) and persisted in `wp_options`
//! (`wp_mail_smtp_crypto_key`, autoload disabled). This module never falls back
//! to a zero-entropy static key.
//! Stored form: `wprs-enc:v1:<base64(nonce || ciphertext || tag)>`.

use base64::Engine;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf;
use ring::rand::{SecureRandom, SystemRandom};
use wprs_php::Value;
use wprs_sdk::PluginHost;

/// Prefix marking an encrypted value.
pub const PREFIX: &str = "wprs-enc:v1:";

/// Option storing the persisted 32-byte random fallback key when `AUTH_KEY` /
/// `NONCE_KEY` constants are not configured.
pub const OPTION_FALLBACK_KEY: &str = "wp_mail_smtp_crypto_key";

const INFO: &[u8] = b"wprs-mail-smtp/secret-encryption/v1";

/// A derived 256-bit encryption key.
#[derive(Clone)]
pub struct SecretKey([u8; 32]);

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretKey(<redacted>)")
    }
}

struct Len32;
impl hkdf::KeyType for Len32 {
    fn len(&self) -> usize {
        32
    }
}

impl SecretKey {
    /// Derive a key from arbitrary input key material.
    pub fn derive(auth_key: &str, nonce_key: &str) -> Self {
        let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, b"wprs-mail-smtp");
        let mut ikm = Vec::with_capacity(auth_key.len() + nonce_key.len() + 1);
        ikm.extend_from_slice(auth_key.as_bytes());
        ikm.push(0);
        ikm.extend_from_slice(nonce_key.as_bytes());
        let prk = salt.extract(&ikm);
        let mut out = [0u8; 32];
        prk.expand(&[INFO], Len32)
            .and_then(|okm| okm.fill(&mut out))
            .expect("HKDF output length 32 is valid");
        Self(out)
    }

    fn from_entropy(bytes: &[u8; 32], extra: &str) -> Self {
        let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, b"wprs-mail-smtp");
        let mut ikm = Vec::with_capacity(32 + 1 + extra.len());
        ikm.extend_from_slice(bytes);
        ikm.push(0);
        ikm.extend_from_slice(extra.as_bytes());
        let prk = salt.extract(&ikm);
        let mut out = [0u8; 32];
        prk.expand(&[INFO], Len32)
            .and_then(|okm| okm.fill(&mut out))
            .expect("HKDF output length 32 is valid");
        Self(out)
    }

    fn load_persisted_entropy<C: PluginHost>(cx: &mut C) -> Option<[u8; 32]> {
        let Ok(Value::String(raw)) = wprs_options::get(cx, OPTION_FALLBACK_KEY, None) else {
            return None;
        };
        let encoded = std::str::from_utf8(&raw).ok()?.trim();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()?;
        decoded.try_into().ok()
    }

    fn load_or_create_entropy<C: PluginHost>(cx: &mut C) -> Result<[u8; 32], String> {
        if let Some(existing) = Self::load_persisted_entropy(cx) {
            return Ok(existing);
        }
        let mut random = [0u8; 32];
        SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| "secure random source unavailable for mailer secret key".to_string())?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(random);
        let inserted = wprs_options::add(
            cx,
            OPTION_FALLBACK_KEY,
            Value::String(encoded.into_bytes()),
            &Value::Bool(false),
        )
        .map_err(|e| format!("failed to persist generated mailer secret key: {e}"))?;
        if !inserted {
            if let Some(existing) = Self::load_persisted_entropy(cx) {
                return Ok(existing);
            }
            let encoded = base64::engine::general_purpose::STANDARD.encode(random);
            wprs_options::update(
                cx,
                OPTION_FALLBACK_KEY,
                Value::String(encoded.into_bytes()),
                &Value::Bool(false),
            )
            .map_err(|e| format!("failed to store generated mailer secret key: {e}"))?;
        }
        Ok(random)
    }

    /// Resolve the site key: prefers `AUTH_KEY` + `NONCE_KEY` constants whenever
    /// configured; otherwise loads or generates and persists a random 32-byte key
    /// via OS entropy (`SystemRandom` / `getrandom`). Fails closed if entropy or
    /// persistence fails and never falls back to `SecretKey::derive("", "")`.
    pub fn for_site<C: PluginHost>(cx: &mut C) -> Result<Self, String> {
        let auth = cx
            .host_constant("AUTH_KEY")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let nonce = cx
            .host_constant("NONCE_KEY")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        match (auth, nonce) {
            (Some(a), Some(n)) => Ok(Self::derive(&a, &n)),
            (Some(c), None) | (None, Some(c)) => {
                let entropy = Self::load_or_create_entropy(cx)?;
                Ok(Self::from_entropy(&entropy, &c))
            }
            (None, None) => {
                let entropy = Self::load_or_create_entropy(cx)?;
                Ok(Self::from_entropy(&entropy, ""))
            }
        }
    }

    /// Resolve the site key for decryption without generating a new fallback key.
    pub fn for_site_existing<C: PluginHost>(cx: &mut C) -> Result<Self, String> {
        let auth = cx
            .host_constant("AUTH_KEY")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let nonce = cx
            .host_constant("NONCE_KEY")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        match (auth, nonce) {
            (Some(a), Some(n)) => Ok(Self::derive(&a, &n)),
            (Some(c), None) | (None, Some(c)) => {
                let entropy = Self::load_persisted_entropy(cx)
                    .ok_or_else(|| "mailer secret encryption key is not initialized".to_string())?;
                Ok(Self::from_entropy(&entropy, &c))
            }
            (None, None) => {
                let entropy = Self::load_persisted_entropy(cx)
                    .ok_or_else(|| "mailer secret encryption key is not initialized".to_string())?;
                Ok(Self::from_entropy(&entropy, ""))
            }
        }
    }

    fn sealing_key(&self) -> LessSafeKey {
        LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &self.0).expect("32-byte AES-256 key"))
    }
}

/// True when `value` is in encrypted storage form.
pub fn is_encrypted(value: &str) -> bool {
    value.starts_with(PREFIX)
}

/// Encrypt `plaintext`. Empty input stays empty; already-encrypted input is returned unchanged.
pub fn encrypt(key: &SecretKey, plaintext: &str) -> Result<String, String> {
    if plaintext.is_empty() || is_encrypted(plaintext) {
        return Ok(plaintext.to_owned());
    }
    let mut nonce_bytes = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce_bytes)
        .map_err(|_| "secure random source unavailable".to_string())?;
    let mut in_out = plaintext.as_bytes().to_vec();
    key.sealing_key()
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(PREFIX.as_bytes()),
            &mut in_out,
        )
        .map_err(|_| "encryption failed".to_string())?;
    let mut packed = nonce_bytes.to_vec();
    packed.extend_from_slice(&in_out);
    Ok(format!(
        "{PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(packed)
    ))
}

/// Decrypt a stored value. Plaintext (legacy or constant-provided) input is
/// returned unchanged; an undecryptable value (rotated keys) yields `Err`.
pub fn decrypt(key: &SecretKey, stored: &str) -> Result<String, String> {
    let Some(encoded) = stored.strip_prefix(PREFIX) else {
        return Ok(stored.to_owned());
    };
    let packed = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|_| "stored secret is not valid base64".to_string())?;
    if packed.len() < NONCE_LEN + AES_256_GCM.tag_len() {
        return Err("stored secret is truncated".into());
    }
    let (nonce, sealed) = packed.split_at(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| "bad nonce".to_string())?;
    let mut in_out = sealed.to_vec();
    let plain = key
        .sealing_key()
        .open_in_place(nonce, Aad::from(PREFIX.as_bytes()), &mut in_out)
        .map_err(|_| {
            "stored secret could not be decrypted (AUTH_KEY or NONCE_KEY changed?)".to_string()
        })?;
    String::from_utf8(plain.to_vec()).map_err(|_| "stored secret is not UTF-8".to_string())
}

/// Mask a secret for display (`••••••••abcd`).
pub fn mask(secret: &str) -> String {
    if secret.is_empty() {
        return String::new();
    }
    if secret.chars().count() <= 8 {
        return "••••••••".into();
    }
    let tail: String = secret
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("••••••••{tail}")
}
