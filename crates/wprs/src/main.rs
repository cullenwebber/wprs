#![forbid(unsafe_code)]
//! Thin WPRS (`wprs`) executable entry point.
//!
//! All core WordPress runtime code lives in `wprs-runtime` with zero
//! dependencies on compiled-in plugins or classic themes, so editing any
//! plugin (`wprs-cf`, `wprs-security`, `wprs-smtp`, etc.) only recompiles that
//! plugin and this thin binary instead of the core runtime.

use std::sync::Arc;
use wprs_runtime::{Ctx, RuntimeExtensions};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod auto_extensions {
    include!(concat!(env!("OUT_DIR"), "/auto_extensions.rs"));
}

/// Compiled-in classic themes (ADR 0014).
static CLASSIC_THEMES: [&dyn wprs_theme::classic::Theme<Ctx>; 1] =
    [&wprs_theme_twentytwentyone::THEME];

fn compiled_plugins() -> Arc<wprs_sdk::PluginRegistry<Ctx>> {
    let mut registry = wprs_sdk::PluginRegistry::new();
    registry
        .register(Arc::new(wprs_plugin_cf::WprsCfPlugin))
        .expect("register WPRS Custom Fields plugin");
    registry
        .register(Arc::new(wprs_plugin_commerce::WprsCommercePlugin))
        .expect("register WPRS Commerce plugin");
    registry
        .register(Arc::new(wprs_plugin_security::WprsSecurityPlugin))
        .expect("register WPRS Security plugin");
    registry
        .register(Arc::new(wprs_plugin_smtp::WprsSmtpPlugin))
        .expect("register WPRS Mail SMTP plugin");
    Arc::new(registry)
}

#[cfg(feature = "cli")]
const CLI_MAIN: Option<fn(Vec<String>) -> i32> = Some(wprs_cli::main);
#[cfg(not(feature = "cli"))]
const CLI_MAIN: Option<fn(Vec<String>) -> i32> = None;

#[cfg(feature = "xmlrpc")]
const XMLRPC_SERVE: Option<wprs_runtime::RequestHandler> = Some(wprs_xmlrpc::serve);
#[cfg(not(feature = "xmlrpc"))]
const XMLRPC_SERVE: Option<wprs_runtime::RequestHandler> = None;

#[tokio::main]
async fn main() {
    let extensions = RuntimeExtensions {
        plugins: compiled_plugins(),
        classic_themes: &CLASSIC_THEMES,
        discovered_plugins: auto_extensions::DISCOVERED_PLUGINS,
        discovered_themes: auto_extensions::DISCOVERED_THEMES,
        cli_main: CLI_MAIN,
        xmlrpc_serve: XMLRPC_SERVE,
        extra_admin_screens: wprs_admin_screens::SCREENS,
        extra_admin_ajax: Some(wprs_admin_screens::serve_ajax),
    };
    if let Err(error) = wprs_runtime::run_cli(extensions).await {
        eprintln!("wprs: {error}");
        std::process::exit(1);
    }
}
