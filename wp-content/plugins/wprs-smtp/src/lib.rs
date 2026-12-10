#![forbid(unsafe_code)]
//! **WPRS Mail SMTP** (`wprs-plugin-smtp`) — native Rust port of WP Mail SMTP
//! for WPRS.
//!
//! - Intercepts every `wp_mail()` (core [`wprs_sdk::set_mail_handler`]) and
//!   delivers through the configured mailer: the server transport, any SMTP
//!   relay, or the SendGrid, Mailgun, Postmark, Brevo, Resend, Cloudflare
//!   Email, SparkPost, SendLayer, Amazon SES, Gmail and Microsoft 365 APIs.
//! - Force From Email / From Name (`wp_mail_from`, `wp_mail_from_name`),
//!   Return-Path, Do Not Send and Email Controls.
//! - Smart Routing rules and a Backup Connection failover.
//! - Secrets encrypted at rest (AES-256-GCM, key derived from `AUTH_KEY` +
//!   `NONCE_KEY`) and `WPMS_*` constant overrides (`WPMS_ON`).
//! - Email Log (`{prefix}wpmailsmtp_emails_log`) with view, resend, CSV/EML
//!   export, bulk delete and retention; Debug Events; Email Reports and the
//!   weekly Email Summary; scheduled actions (`{prefix}wpmailsmtp_tasks_meta`).
//! - Native `wp-admin` screens, a Dashboard widget, REST routes under
//!   `/wp-json/wp-mail-smtp/v1` and `wprs wp smtp` WP-CLI commands.

pub mod admin;
pub mod cli;
pub mod crypto;
pub mod delivery;
pub mod mailers;
pub mod reports;
pub mod rest;
pub mod routing;
pub mod settings;
pub mod store;
pub mod tasks;

#[cfg(test)]
mod tests;

use serde_json::Value as Json;
use std::sync::Arc;
use wprs_php::Value;
use wprs_sdk::{Plugin, PluginHost, PluginMeta};

/// Compiled-in WPRS Mail SMTP plugin (`wprs-smtp/wprs-smtp.php`).
#[derive(Debug, Default, Clone, Copy)]
pub struct WprsSmtpPlugin;

impl WprsSmtpPlugin {
    pub const SLUG: &'static str = "wprs-smtp";
    pub const FILE: &'static str = "wprs-smtp/wprs-smtp.php";
    pub const VERSION: &'static str = "1.0.0";

    pub fn plugin_meta() -> PluginMeta {
        let mut meta = PluginMeta::new(Self::SLUG, "WPRS Mail SMTP", Self::VERSION)
            .with_file(Self::FILE)
            .with_author("WPRS Contributors")
            .with_description(
                "Reconfigures wp_mail() to deliver through SMTP or a transactional email API, with email logging, debug events, reports, smart routing and a backup connection.",
            )
            .with_text_domain("wp-mail-smtp");
        meta.author_uri = "https://wordpress.org/".into();
        meta.plugin_uri = "https://wordpress.org/".into();
        meta
    }
}

/// Register the `wp_mail()` handler.
///
/// From Email / From Name overrides are applied directly inside
/// [`delivery::handle_mail`] (after any user-registered `wp_mail_from` /
/// `wp_mail_from_name` filters have run) so we do not register dynamic hook
/// callbacks on every request or populate `Hooks::overlay`.
pub fn install_mail_hooks<C: PluginHost + 'static>(cx: &mut C) {
    wprs_sdk::set_mail_handler(cx, Arc::new(delivery::handle_mail::<C>));
}

impl<C: PluginHost + 'static> Plugin<C> for WprsSmtpPlugin {
    fn meta(&self) -> PluginMeta {
        Self::plugin_meta()
    }

    fn activate(&self, cx: &mut C) {
        let _ = store::ensure_tables(cx);
        let existing = wprs_options::get(cx, settings::OPTION_NAME, None);
        if !matches!(existing, Ok(Value::Array(_))) {
            let mut initial = settings::Settings::defaults();
            let admin = cx.host_admin_email();
            let blog = cx.host_blog_name();
            initial.set("mail", "from_email", Json::String(admin));
            initial.set("mail", "from_name", Json::String(blog));
            let _ = settings::save(cx, &initial);
        }
        let _ = wprs_options::update(
            cx,
            settings::OPTION_VERSION,
            Value::String(settings::DB_VERSION.as_bytes().to_vec()),
            &Value::Bool(false),
        );
        let _ = tasks::ensure_scheduled(cx);
    }

    fn uninstall(&self, cx: &mut C) {
        let current = settings::load(cx);
        if !current.bool("general", "uninstall") {
            return;
        }
        let _ = store::drop_tables(cx);
        let _ = wprs_options::delete(cx, settings::OPTION_NAME);
        let _ = wprs_options::delete(cx, settings::OPTION_VERSION);
        let _ = wprs_options::delete(cx, crypto::OPTION_FALLBACK_KEY);
    }

    fn load(&self, cx: &mut C) {
        let surface = cx.host_request_surface();
        install_mail_hooks(cx);
        if surface.admin {
            admin::register(cx);
        }
        if surface.rest {
            rest::register(cx);
        }
        if surface.cli {
            cli::register(cx);
        }
        if surface.cron {
            tasks::register_cron(cx);
        }
    }
}
