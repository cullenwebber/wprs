//! The release feed (ADR 0020): one signed manifest per channel.
//!
//! On the wire a feed is an envelope whose `payload` is the base64 of the
//! manifest's JSON bytes and whose `signature` is an Ed25519 signature over
//! a domain prefix plus exactly those bytes, so nothing depends on JSON
//! canonicalisation:
//!
//! ```json
//! {"format": "wprs-update-feed/1", "key_id": "…", "payload": "…", "signature": "…"}
//! ```
//!
//! The manifest carries its own channel, generation time and expiry. A
//! client rejects an expired manifest and one older than the newest it has
//! accepted (replay and freeze protection). Each artifact carries its
//! SHA-256 and its own signature over version, target and digest, so an
//! artifact cannot be moved to another version or platform.

use crate::keys::{PublicKey, SecretKey, sha256_hex};
use crate::version::Version;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

pub const FORMAT: &str = "wprs-update-feed/1";
const FEED_CONTEXT: &[u8] = b"wprs-update-feed-v1\0";
const ARTIFACT_CONTEXT: &[u8] = b"wprs-update-artifact-v1\0";
/// Allowed clock skew for a manifest generated "in the future".
pub const CLOCK_SKEW_SECS: i64 = 300;
/// Largest feed accepted.
pub const MAX_FEED_BYTES: usize = 1024 * 1024;
/// Maximum JSON nesting depth permitted in feed envelopes and payloads.
const MAX_JSON_DEPTH: usize = 128;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub format: String,
    pub key_id: String,
    pub payload: String,
    pub signature: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Feed {
    /// `stable` or `beta`.
    pub channel: String,
    /// Unix time the manifest was signed.
    pub generated_at: i64,
    /// Unix time after which the manifest must not be trusted.
    pub expires_at: i64,
    /// Newest first.
    pub releases: Vec<Release>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub version: String,
    pub released_at: i64,
    pub notes_url: String,
    /// The oldest `wprs_db_version` this release can migrate from.
    pub min_db_version: u32,
    /// The `wprs_db_version` this release runs on.
    pub db_version: u32,
    /// A security release (shown as such; auto-installed under `minor`).
    #[serde(default)]
    pub security: bool,
    /// Rust target triple to artifact.
    pub artifacts: BTreeMap<String, Artifact>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    /// The release bundle (`wprs-<version>-<os>-<arch>.tar.gz`).
    pub url: String,
    /// Lower-case hex SHA-256 of the bundle.
    pub sha256: String,
    pub size: u64,
    /// Base64 Ed25519 signature over [`artifact_message`].
    pub signature: String,
}

impl Release {
    pub fn parsed_version(&self) -> Option<Version> {
        Version::parse(&self.version)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedError {
    Malformed(String),
    UnknownKey(String),
    BadSignature,
    WrongChannel { expected: String, got: String },
    NotYetValid { generated_at: i64 },
    Expired { expires_at: i64 },
    Replayed { seen: i64, got: i64 },
}

impl fmt::Display for FeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(why) => write!(f, "the update feed is malformed: {why}"),
            Self::UnknownKey(id) => write!(
                f,
                "the update feed is signed with key {id}, which this build does not trust"
            ),
            Self::BadSignature => f.write_str("the update feed signature is invalid"),
            Self::WrongChannel { expected, got } => write!(
                f,
                "the update feed is for the {got} channel, not {expected}"
            ),
            Self::NotYetValid { generated_at } => write!(
                f,
                "the update feed was signed in the future ({generated_at}); check the server clock"
            ),
            Self::Expired { expires_at } => write!(
                f,
                "the update feed expired at {expires_at}; it may be a stale or replayed copy"
            ),
            Self::Replayed { seen, got } => write!(
                f,
                "the update feed (signed at {got}) is older than one already seen (signed at {seen})"
            ),
        }
    }
}

impl std::error::Error for FeedError {}

fn feed_message(payload: &[u8]) -> Vec<u8> {
    [FEED_CONTEXT, payload].concat()
}

/// What an artifact signature covers: version, target and digest.
pub fn artifact_message(version: &str, target: &str, sha256: &str) -> Vec<u8> {
    [
        ARTIFACT_CONTEXT,
        version.as_bytes(),
        b"\0",
        target.as_bytes(),
        b"\0",
        sha256.as_bytes(),
    ]
    .concat()
}

/// Sign a manifest into an envelope.
pub fn sign(feed: &Feed, key: &SecretKey) -> Result<Envelope, String> {
    let payload = serde_json::to_vec(feed).map_err(|e| e.to_string())?;
    let signature = key.sign(&feed_message(&payload));
    Ok(Envelope {
        format: FORMAT.into(),
        key_id: key.public().id(),
        payload: STANDARD.encode(&payload),
        signature: STANDARD.encode(signature),
    })
}

/// Sign one artifact's bytes for a release and target.
pub fn sign_artifact(key: &SecretKey, version: &str, target: &str, bytes: &[u8]) -> Artifact {
    let sha256 = sha256_hex(bytes);
    let signature = STANDARD.encode(key.sign(&artifact_message(version, target, &sha256)));
    Artifact {
        url: String::new(),
        sha256,
        size: bytes.len() as u64,
        signature,
    }
}

/// Decode an envelope's manifest after checking its signature, without the
/// time and channel checks (the signing tool uses this to re-sign).
pub fn open(bytes: &[u8], keys: &[PublicKey]) -> Result<Feed, FeedError> {
    if bytes.len() > MAX_FEED_BYTES {
        return Err(FeedError::Malformed("larger than 1 MiB".into()));
    }
    check_json_depth(bytes, MAX_JSON_DEPTH).map_err(FeedError::Malformed)?;
    let envelope: Envelope =
        serde_json::from_slice(bytes).map_err(|e| FeedError::Malformed(e.to_string()))?;
    if envelope.format != FORMAT {
        return Err(FeedError::Malformed(format!(
            "unknown format {:?}",
            envelope.format
        )));
    }
    let key = keys
        .iter()
        .find(|k| k.id() == envelope.key_id)
        .ok_or_else(|| FeedError::UnknownKey(envelope.key_id.clone()))?;
    let payload = STANDARD
        .decode(envelope.payload.as_bytes())
        .map_err(|_| FeedError::Malformed("payload is not base64".into()))?;
    let signature = STANDARD
        .decode(envelope.signature.as_bytes())
        .map_err(|_| FeedError::Malformed("signature is not base64".into()))?;
    if !key.verify(&feed_message(&payload), &signature) {
        return Err(FeedError::BadSignature);
    }
    check_json_depth(&payload, MAX_JSON_DEPTH).map_err(FeedError::Malformed)?;
    let feed: Feed =
        serde_json::from_slice(&payload).map_err(|e| FeedError::Malformed(e.to_string()))?;
    validate(&feed)?;
    Ok(feed)
}

fn check_json_depth(bytes: &[u8], max_depth: usize) -> Result<(), String> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for &b in bytes {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
        } else {
            match b {
                b'"' => in_string = true,
                b'[' | b'{' => {
                    depth += 1;
                    if depth > max_depth {
                        return Err(format!("JSON nesting depth exceeds maximum of {max_depth}"));
                    }
                }
                b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    Ok(())
}

/// Verify a feed as a client must before trusting any of it.
///
/// `seen_generated_at` is the generation time of the newest feed this site
/// accepted before (0 for none): an older one is a replay.
pub fn verify(
    bytes: &[u8],
    keys: &[PublicKey],
    channel: &str,
    now: i64,
    seen_generated_at: i64,
) -> Result<Feed, FeedError> {
    let feed = open(bytes, keys)?;
    if feed.channel != channel {
        return Err(FeedError::WrongChannel {
            expected: channel.into(),
            got: feed.channel,
        });
    }
    if feed.generated_at > now + CLOCK_SKEW_SECS {
        return Err(FeedError::NotYetValid {
            generated_at: feed.generated_at,
        });
    }
    if feed.expires_at <= now {
        return Err(FeedError::Expired {
            expires_at: feed.expires_at,
        });
    }
    if feed.generated_at < seen_generated_at {
        return Err(FeedError::Replayed {
            seen: seen_generated_at,
            got: feed.generated_at,
        });
    }
    Ok(feed)
}

/// Check an artifact's bytes against its digest, size and signature.
pub fn verify_artifact(
    keys: &[PublicKey],
    version: &str,
    target: &str,
    artifact: &Artifact,
    bytes: &[u8],
) -> Result<(), String> {
    if bytes.len() as u64 != artifact.size {
        return Err(format!(
            "the download is {} bytes; the feed says {}",
            bytes.len(),
            artifact.size
        ));
    }
    let digest = sha256_hex(bytes);
    if digest != artifact.sha256 {
        return Err(format!(
            "the download's SHA-256 is {digest}; the feed says {}",
            artifact.sha256
        ));
    }
    let signature = STANDARD
        .decode(artifact.signature.as_bytes())
        .map_err(|_| "the artifact signature is not base64".to_string())?;
    let message = artifact_message(version, target, &digest);
    if !keys.iter().any(|k| k.verify(&message, &signature)) {
        return Err("the artifact signature is invalid".into());
    }
    Ok(())
}

fn validate(feed: &Feed) -> Result<(), FeedError> {
    let bad = |why: String| Err(FeedError::Malformed(why));
    if !matches!(feed.channel.as_str(), "stable" | "beta") {
        return bad(format!("unknown channel {:?}", feed.channel));
    }
    if feed.expires_at <= feed.generated_at {
        return bad("expires before it was generated".into());
    }
    for release in &feed.releases {
        if release.parsed_version().is_none() {
            return bad(format!("invalid version {:?}", release.version));
        }
        if release.min_db_version > release.db_version {
            return bad(format!(
                "{}: min_db_version is above db_version",
                release.version
            ));
        }
        for (target, artifact) in &release.artifacts {
            if artifact.sha256.len() != 64
                || !artifact
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return bad(format!("{} {target}: invalid sha256", release.version));
            }
            if !(artifact.url.starts_with("https://") || is_loopback_http(&artifact.url)) {
                return bad(format!(
                    "{} {target}: artifact URLs must be https",
                    release.version
                ));
            }
        }
    }
    Ok(())
}

/// Plain http is allowed only to the loopback interface (local testing).
pub fn is_loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = match host.rsplit_once(':') {
        Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) && !h.is_empty() => h,
        _ => host,
    };
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn release(version: &str, key: &SecretKey) -> Release {
        let target = "x86_64-unknown-linux-gnu";
        let mut artifact = sign_artifact(key, version, target, version.as_bytes());
        artifact.url = format!("https://example.test/wprs-{version}.tar.gz");
        Release {
            version: version.into(),
            released_at: NOW - 100,
            notes_url: "https://example.test/notes".into(),
            min_db_version: 1,
            db_version: 1,
            security: false,
            artifacts: BTreeMap::from([(target.into(), artifact)]),
        }
    }

    fn feed(key: &SecretKey) -> Feed {
        Feed {
            channel: "stable".into(),
            generated_at: NOW - 60,
            expires_at: NOW + 86_400,
            releases: vec![release("1.0.1", key), release("1.0.0", key)],
        }
    }

    fn signed(feed: &Feed, key: &SecretKey) -> Vec<u8> {
        serde_json::to_vec(&sign(feed, key).unwrap()).unwrap()
    }

    #[test]
    fn good_feed_verifies() {
        let key = SecretKey::generate().unwrap();
        let bytes = signed(&feed(&key), &key);
        let got = verify(&bytes, &[key.public()], "stable", NOW, 0).unwrap();
        assert_eq!(got, feed(&key));
    }

    #[test]
    fn wrong_key_and_bad_signature_refused() {
        let key = SecretKey::generate().unwrap();
        let other = SecretKey::generate().unwrap();
        let bytes = signed(&feed(&key), &key);
        assert!(matches!(
            verify(&bytes, &[other.public()], "stable", NOW, 0),
            Err(FeedError::UnknownKey(_))
        ));
        // A different key that claims the trusted key's id.
        let mut forged = sign(&feed(&key), &other).unwrap();
        forged.key_id = key.public().id();
        let forged = serde_json::to_vec(&forged).unwrap();
        assert_eq!(
            verify(&forged, &[key.public()], "stable", NOW, 0),
            Err(FeedError::BadSignature)
        );
    }

    #[test]
    fn tampered_payload_refused() {
        let key = SecretKey::generate().unwrap();
        let mut envelope = sign(&feed(&key), &key).unwrap();
        let mut payload = STANDARD.decode(&envelope.payload).unwrap();
        let text = String::from_utf8(payload.clone()).unwrap();
        payload = text.replacen("1.0.1", "9.9.9", 1).into_bytes();
        envelope.payload = STANDARD.encode(payload);
        let bytes = serde_json::to_vec(&envelope).unwrap();
        assert_eq!(
            verify(&bytes, &[key.public()], "stable", NOW, 0),
            Err(FeedError::BadSignature)
        );
    }

    #[test]
    fn expired_future_replayed_and_channel_refused() {
        let key = SecretKey::generate().unwrap();
        let bytes = signed(&feed(&key), &key);
        let keys = [key.public()];
        assert!(matches!(
            verify(&bytes, &keys, "stable", NOW + 86_400, 0),
            Err(FeedError::Expired { .. })
        ));
        assert!(matches!(
            verify(&bytes, &keys, "stable", NOW - 1000, 0),
            Err(FeedError::NotYetValid { .. })
        ));
        assert!(matches!(
            verify(&bytes, &keys, "stable", NOW, NOW),
            Err(FeedError::Replayed { .. })
        ));
        assert!(matches!(
            verify(&bytes, &keys, "beta", NOW, 0),
            Err(FeedError::WrongChannel { .. })
        ));
        // The same feed again is not a replay.
        assert!(verify(&bytes, &keys, "stable", NOW, NOW - 60).is_ok());
    }

    #[test]
    fn malformed_feeds_refused() {
        let key = SecretKey::generate().unwrap();
        let keys = [key.public()];
        assert!(matches!(
            verify(b"not json", &keys, "stable", NOW, 0),
            Err(FeedError::Malformed(_))
        ));
        let mut f = feed(&key);
        f.releases[0].artifacts.values_mut().next().unwrap().url =
            "http://example.test/x.tar.gz".into();
        assert!(matches!(
            verify(&signed(&f, &key), &keys, "stable", NOW, 0),
            Err(FeedError::Malformed(_))
        ));
        let mut f = feed(&key);
        f.releases[0].version = "latest".into();
        assert!(matches!(
            verify(&signed(&f, &key), &keys, "stable", NOW, 0),
            Err(FeedError::Malformed(_))
        ));
    }

    #[test]
    fn artifact_signatures_bind_version_and_target() {
        let key = SecretKey::generate().unwrap();
        let keys = [key.public()];
        let target = "x86_64-unknown-linux-gnu";
        let artifact = sign_artifact(&key, "1.0.1", target, b"bundle");
        assert!(verify_artifact(&keys, "1.0.1", target, &artifact, b"bundle").is_ok());
        assert!(verify_artifact(&keys, "1.0.1", target, &artifact, b"bundlE").is_err());
        assert!(verify_artifact(&keys, "1.0.2", target, &artifact, b"bundle").is_err());
        assert!(
            verify_artifact(&keys, "1.0.1", "aarch64-apple-darwin", &artifact, b"bundle").is_err()
        );
        let other = SecretKey::generate().unwrap();
        assert!(verify_artifact(&[other.public()], "1.0.1", target, &artifact, b"bundle").is_err());
    }

    #[test]
    fn loopback_http_only() {
        assert!(is_loopback_http("http://127.0.0.1:8000/x"));
        assert!(is_loopback_http("http://localhost/x"));
        assert!(!is_loopback_http("http://127.0.0.1.evil.test/x"));
        assert!(!is_loopback_http("http://example.test/x"));
    }

    #[test]
    fn envelope_rejects_unknown_fields_and_deep_json_nesting() {
        let key = SecretKey::generate().unwrap();
        let keys = [key.public()];
        let unknown = br#"{"format":"wprs-update-feed/1","key_id":"k","payload":"","signature":"","extra":1}"#;
        assert!(matches!(open(unknown, &keys), Err(FeedError::Malformed(_))));

        let deep = format!(
            r#"{{"format":"wprs-update-feed/1","key_id":"k","payload":"","signature":"","x":{}{}}}"#,
            "[".repeat(5000),
            "]".repeat(5000)
        );
        assert!(matches!(
            open(deep.as_bytes(), &keys),
            Err(FeedError::Malformed(_))
        ));
    }
}
