#![forbid(unsafe_code)]
//! `wprs-release`: the release-side half of the updater (ADR 0020).
//!
//! ```text
//! wprs-release keygen --out-dir ~/.wprs-release-keys
//! wprs-release sign-feed --key-env WPRS_RELEASE_SIGNING_KEY --channel stable \
//!     --version 1.0.1 --notes-url https://… --db-version 1 --min-db-version 1 \
//!     --artifact x86_64-unknown-linux-gnu=dist/wprs-1.0.1-linux-x86_64.tar.gz=https://…/wprs-1.0.1-linux-x86_64.tar.gz \
//!     [--previous stable.json] [--valid-days 14] --out stable.json
//! wprs-release refresh-feed --key-env WPRS_RELEASE_SIGNING_KEY --in stable.json --out stable.json
//! wprs-release verify-feed --public-key keys/release.pub --channel stable stable.json
//! ```

use std::collections::BTreeMap;
use std::path::PathBuf;
use wprs_update::feed::{self, Feed, Release};
use wprs_update::keys::{PublicKey, SecretKey};

/// Older releases kept in a feed (for `wprs update install --version`).
const KEEP_RELEASES: usize = 20;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("wprs-release: {e}");
        std::process::exit(1);
    }
}

struct Args {
    values: Vec<(String, String)>,
    positional: Vec<String>,
}

impl Args {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut values = Vec::new();
        let mut positional = Vec::new();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if let Some(name) = a.strip_prefix("--") {
                let (name, value) = match name.split_once('=') {
                    Some((n, v)) => (n.to_string(), v.to_string()),
                    None => (
                        name.to_string(),
                        it.next().ok_or(format!("--{name} needs a value"))?.clone(),
                    ),
                };
                values.push((name, value));
            } else {
                positional.push(a.clone());
            }
        }
        Ok(Self { values, positional })
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn need(&self, name: &str) -> Result<&str, String> {
        self.get(name).ok_or(format!("--{name} is required"))
    }

    fn all(&self, name: &str) -> Vec<&str> {
        self.values
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    fn secret(&self) -> Result<SecretKey, String> {
        let text = if let Some(var) = self.get("key-env") {
            std::env::var(var).map_err(|_| format!("${var} is not set"))?
        } else {
            let path = self.need("key")?;
            std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?
        };
        SecretKey::parse(&text)
    }
}

fn run(raw: &[String]) -> Result<(), String> {
    let Some((command, rest)) = raw.split_first() else {
        return Err(
            "usage: wprs-release keygen|public-key|sign-feed|refresh-feed|verify-feed …".into(),
        );
    };
    let args = Args::parse(rest)?;
    match command.as_str() {
        "keygen" => keygen(&args),
        "public-key" => {
            println!("{}", args.secret()?.public().to_base64());
            Ok(())
        }
        "sign-feed" => sign_feed(&args),
        "refresh-feed" => refresh_feed(&args),
        "verify-feed" => verify_feed(&args),
        other => Err(format!("unknown command {other}")),
    }
}

fn keygen(args: &Args) -> Result<(), String> {
    let dir = PathBuf::from(args.need("out-dir")?);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let secret_path = dir.join("release.key");
    if secret_path.exists() {
        return Err(format!("{} exists; not overwriting", secret_path.display()));
    }
    let key = SecretKey::generate()?;
    write_private(
        &secret_path,
        &format!(
            "# wprs release signing key (Ed25519 seed). Keep secret; never commit.\n{}\n",
            key.to_base64()
        ),
    )?;
    let public = key.public();
    std::fs::write(
        dir.join("release.pub"),
        format!(
            "# wprs release public key, id {}\n{}\n",
            public.id(),
            public.to_base64()
        ),
    )
    .map_err(|e| e.to_string())?;
    println!("{}", public.to_base64());
    Ok(())
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn write_private(path: &std::path::Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| e.to_string())
}

fn valid_secs(args: &Args) -> Result<i64, String> {
    let days: i64 = args
        .get("valid-days")
        .unwrap_or("14")
        .parse()
        .map_err(|_| "--valid-days must be a number")?;
    if !(1..=90).contains(&days) {
        return Err("--valid-days must be 1 to 90".into());
    }
    Ok(days * 86_400)
}

fn sign_feed(args: &Args) -> Result<(), String> {
    let key = args.secret()?;
    let channel = args.need("channel")?.to_string();
    if !matches!(channel.as_str(), "stable" | "beta") {
        return Err(format!(
            "unknown channel {channel:?}; expected stable or beta"
        ));
    }
    let version = args.need("version")?.trim_start_matches('v').to_string();
    validate_release_version_for_channel(&version, &channel)?;
    let number = |name: &str| -> Result<u32, String> {
        args.need(name)?
            .parse()
            .map_err(|_| format!("--{name} must be a number"))
    };
    let now = wprs_update::now();
    let mut artifacts = BTreeMap::new();
    for spec in args.all("artifact") {
        let mut parts = spec.splitn(3, '=');
        let (Some(target), Some(path), Some(url)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err(format!("--artifact {spec}: expected TARGET=PATH=URL"));
        };
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let mut artifact = feed::sign_artifact(&key, &version, target, &bytes);
        artifact.url = url.to_string();
        artifacts.insert(target.to_string(), artifact);
    }
    if artifacts.is_empty() {
        return Err("at least one --artifact is required".into());
    }
    let release = Release {
        version: version.clone(),
        released_at: now,
        notes_url: args.need("notes-url")?.to_string(),
        min_db_version: number("min-db-version")?,
        db_version: number("db-version")?,
        security: args
            .get("security")
            .is_some_and(|v| v == "true" || v == "1"),
        artifacts,
    };
    let mut releases = vec![release];
    if let Some(previous) = args.get("previous")
        && let Ok(bytes) = std::fs::read(previous)
    {
        // Keep older releases from the current feed only if it verifies AND matches the channel.
        let prev = merge_previous_releases(&bytes, &key.public(), &channel, &version)
            .map_err(|e| format!("{previous}: {e}"))?;
        releases.extend(prev);
    }
    releases.sort_by_key(|r| std::cmp::Reverse(r.parsed_version()));
    releases.truncate(KEEP_RELEASES);
    let manifest = Feed {
        channel,
        generated_at: now,
        expires_at: now + valid_secs(args)?,
        releases,
    };
    write_feed(args, &manifest, &key)
}

fn refresh_feed(args: &Args) -> Result<(), String> {
    let key = args.secret()?;
    let input = args.need("in")?;
    let bytes = std::fs::read(input).map_err(|e| format!("{input}: {e}"))?;
    let mut manifest = feed::open(&bytes, &[key.public()]).map_err(|e| e.to_string())?;
    let now = wprs_update::now();
    manifest.generated_at = now;
    manifest.expires_at = now + valid_secs(args)?;
    write_feed(args, &manifest, &key)
}

fn write_feed(args: &Args, manifest: &Feed, key: &SecretKey) -> Result<(), String> {
    let envelope = feed::sign(manifest, key)?;
    let out = args.need("out")?;
    let text = serde_json::to_string_pretty(&envelope).map_err(|e| e.to_string())?;
    std::fs::write(out, text + "\n").map_err(|e| format!("{out}: {e}"))?;
    eprintln!(
        "signed {} feed with {} release(s), expires at {}",
        manifest.channel,
        manifest.releases.len(),
        manifest.expires_at
    );
    Ok(())
}

fn verify_feed(args: &Args) -> Result<(), String> {
    let keys = match args.get("public-key") {
        Some(path) => vec![PublicKey::parse(
            &std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?,
        )?],
        None => wprs_update::keys::trusted_keys(),
    };
    let path = args.positional.first().ok_or("feed file required")?;
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let manifest = feed::verify(
        &bytes,
        &keys,
        args.get("channel").unwrap_or("stable"),
        wprs_update::now(),
        0,
    )
    .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn validate_release_version_for_channel(version: &str, channel: &str) -> Result<(), String> {
    let parsed = wprs_update::version::Version::parse(version)
        .ok_or_else(|| format!("invalid version {version:?}"))?;
    if channel == "stable" && parsed.is_prerelease() {
        return Err(format!(
            "cannot publish prerelease version {version} to the stable channel"
        ));
    }
    Ok(())
}

fn merge_previous_releases(
    previous_bytes: &[u8],
    pubkey: &PublicKey,
    channel: &str,
    new_version: &str,
) -> Result<Vec<Release>, String> {
    let old =
        feed::open(previous_bytes, std::slice::from_ref(pubkey)).map_err(|e| e.to_string())?;
    if old.channel != channel {
        return Err(format!(
            "previous feed channel is {:?}, expected {:?}",
            old.channel, channel
        ));
    }
    Ok(old
        .releases
        .into_iter()
        .filter(|r| {
            r.version != new_version
                && (channel != "stable" || r.parsed_version().is_some_and(|v| !v.is_prerelease()))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_signed_feed(key: &SecretKey, channel: &str, version: &str) -> Vec<u8> {
        let mut artifacts = BTreeMap::new();
        let mut art = feed::sign_artifact(key, version, "x86_64-unknown-linux-gnu", b"bin");
        art.url = format!("https://example.test/wprs-{version}.tar.gz");
        artifacts.insert("x86_64-unknown-linux-gnu".into(), art);
        let manifest = Feed {
            channel: channel.into(),
            generated_at: 1000,
            expires_at: 2000,
            releases: vec![Release {
                version: version.into(),
                released_at: 1000,
                notes_url: "https://example.test/notes".into(),
                min_db_version: 1,
                db_version: 1,
                security: false,
                artifacts,
            }],
        };
        serde_json::to_vec(&feed::sign(&manifest, key).unwrap()).unwrap()
    }

    #[test]
    fn previous_feed_rejects_cross_channel_merge_and_stable_prerelease() {
        let key = SecretKey::generate().unwrap();
        let beta_bytes = make_signed_feed(&key, "beta", "1.2.0-beta.1");
        let err = merge_previous_releases(&beta_bytes, &key.public(), "stable", "1.1.0")
            .expect_err("beta --previous feed must be rejected when signing stable");
        assert!(err.contains("channel"), "got: {err}");

        assert!(
            validate_release_version_for_channel("1.2.0-beta.1", "stable").is_err(),
            "prerelease version must not be published to stable channel"
        );
        assert!(validate_release_version_for_channel("1.2.0-beta.1", "beta").is_ok());

        let stable_bytes = make_signed_feed(&key, "stable", "1.0.1");
        let merged = merge_previous_releases(&stable_bytes, &key.public(), "stable", "1.1.0")
            .expect("matching stable previous feed must succeed");
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].version, "1.0.1");
    }
}
