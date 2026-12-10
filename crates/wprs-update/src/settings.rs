//! `[updates]` in wprs.toml and how it resolves on this machine.
//!
//! ```toml
//! [updates]
//! feed = "https://…/{channel}.json"   # default: wprs's own feed (release builds)
//! channel = "stable"                  # or "beta"
//! auto = "minor"                      # "minor" | "all" | "off"
//! mode = "self"                       # "self" | "managed"
//! deploy_hook = "https://…"           # optional: Vercel Deploy Hook or GitHub Actions dispatch URL
//! ```

use crate::policy::AutoMode;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Beta,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }
}

/// `self`: wprs replaces its own binary when it can. `managed`: never;
/// updates come from the image or package that installed wprs.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    #[serde(rename = "self")]
    SelfUpdate,
    Managed,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct UpdatesConfig {
    /// Feed URL, `{channel}` replaced by the channel. Unset: the default
    /// feed, used by official release builds only. `""` or `"off"`: no
    /// update checks at all.
    #[serde(default)]
    pub feed: Option<String>,
    #[serde(default)]
    pub channel: Channel,
    #[serde(default)]
    pub auto: AutoMode,
    #[serde(default)]
    pub mode: Mode,
    /// Seconds the new server has to answer /__wprs/health (default 60).
    #[serde(default)]
    pub health_timeout_secs: Option<u64>,
    /// Optional webhook URL triggered by the WP-Admin "Update to version X"
    /// button in managed/container deployments (e.g. a Vercel Deploy Hook or a
    /// GitHub Actions `workflow_dispatch` URL for Cloudflare Containers).
    /// Can also be set via `WPRS_UPDATE_DEPLOY_HOOK`.
    #[serde(default)]
    pub deploy_hook: Option<String>,
    /// Optional bearer token sent with `deploy_hook` (required for GitHub
    /// Actions `workflow_dispatch` webhooks). Can also be set via
    /// `WPRS_UPDATE_DEPLOY_HOOK_TOKEN`.
    #[serde(default)]
    pub deploy_hook_token: Option<String>,
    /// Git ref sent in GitHub Actions `workflow_dispatch` payloads (default
    /// `"main"`). Can also be set via `WPRS_UPDATE_DEPLOY_HOOK_REF`.
    #[serde(default)]
    pub deploy_hook_ref: Option<String>,
}

impl UpdatesConfig {
    /// The feed to check, or None when update checks are off. Builds that
    /// are not official releases (development, harness, custom plugin
    /// builds) only check a feed configured explicitly.
    pub fn feed_url(&self) -> Option<String> {
        let env_feed = std::env::var("WPRS_UPDATE_FEED").ok();
        let raw = match self.feed.as_deref().or(env_feed.as_deref()).map(str::trim) {
            Some("" | "off") => return None,
            Some(url) => url.to_string(),
            None if crate::RELEASE_BUILD => crate::DEFAULT_FEED.to_string(),
            None => return None,
        };
        Some(raw.replace("{channel}", self.channel.as_str()))
    }

    pub fn health_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.health_timeout_secs.unwrap_or(60).clamp(5, 900))
    }

    /// Resolved deploy hook URL from `wprs.toml` or `WPRS_UPDATE_DEPLOY_HOOK`.
    pub fn effective_deploy_hook(&self) -> Option<String> {
        let env_val = std::env::var("WPRS_UPDATE_DEPLOY_HOOK").ok();
        self.deploy_hook
            .as_deref()
            .or(env_val.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }

    /// Resolved bearer token for `deploy_hook` from `wprs.toml` or
    /// `WPRS_UPDATE_DEPLOY_HOOK_TOKEN`.
    pub fn effective_deploy_hook_token(&self) -> Option<String> {
        let env_val = std::env::var("WPRS_UPDATE_DEPLOY_HOOK_TOKEN").ok();
        self.deploy_hook_token
            .as_deref()
            .or(env_val.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }

    /// Git ref for GitHub Actions `workflow_dispatch` hooks (default `"main"`).
    pub fn effective_deploy_hook_ref(&self) -> String {
        let env_val = std::env::var("WPRS_UPDATE_DEPLOY_HOOK_REF").ok();
        self.deploy_hook_ref
            .as_deref()
            .or(env_val.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("main")
            .to_owned()
    }
}

/// Why this install cannot replace its own binary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum ManagedReason {
    Configured,
    NotReleaseBuild,
    Container,
    ReadOnlyBinary,
    ReadOnlyRoot,
}

impl ManagedReason {
    pub fn describe(&self) -> &'static str {
        match self {
            Self::Configured => "wprs.toml sets [updates] mode = \"managed\"",
            Self::NotReleaseBuild => {
                "this binary was not built by the wprs release workflow (it may include your own plugins); rebuild it to update"
            }
            Self::Container => "wprs runs in a container; updates come from the image",
            Self::ReadOnlyBinary => "the wprs binary's folder is read-only to the server",
            Self::ReadOnlyRoot => {
                "the wp-admin and wp-includes folders are read-only to the server"
            }
        }
    }
}

/// `self` mode only when the binary and the asset folders can be replaced
/// by this process; otherwise managed, with the reason.
pub fn resolve_mode(
    config: &UpdatesConfig,
    binary: &Path,
    root: &Path,
    release_build: bool,
) -> Result<(), ManagedReason> {
    if config.mode == Mode::Managed {
        return Err(ManagedReason::Configured);
    }
    if !release_build {
        return Err(ManagedReason::NotReleaseBuild);
    }
    if Path::new("/.dockerenv").exists() || std::env::var_os("WPRS_CONTAINER").is_some() {
        return Err(ManagedReason::Container);
    }
    if !binary.parent().is_some_and(dir_writable) {
        return Err(ManagedReason::ReadOnlyBinary);
    }
    if !dir_writable(root)
        || !["wp-admin", "wp-includes"].iter().all(|d| {
            let p = root.join(d);
            !p.exists() || dir_writable(&p)
        })
    {
        return Err(ManagedReason::ReadOnlyRoot);
    }
    Ok(())
}

/// Whether this process can create (and so rename) entries in `dir`.
pub fn dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".wprs-write-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config() {
        let c: UpdatesConfig = toml_like(
            r#"{"feed": "http://127.0.0.1:9/{channel}.json", "channel": "beta", "auto": "all", "mode": "managed"}"#,
        );
        assert_eq!(c.feed_url().unwrap(), "http://127.0.0.1:9/beta.json");
        assert_eq!(c.auto, AutoMode::All);
        assert_eq!(c.mode, Mode::Managed);
        let off: UpdatesConfig = toml_like(r#"{"feed": "off"}"#);
        assert_eq!(off.feed_url(), None);
        let default: UpdatesConfig = toml_like("{}");
        assert_eq!(default.auto, AutoMode::Minor);
        assert_eq!(default.channel, Channel::Stable);
        assert_eq!(default.mode, Mode::SelfUpdate);
        assert_eq!(default.feed_url().is_some(), crate::RELEASE_BUILD);
    }

    fn toml_like(json: &str) -> UpdatesConfig {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn mode_resolution() {
        let dir = std::env::temp_dir().join(format!("wprs-mode-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let binary = dir.join("bin/wprs");
        let config = UpdatesConfig::default();
        assert_eq!(
            resolve_mode(&config, &binary, &dir, false),
            Err(ManagedReason::NotReleaseBuild)
        );
        let managed = UpdatesConfig {
            mode: Mode::Managed,
            ..UpdatesConfig::default()
        };
        assert_eq!(
            resolve_mode(&managed, &binary, &dir, true),
            Err(ManagedReason::Configured)
        );
        if !Path::new("/.dockerenv").exists() && std::env::var_os("WPRS_CONTAINER").is_none() {
            assert_eq!(resolve_mode(&config, &binary, &dir, true), Ok(()));
            assert_eq!(
                resolve_mode(&config, &dir.join("missing/wprs"), &dir, true),
                Err(ManagedReason::ReadOnlyBinary)
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
