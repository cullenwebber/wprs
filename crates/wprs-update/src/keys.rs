//! Ed25519 release keys (ADR 0020).
//!
//! Keys are plain Ed25519 (RFC 8032): a public key is its 32 bytes, a secret
//! key its 32-byte seed, both written as one line of standard base64. Lines
//! starting with `#` in a key file are comments. The release public key is
//! compiled into wprs from `keys/release.pub`; the matching secret key never
//! enters the repository (release.yml reads it from the
//! `WPRS_RELEASE_SIGNING_KEY` secret).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};

/// The release public key file, compiled in.
const RELEASE_PUBLIC_KEY: &str = include_str!("../keys/release.pub");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Parse a key file or a bare base64 line.
    pub fn parse(text: &str) -> Result<Self, String> {
        let bytes = decode_key_text(text)?;
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_base64(&self) -> String {
        STANDARD.encode(self.0)
    }

    /// Short identifier carried in signed envelopes: the first 8 bytes of
    /// the key's SHA-256, in hex.
    pub fn id(&self) -> String {
        let digest = ring::digest::digest(&ring::digest::SHA256, &self.0);
        hex(&digest.as_ref()[..8])
    }

    /// Verify a detached Ed25519 signature over `message`.
    pub fn verify(&self, message: &[u8], signature: &[u8]) -> bool {
        UnparsedPublicKey::new(&ED25519, &self.0)
            .verify(message, signature)
            .is_ok()
    }
}

/// A signing key (its 32-byte seed). Used by the release tool and tests only.
pub struct SecretKey {
    seed: [u8; 32],
    pair: Ed25519KeyPair,
}

impl SecretKey {
    pub fn from_seed(seed: [u8; 32]) -> Result<Self, String> {
        let pair = Ed25519KeyPair::from_seed_unchecked(&seed)
            .map_err(|e| format!("invalid Ed25519 seed: {e}"))?;
        Ok(Self { seed, pair })
    }

    /// A fresh key from the operating system's random source.
    pub fn generate() -> Result<Self, String> {
        let mut seed = [0u8; 32];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut seed)
            .map_err(|_| "the system random source failed".to_string())?;
        Self::from_seed(seed)
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        Self::from_seed(decode_key_text(text)?)
    }

    pub fn to_base64(&self) -> String {
        STANDARD.encode(self.seed)
    }

    pub fn public(&self) -> PublicKey {
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(self.pair.public_key().as_ref());
        PublicKey(bytes)
    }

    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.pair.sign(message).as_ref().to_vec()
    }
}

/// The keys this build trusts: the compiled-in release key.
pub fn trusted_keys() -> Vec<PublicKey> {
    PublicKey::parse(RELEASE_PUBLIC_KEY)
        .map(|k| vec![k])
        .unwrap_or_default()
}

fn decode_key_text(text: &str) -> Result<[u8; 32], String> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .ok_or("empty key")?;
    let bytes = STANDARD
        .decode(line)
        .map_err(|e| format!("key is not base64: {e}"))?;
    bytes
        .try_into()
        .map_err(|_| "an Ed25519 key is 32 bytes".to_string())
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_key_parses() {
        let keys = trusted_keys();
        assert_eq!(keys.len(), 1, "keys/release.pub must hold one key");
        assert_eq!(keys[0].id().len(), 16);
    }

    #[test]
    fn sign_and_verify_round_trip() {
        let secret = SecretKey::generate().unwrap();
        let again = SecretKey::parse(&format!("# comment\n{}\n", secret.to_base64())).unwrap();
        assert_eq!(secret.public(), again.public());
        let public = PublicKey::parse(&secret.public().to_base64()).unwrap();
        let sig = secret.sign(b"hello");
        assert!(public.verify(b"hello", &sig));
        assert!(!public.verify(b"hellO", &sig));
        let other = SecretKey::generate().unwrap().public();
        assert!(!other.verify(b"hello", &sig));
        assert!(PublicKey::parse("AAAA").is_err());
    }
}
