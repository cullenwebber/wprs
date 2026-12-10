#![forbid(unsafe_code)]
//! wprs's built-in updater (ADR 0020).
//!
//! Core and the first-party plugins and themes ship as one binary, so an
//! update is a new release bundle: the binary plus its static assets. This
//! crate holds the parts that do not need a booted site:
//!
//! - [`feed`]: the signed per-channel release feed and its verification
//!   (ed25519 signature, signed expiry, replay and downgrade protection);
//! - [`keys`]: the release public key compiled into wprs, and key handling
//!   for the signing tool;
//! - [`policy`]: which release is offered and which installs on its own;
//! - [`install`]: download, verify, back up, swap, migrate, restart, health
//!   check and roll back, with the site-specific steps behind [`install::Host`].
//!
//! It never contacts wordpress.org: the feed URL is wprs's own (SPEC §6.21).

pub mod archive;
pub mod feed;
pub mod health;
pub mod install;
pub mod keys;
pub mod policy;
pub mod settings;
pub mod status;
pub mod translations;
pub mod version;

/// The version this binary reports: the release tag for release builds,
/// otherwise the workspace version.
pub const VERSION: &str = env!("WPRS_BUILD_VERSION");

/// The Rust target triple this binary was built for; the key of its
/// artifact in the feed (for example `x86_64-unknown-linux-gnu`).
pub const TARGET: &str = env!("WPRS_UPDATE_TARGET");

/// Whether this binary is an official release build (release.yml). Other
/// builds may carry compiled-in plugins the official bundle lacks, so they
/// never replace themselves (they run in managed mode).
pub const RELEASE_BUILD: bool = cfg!(wprs_release_build);

/// Default feed location: a rolling `updates` release of the public wprs
/// repository holding one manifest per channel (ADR 0020). `{channel}` is
/// replaced by the configured channel.
pub const DEFAULT_FEED: &str =
    "https://github.com/cullenwebber/wprs/releases/download/updates/{channel}.json";

/// Unix time now.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
