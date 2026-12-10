//! Which release is offered, which one `install` picks, and which ones
//! install on their own (ADR 0020).

use crate::feed::{Feed, Release};
use crate::version::Version;
use serde::{Deserialize, Serialize};
use std::fmt;

/// `[updates] auto`: what installs without a click, as WordPress's
/// automatic core updates: `minor` (the default) installs maintenance and
/// security releases of the running line (x.y.Z), `all` any newer release
/// of the channel, `off` nothing.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AutoMode {
    Off,
    #[default]
    Minor,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectError {
    /// The feed lists no release with that version.
    NotFound(String),
    /// Never install a lower (or the same) version; only rollback goes back.
    Downgrade { current: String, requested: String },
    /// The release has no bundle for this platform.
    NoArtifact { version: String, target: String },
    /// Nothing newer than the running version.
    UpToDate,
}

impl fmt::Display for SelectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(v) => write!(f, "the update feed lists no wprs {v}"),
            Self::Downgrade { current, requested } => write!(
                f,
                "wprs {requested} is not newer than the running {current}; use `wprs update rollback` to go back"
            ),
            Self::NoArtifact { version, target } => {
                write!(f, "wprs {version} has no build for {target}")
            }
            Self::UpToDate => f.write_str("wprs is up to date"),
        }
    }
}

impl std::error::Error for SelectError {}

/// Releases newer than `current` that have a bundle for `target`, newest
/// first. The stable channel never offers a pre-release.
pub fn candidates<'a>(
    feed: &'a Feed,
    current: &Version,
    target: &str,
) -> Vec<(Version, &'a Release)> {
    let mut list: Vec<(Version, &Release)> = feed
        .releases
        .iter()
        .filter_map(|r| r.parsed_version().map(|v| (v, r)))
        .filter(|(v, r)| {
            v > current
                && r.artifacts.contains_key(target)
                && (feed.channel != "stable" || !v.is_prerelease())
        })
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0));
    list
}

/// The release the Updates screen offers: the newest candidate.
pub fn newest<'a>(feed: &'a Feed, current: &Version, target: &str) -> Option<&'a Release> {
    candidates(feed, current, target)
        .into_iter()
        .next()
        .map(|(_, r)| r)
}

/// The release `wprs update install [--version X]` installs.
pub fn select<'a>(
    feed: &'a Feed,
    current: &Version,
    target: &str,
    requested: Option<&str>,
) -> Result<&'a Release, SelectError> {
    let Some(requested) = requested else {
        return newest(feed, current, target).ok_or(SelectError::UpToDate);
    };
    let wanted =
        Version::parse(requested).ok_or_else(|| SelectError::NotFound(requested.into()))?;
    if feed.channel == "stable" && wanted.is_prerelease() {
        return Err(SelectError::NotFound(wanted.to_string()));
    }
    let release = feed
        .releases
        .iter()
        .find(|r| r.parsed_version().as_ref() == Some(&wanted))
        .ok_or_else(|| SelectError::NotFound(wanted.to_string()))?;
    if &wanted <= current {
        return Err(SelectError::Downgrade {
            current: current.to_string(),
            requested: wanted.to_string(),
        });
    }
    if !release.artifacts.contains_key(target) {
        return Err(SelectError::NoArtifact {
            version: wanted.to_string(),
            target: target.into(),
        });
    }
    Ok(release)
}

/// The release an automatic update installs, if any.
pub fn automatic<'a>(
    feed: &'a Feed,
    current: &Version,
    target: &str,
    mode: AutoMode,
) -> Option<&'a Release> {
    let list = candidates(feed, current, target);
    match mode {
        AutoMode::Off => None,
        AutoMode::All => list.into_iter().next().map(|(_, r)| r),
        AutoMode::Minor => list
            .into_iter()
            .find(|(v, _)| v.same_line(current) && !v.is_prerelease())
            .map(|(_, r)| r),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::Artifact;
    use std::collections::BTreeMap;

    const LINUX: &str = "x86_64-unknown-linux-gnu";
    const MAC: &str = "aarch64-apple-darwin";

    fn release(version: &str, targets: &[&str]) -> Release {
        Release {
            version: version.into(),
            released_at: 0,
            notes_url: String::new(),
            min_db_version: 1,
            db_version: 1,
            security: false,
            artifacts: targets
                .iter()
                .map(|t| {
                    (
                        t.to_string(),
                        Artifact {
                            url: format!("https://example.test/{version}/{t}"),
                            sha256: "0".repeat(64),
                            size: 1,
                            signature: String::new(),
                        },
                    )
                })
                .collect::<BTreeMap<_, _>>(),
        }
    }

    fn feed(channel: &str) -> Feed {
        Feed {
            channel: channel.into(),
            generated_at: 0,
            expires_at: 1,
            releases: vec![
                release("1.1.0", &[LINUX]),
                release("1.2.0-beta.1", &[LINUX, MAC]),
                release("1.0.2", &[LINUX, MAC]),
                release("1.0.1", &[LINUX, MAC]),
                release("1.0.0", &[LINUX, MAC]),
            ],
        }
    }

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn platform_selection() {
        let f = feed("stable");
        assert_eq!(newest(&f, &v("1.0.0"), LINUX).unwrap().version, "1.1.0");
        assert_eq!(newest(&f, &v("1.0.0"), MAC).unwrap().version, "1.0.2");
        assert!(newest(&f, &v("1.0.0"), "riscv64gc-unknown-linux-gnu").is_none());
        assert_eq!(
            select(&f, &v("1.0.0"), MAC, Some("1.1.0")),
            Err(SelectError::NoArtifact {
                version: "1.1.0".into(),
                target: MAC.into()
            })
        );
    }

    #[test]
    fn stable_skips_prereleases_beta_offers_them() {
        assert_eq!(
            newest(&feed("stable"), &v("1.1.0"), MAC).map(|r| &r.version),
            None
        );
        assert_eq!(
            newest(&feed("beta"), &v("1.1.0"), MAC).unwrap().version,
            "1.2.0-beta.1"
        );
        assert_eq!(
            select(&feed("stable"), &v("1.0.0"), LINUX, Some("1.2.0-beta.1")),
            Err(SelectError::NotFound("1.2.0-beta.1".into()))
        );
        assert_eq!(
            select(&feed("beta"), &v("1.0.0"), LINUX, Some("1.2.0-beta.1"))
                .unwrap()
                .version,
            "1.2.0-beta.1"
        );
    }

    #[test]
    fn downgrade_and_same_version_refused() {
        let f = feed("stable");
        assert!(matches!(
            select(&f, &v("1.0.2"), LINUX, Some("1.0.1")),
            Err(SelectError::Downgrade { .. })
        ));
        assert!(matches!(
            select(&f, &v("1.0.2"), LINUX, Some("1.0.2")),
            Err(SelectError::Downgrade { .. })
        ));
        assert_eq!(
            select(&f, &v("1.0.2"), LINUX, Some("9.9.9")),
            Err(SelectError::NotFound("9.9.9".into()))
        );
        assert_eq!(
            select(&f, &v("1.1.0"), LINUX, None),
            Err(SelectError::UpToDate)
        );
        assert_eq!(
            select(&f, &v("1.0.0"), LINUX, Some("v1.0.1"))
                .unwrap()
                .version,
            "1.0.1"
        );
    }

    #[test]
    fn automatic_modes() {
        let f = feed("stable");
        let current = v("1.0.0");
        assert!(automatic(&f, &current, LINUX, AutoMode::Off).is_none());
        assert_eq!(
            automatic(&f, &current, LINUX, AutoMode::Minor)
                .unwrap()
                .version,
            "1.0.2"
        );
        assert_eq!(
            automatic(&f, &current, LINUX, AutoMode::All)
                .unwrap()
                .version,
            "1.1.0"
        );
        assert!(automatic(&f, &v("1.0.2"), LINUX, AutoMode::Minor).is_none());
    }
}
