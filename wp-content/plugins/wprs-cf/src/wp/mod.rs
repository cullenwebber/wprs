//! The WordPress functions SCF calls, ported on top of the plugin host.
//!
//! SCF is a PHP plugin: it calls `get_post`, `get_posts`, `wp_insert_post`,
//! `update_metadata`, `get_option`, `wp_cache_get` and friends. Each wrapper
//! here names the WordPress function and calls the runtime's core port
//! through the plugin host (`wprs_sdk::PluginHost`); only SCF's own `$wpdb`
//! queries use SQL (`db`). The same code runs in the server and in the parity
//! replay, which drives the runtime's request context over a seeded SQLite
//! database (docs/scf-plan.md, decision 5).

pub mod cache;
pub mod db;
pub mod meta;
pub mod options;
pub mod output;
pub mod php;
pub mod post;
pub mod state;
pub mod taxonomy;

use wprs_formatting::{escaping::EscapeContext, kses::KsesContext, url::UrlContext};
use wprs_sdk::PluginHost;

/// Host context every SCF port function takes.
pub trait ScfContext:
    PluginHost
    + EscapeContext
    + UrlContext
    + KsesContext
    + wprs_formatting::OptionSanitizeContext<Error = wprs_options::OptionError>
    + 'static
{
}

impl<T> ScfContext for T where
    T: PluginHost
        + EscapeContext
        + UrlContext
        + KsesContext
        + wprs_formatting::OptionSanitizeContext<Error = wprs_options::OptionError>
        + 'static
{
}
