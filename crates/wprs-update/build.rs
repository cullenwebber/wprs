//! Bakes the build's identity into the updater: the Rust target triple (the
//! key of this platform's artifact in the release feed), the release version
//! and whether this is an official release build (release.yml sets
//! WPRS_RELEASE_BUILD=1; local and harness builds never update themselves).

fn main() {
    println!("cargo:rerun-if-env-changed=WPRS_RELEASE_BUILD");
    println!("cargo:rerun-if-env-changed=WPRS_RELEASE_VERSION");
    println!("cargo:rustc-check-cfg=cfg(wprs_release_build)");
    let target = std::env::var("TARGET").unwrap_or_else(|_| "unknown".into());
    println!("cargo:rustc-env=WPRS_UPDATE_TARGET={target}");
    let version = std::env::var("WPRS_RELEASE_VERSION")
        .ok()
        .map(|v| v.trim().trim_start_matches('v').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap_or_default());
    println!("cargo:rustc-env=WPRS_BUILD_VERSION={version}");
    if std::env::var("WPRS_RELEASE_BUILD").is_ok_and(|v| v == "1") {
        println!("cargo:rustc-cfg=wprs_release_build");
    }
}
