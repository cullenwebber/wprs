#![forbid(unsafe_code)]
#![allow(dead_code)]

#[path = "../../wprs-admin/src/screens/mod.rs"]
pub mod admin;
#[path = "server/assets.rs"]
mod assets;
#[path = "server/js_bundle.rs"]
mod js_bundle;
mod auto_extensions {
    pub fn discovered_plugins() -> &'static [wprs_sdk::DiscoveredExtension] {
        crate::RUNTIME_EXTENSIONS
            .get()
            .map(|e| e.discovered_plugins)
            .unwrap_or(&[])
    }

    pub fn discovered_themes() -> &'static [wprs_sdk::DiscoveredExtension] {
        crate::RUNTIME_EXTENSIONS
            .get()
            .map(|e| e.discovered_themes)
            .unwrap_or(&[])
    }
}
#[cfg(any(test, feature = "compat-apis"))]
#[path = "../../wprs-blocks/src/server/block_bindings/term_data.rs"]
mod block_bindings_term_data;
#[path = "../../wprs-blocks/src/server/block_helpers.rs"]
mod block_helpers;
#[path = "../../wprs-blocks/src/server/block_states_editor.rs"]
mod block_states_editor;
#[path = "../../wprs-blocks/src/server/block_supports_helpers.rs"]
mod block_supports_helpers;
#[path = "../../wprs-theme/src/server/block_template_defaults.rs"]
mod block_template_defaults;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "../../wprs-theme/src/server/block_template_utils.rs"]
mod block_template_helpers;
#[path = "../../wprs-theme/src/server/category_template.rs"]
mod category_template;
#[path = "../../wprs-admin/src/includes/checklist_walkers.rs"]
mod checklist_walkers;
#[path = "../../wprs-theme/src/server/general_template/code_editor.rs"]
mod code_editor;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "../../wprs-model/src/server/comment/maintenance.rs"]
mod comment_maintenance;
#[path = "../../wprs-auth/src/server/pluggable.rs"]
mod comment_notify;
#[path = "../../wprs-model/src/server/comment/pings.rs"]
mod comment_pings;
#[path = "entry_points/wp_comments_post.rs"]
pub mod comment_post;
pub mod config;
#[path = "../../wprs-blocks/src/server/core_block_helpers.rs"]
mod core_block_helpers;
#[path = "../../wprs-cron/wp_cron.rs"]
mod cron;
#[path = "../../wprs-cron/cron.rs"]
mod cron_api;
mod ctx;
#[path = "../../wprs-theme/src/server/theme/custom_header.rs"]
mod custom_header;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "../../wprs-formatting/src/server/deprecated.rs"]
mod deprecated_pure;
#[path = "../../wprs-scripts/src/server/wp_editor/core.rs"]
mod editor;
#[path = "../../wprs-scripts/src/server/wp_editor/dialog.rs"]
mod editor_dialog;
#[path = "../../wprs-scripts/src/server/wp_editor/translation.rs"]
mod editor_translation;
#[path = "../../wprs-theme/src/server/embed/helpers.rs"]
pub mod embed_helpers;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "../../wprs-theme/src/server/embed/template.rs"]
mod embed_template;
#[path = "../../wprs-theme/src/server/fonts.rs"]
mod fonts;
#[path = "entry_points/index.rs"]
mod front;
#[path = "../../wprs-theme/src/server/general_template/helpers.rs"]
mod general_template;
#[path = "../../wprs-admin/src/entry_points/install.rs"]
mod install;
#[path = "../../wprs-blocks/src/server/interactivity_api/wp_interactivity_api.rs"]
mod interactivity_api;
#[path = "../../wprs-blocks/src/server/interactivity_api/wp_interactivity_api_directives_processor.rs"]
mod interactivity_directives;
#[path = "../../wprs-blocks/src/server/interactivity_api/router_assets.rs"]
mod interactivity_router_assets;
#[cfg(test)]
#[path = "checks/layout.rs"]
mod layout;
#[path = "../../wprs-theme/src/server/link_template.rs"]
mod link_template;
#[path = "entry_points/wp_login/mod.rs"]
pub mod login;
#[path = "entry_points/wp_login/post.rs"]
mod login_post;
#[path = "../../wprs-model/src/server/media_widget_helpers.rs"]
mod media_widget_helpers;
#[path = "../../wprs-model/src/server/media_widget_templates.rs"]
mod media_widget_templates;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "../../wprs-theme/src/server/nav_menu.rs"]
mod nav_menu_registry;
#[path = "../../wprs-theme/src/server/nav_menu_walker.rs"]
mod nav_menu_walker;
#[path = "entry_points/wp_links_opml.rs"]
mod opml;
#[path = "checks/ops.rs"]
mod ops;
#[path = "../../wprs-theme/src/server/page_walkers.rs"]
mod page_walkers;
#[path = "../../wprs-theme/src/server/post_template.rs"]
mod post_template;
#[path = "../../wprs-scripts/src/server/script_loader/helpers.rs"]
mod script_loader;
#[path = "../../wprs-admin/src/entry_points/setup_config.rs"]
mod setup_config;
#[path = "../../wprs-theme/src/server/theme/starter_content.rs"]
mod starter_content;
#[path = "../../wprs-theme/src/server/theme/paths.rs"]
mod theme_functions;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "../../wprs-theme/src/server/wp_theme/patterns.rs"]
mod theme_patterns;
#[path = "../../wprs-scripts/src/server/tinymce_scripts.rs"]
mod tinymce_scripts;
#[path = "checks/tooling.rs"]
mod tooling;
#[path = "entry_points/wp_trackback.rs"]
mod trackback;
#[path = "../../wprs-auth/src/server/user.rs"]
mod user_auth;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "../../wprs-model/src/server/user/privacy.rs"]
mod user_privacy_api;
#[path = "server/vars.rs"]
mod vars;
#[path = "../../wprs-theme/src/server/wp_walker.rs"]
mod walker;
#[path = "entry_points/wp_signup.rs"]
mod wp_signup;
#[path = "../../wprs-theme/src/server/wp_theme/core.rs"]
pub mod wp_theme;
#[path = "../../wprs-theme/src/server/wp_theme/files.rs"]
pub mod wp_theme_files;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "../../wprs-db/src/server/wpdb/connection.rs"]
mod wpdb_db;
#[path = "../../wprs-admin/src/wxr/mod.rs"]
pub mod wxr;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::StatusCode,
    response::IntoResponse,
    routing::get,
};
use clap::{Parser, Subcommand};
use serde_json::json;
use std::{net::SocketAddr, path::PathBuf, sync::Arc};

#[derive(Parser)]
#[command(name = "wprs", version, about = "WPRS")]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// WP-CLI 2.11.0-compatible commands: `wprs wp [--config=<file>] [--path=<dir>] <command> ...`
    /// (ADR 0016).
    #[command(disable_help_flag = true)]
    Wp {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Start the HTTP front end.
    Serve {
        #[arg(long, default_value = "wprs.toml")]
        config: PathBuf,
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        #[arg(long, default_value = "4", value_parser = clap::value_parser!(u16).range(1..=256))]
        workers: u16,
        /// Installation directory containing the public WordPress assets.
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Optional PID file written on startup and removed on clean shutdown.
        #[arg(long)]
        pid_file: Option<PathBuf>,
    },
    /// Create the pinned tables in an empty database (schema only; not a full install).
    InstallSchema {
        #[arg(long, default_value = "wprs.toml")]
        config: PathBuf,
    },
    /// Install a fresh single site: tables, settings, roles, administrator and first content.
    Install {
        #[arg(long, default_value = "wprs.toml")]
        config: PathBuf,
        /// Site address (wp_guess_url); https enables is_ssl for the install.
        #[arg(long)]
        url: String,
        #[arg(long, default_value = "My WPRS Website")]
        title: String,
        #[arg(long, default_value = "admin")]
        admin_user: String,
        #[arg(long)]
        admin_email: String,
        /// Read the administrator password from the first line of stdin.
        /// Without it a 12-character password is generated and printed once.
        #[arg(long)]
        admin_password_stdin: bool,
        /// Discourage search engines (blog_public = 0).
        #[arg(long)]
        private: bool,
        /// Also initialize WordPress Multisite network tables and main site.
        #[arg(long)]
        multisite: bool,
        /// Use subdomain multisite mode (with `--multisite`).
        #[arg(long)]
        subdomains: bool,
        /// Network title (with `--multisite`; defaults to `<title> Sites`).
        #[arg(long)]
        network_title: Option<String>,
    },
    /// Import content from a WordPress eXtended RSS (WXR) file.
    Import {
        #[arg(long, default_value = "wprs.toml")]
        config: PathBuf,
        /// Path to the WXR (.xml) file to import.
        file: PathBuf,
        /// Acting WordPress user ID (fallback author for unmapped posts).
        #[arg(long, default_value_t = 1)]
        user: u64,
        /// Author handling: `skip`, `create`, or `map:<json-array-of-mappings>`.
        #[arg(long, default_value = "skip")]
        authors: String,
        /// Import attachment post rows and `_wp_attached_file` /
        /// `_wp_attachment_metadata` locally without remote file downloads.
        #[arg(long)]
        import_attachment_metadata: bool,
        /// Request remote attachment fetching (refused by wprs).
        #[arg(long)]
        fetch_attachments: bool,
        /// Include detailed error messages in import notices (IMPORT_DEBUG).
        #[arg(long)]
        debug: bool,
    },
    /// Scaffold a new Rust plugin or theme under `wp-content/` (SPEC §9.5).
    New {
        #[command(subcommand)]
        kind: NewCommand,
    },
    /// Check database connectivity, schema version, file permissions, themes and extensions (SPEC §9.7).
    Doctor {
        #[arg(long, default_value = "wprs.toml")]
        config: PathBuf,
        /// Installation directory containing wp-includes, wp-admin and wp-content.
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    /// Rebuild `wprs` and report unsupported plugin or theme manifests (SPEC §9.5).
    Build {
        /// Build with `--release` optimizations (default: true).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        release: bool,
    },
    /// Benchmark throughput, p50/p95/p99 TTFB, cold start and RSS (SPEC §12.1).
    Bench {
        #[arg(long, default_value = "wprs.toml")]
        config: PathBuf,
        /// Installation directory containing wp-includes, wp-admin and wp-content.
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Benchmark an already-running http://host:port server instead of spawning one.
        #[arg(long)]
        url: Option<String>,
        /// Comma-separated request paths to benchmark (default: /,/?rest_route=/wp/v2/posts).
        #[arg(long, value_delimiter = ',')]
        paths: Vec<String>,
        /// Requests per timed run per route.
        #[arg(long, default_value_t = 100)]
        requests: usize,
        /// Concurrent client worker threads.
        #[arg(long, default_value_t = 10)]
        concurrency: usize,
        /// Warm-up requests per route before timing.
        #[arg(long, default_value_t = 10)]
        warmup: usize,
        /// Number of timed runs per route (median req/s is reported).
        #[arg(long, default_value_t = 3)]
        runs: usize,
        /// Server worker threads when spawning a local server.
        #[arg(long, default_value = "4", value_parser = clap::value_parser!(u16).range(1..=256))]
        workers: u16,
        /// Optional HTTP Host header override.
        #[arg(long)]
        host: Option<String>,
        /// Emit machine-readable JSON instead of a Markdown table.
        #[arg(long)]
        json: bool,
    },
    /// Validate a candidate binary on a staging port and restart wprs gracefully (SPEC §9.5).
    Restart {
        /// PID file of the running `wprs serve` instance.
        #[arg(long, default_value = "wprs.pid")]
        pid_file: PathBuf,
        /// Path to the replacement `wprs` binary (defaults to the current executable).
        #[arg(long)]
        binary: Option<PathBuf>,
        #[arg(long, default_value = "wprs.toml")]
        config: PathBuf,
        /// Installation directory containing wp-includes, wp-admin and wp-content.
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Target listen address for the restarted server.
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        #[arg(long, default_value = "4", value_parser = clap::value_parser!(u16).range(1..=256))]
        workers: u16,
        /// Health-check and graceful-stop timeout in seconds.
        #[arg(long, default_value_t = 30)]
        timeout_secs: u64,
        /// Run staging health validation only without stopping the running server.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum NewCommand {
    /// Scaffold a Rust plugin in `wp-content/plugins/<name>/`.
    Plugin {
        /// Plugin slug (lowercase letters, digits, hyphens).
        name: String,
        /// Installation directory containing `wp-content/`.
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    /// Scaffold a Rust theme in `wp-content/themes/<name>/`.
    Theme {
        /// Theme slug (lowercase letters, digits, hyphens).
        name: String,
        /// Installation directory containing `wp-content/`.
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
}

/// Request-owned state, extended as WordPress subsystems are ported.
/// No request state is retained in the worker pool or immutable boot state.
pub struct Ctx {
    pub method: String,
    utf8_charset: Option<bool>,
    installing: bool,
    roles: wprs_auth::roles::RoleState,
    protocols: wprs_formatting::protocols::ProtocolState,
    kses: wprs_formatting::kses::KsesState<<Self as wprs_formatting::utf8::Utf8Context>::Error>,
    entities: Arc<wprs_formatting::entities::EntityTables>,
    storage: Arc<wprs_media::storage::UploadStorage>,
    pub connection: wprs_db::Connection,
    pub database: Arc<wprs_db::Database>,
    pub hooks: wprs_hooks::Hooks<Self>,
    pub plugins: Arc<wprs_sdk::PluginRegistry<Self>>,
    loaded_plugin_files: Vec<String>,
    pub plugin_extensions: wprs_sdk::ExtensionRegistry<Self>,
    shared_state: wprs_sdk::SharedStateMap,
    admin_plugin_head: String,
    admin_plugin_notices: String,
    pub cache: wprs_cache::ObjectCache,
    rewrite_cache: wprs_query::rewrite::RewriteCache,
    deferred: Option<wprs_model::ModelError>,
    texturize: wprs_formatting::texturize::TexturizeState,
    smilies: wprs_formatting::smilies::SmiliesState,
    render: wprs_blocks::render::RenderState,
    pub feed: wprs_feeds::FeedState,
    theme: wprs_theme::ThemeState,
    pub request_uri: Vec<u8>,
    pub request_host: Vec<u8>,
    pub request_ip: Option<String>,
    user_agent: Option<Vec<u8>>,
    /// `$_SERVER['HTTP_REFERER']`.
    http_referer: Option<Vec<u8>>,
    http_accept_encoding: Option<Vec<u8>>,
    http_origin: Option<Vec<u8>>,
    method_override: Option<Vec<u8>>,
    /// `$_COOKIE`: names with values URL-decoded as PHP does.
    pub cookies: Vec<(Vec<u8>, Vec<u8>)>,
    /// `$_SERVER['HTTP_X_WP_NONCE']`.
    wp_nonce: Option<Vec<u8>>,
    /// Whether an Authorization header (application passwords) was sent.
    authorization: bool,
    pub rest_body: (Vec<u8>, Option<Vec<u8>>),
    /// Upload request headers (lower-case name, value).
    request_headers: Vec<(String, Vec<u8>)>,
    secrets: Arc<wprs_auth::cookie::Secrets>,
    /// The determined current user (0 when logged out).
    pub current_user: u64,
    caps: wprs_auth::capabilities::CapState,
    /// `$_SERVER['HTTP_ACCEPT']`.
    accept: Option<Vec<u8>>,
    /// A configured constant that changes wp-login.php cookies, SSL or
    /// script loading in ways not ported yet.
    pub unported_login_constant: Option<&'static str>,
    /// A configured constant that changes REST post writes (trash, revisions)
    /// in ways not ported yet.
    unported_write_constant: Option<&'static str>,
    /// DISABLE_WP_CRON is configured.
    disable_wp_cron: bool,
    /// The configured WordPress constants (`[wordpress]`).
    pub wp_constants: Arc<std::collections::BTreeMap<String, config::Constant>>,
    /// WP_HTTP_BLOCK_EXTERNAL: outbound HTTP to other hosts fails as
    /// WP_Http::block_request() makes it (wprs has no HTTP client otherwise).
    pub block_external_http: bool,
    /// _show_post_preview() verified the preview nonce on this request.
    show_post_preview: bool,
    /// _set_preview() added _wp_preview_meta_filter to get_post_metadata.
    preview_meta_active: bool,
    /// wp_set_comment_status( ..., 'approve' ) added
    /// wp_new_comment_notify_postauthor to the wp_set_comment_status action.
    comment_status_notify: bool,
    /// wp_mail delivery settings (`[mail]`).
    mail: Arc<wprs_mail::MailConfig>,
    /// Multisite runtime state (`ms-settings.php`).
    pub is_multisite: bool,
    pub subdomain_install: bool,
    pub network_id: i64,
    blog_id: i64,
    network_domain: String,
    network_path: String,
    current_site_domain: String,
    current_site_path: String,
    switched_blogs: Vec<(i64, Arc<wprs_db::Database>)>,
}

impl Ctx {
    /// Whether the incoming request arrived over HTTPS (`is_ssl()`), including
    /// reverse-proxy termination via `X-Forwarded-Proto: https`.
    pub(crate) fn is_ssl(&self) -> bool {
        self.request_headers
            .iter()
            .find(|(n, _)| n == "x-forwarded-proto")
            .is_some_and(|(_, v)| v.eq_ignore_ascii_case(b"https"))
    }

    /// WordPress `force_ssl_admin()` (`FORCE_SSL_ADMIN` / legacy `FORCE_SSL_LOGIN`).
    pub(crate) fn force_ssl_admin(&self) -> bool {
        self.wp_constants
            .get("FORCE_SSL_ADMIN")
            .or_else(|| self.wp_constants.get("FORCE_SSL_LOGIN"))
            .is_some_and(config::Constant::to_bool)
    }

    /// A logged-out context with no client input, no hooks and no configured
    /// constants. Every context starts here (or at [`Ctx::booted`]), so a new
    /// field is added in one place.
    fn new(
        method: &str,
        database: Arc<wprs_db::Database>,
        connection: wprs_db::Connection,
    ) -> Self {
        Ctx {
            method: method.into(),
            utf8_charset: None,
            installing: false,
            roles: Default::default(),
            protocols: Default::default(),
            kses: Default::default(),
            entities: Arc::new(wprs_formatting::entities::EntityTables::default()),
            storage: Arc::new(wprs_media::storage::UploadStorage::local()),
            connection,
            database,
            hooks: wprs_hooks::Hooks::default(),
            plugins: compiled_plugins(),
            loaded_plugin_files: Vec::new(),
            plugin_extensions: wprs_sdk::ExtensionRegistry::new(),
            shared_state: wprs_sdk::SharedStateMap::new(),
            admin_plugin_head: String::new(),
            admin_plugin_notices: String::new(),
            cache: wprs_cache::ObjectCache::default(),
            rewrite_cache: Default::default(),
            deferred: None,
            texturize: Default::default(),
            smilies: Default::default(),
            render: Default::default(),
            feed: Default::default(),
            theme: Default::default(),
            request_uri: Vec::new(),
            request_host: Vec::new(),
            request_ip: None,
            user_agent: None,
            http_referer: None,
            http_accept_encoding: None,
            http_origin: None,
            method_override: None,
            cookies: Vec::new(),
            wp_nonce: None,
            authorization: false,
            rest_body: Default::default(),
            request_headers: Default::default(),
            secrets: Default::default(),
            current_user: 0,
            caps: Default::default(),
            accept: None,
            unported_login_constant: None,
            unported_write_constant: None,
            disable_wp_cron: false,
            wp_constants: Default::default(),
            block_external_http: false,
            show_post_preview: false,
            preview_meta_active: false,
            comment_status_notify: false,
            mail: Default::default(),
            is_multisite: false,
            subdomain_install: false,
            network_id: 1,
            blog_id: 1,
            network_domain: String::new(),
            network_path: "/".to_string(),
            current_site_domain: String::new(),
            current_site_path: "/".to_string(),
            switched_blogs: Vec::new(),
        }
    }

    /// Standard WordPress global object-cache groups (`wp-includes/load.php`).
    pub(crate) fn register_global_cache_groups(cache: &mut wprs_cache::ObjectCache) {
        let groups: Vec<Vec<u8>> = [
            b"blog-details".as_slice(),
            b"blog-id-cache",
            b"blog-lookup",
            b"blog_meta",
            b"global-posts",
            b"image_editor",
            b"networks",
            b"network-queries",
            b"sites",
            b"site-details",
            b"site-options",
            b"site-queries",
            b"site-transient",
            b"theme_json",
            b"rss",
            b"users",
            b"userlogins",
            b"usermeta",
            b"user_meta",
            b"useremail",
            b"userslugs",
        ]
        .into_iter()
        .map(<[u8]>::to_vec)
        .collect();
        cache.add_global_groups(&groups);
    }

    /// [`Ctx::new`] with the booted site's shared state: its hooks, entity
    /// tables, secrets, configured constants and mail settings.
    pub fn booted(state: &Boot, method: &str, connection: wprs_db::Connection) -> Self {
        let is_ms = state.multisite.enabled;
        let blog_id = if is_ms {
            state.multisite.blog_id_current_site
        } else {
            1
        };
        let network_id = if is_ms {
            state.multisite.site_id_current_site
        } else {
            1
        };
        let mut cache =
            wprs_cache::ObjectCache::with_shared(is_ms, blog_id, state.shared_cache.clone());
        if is_ms {
            Self::register_global_cache_groups(&mut cache);
        }
        let db = if is_ms && blog_id > 1 {
            Arc::new(state.database.for_blog(blog_id))
        } else {
            Arc::clone(&state.database)
        };
        Ctx {
            method: method.into(),
            utf8_charset: None,
            installing: false,
            roles: Default::default(),
            protocols: Default::default(),
            kses: Default::default(),
            entities: Arc::clone(&state.entities),
            storage: Arc::clone(&state.storage),
            connection,
            database: db,
            hooks: wprs_hooks::Hooks::new(Arc::clone(&state.hooks)),
            plugins: Arc::clone(&state.plugins),
            loaded_plugin_files: Vec::new(),
            plugin_extensions: wprs_sdk::ExtensionRegistry::new(),
            shared_state: state.shared_state.clone(),
            admin_plugin_head: String::new(),
            admin_plugin_notices: String::new(),
            cache,
            rewrite_cache: Default::default(),
            deferred: None,
            texturize: Default::default(),
            smilies: Default::default(),
            render: Default::default(),
            feed: Default::default(),
            theme: Default::default(),
            request_uri: Vec::new(),
            request_host: Vec::new(),
            request_ip: None,
            user_agent: None,
            http_referer: None,
            http_accept_encoding: None,
            http_origin: None,
            method_override: None,
            cookies: Vec::new(),
            wp_nonce: None,
            authorization: false,
            rest_body: Default::default(),
            request_headers: Vec::new(),
            secrets: Arc::clone(&state.secrets),
            current_user: 0,
            caps: Default::default(),
            accept: None,
            unported_login_constant: state.unported_login_constant,
            unported_write_constant: state.unported_write_constant,
            disable_wp_cron: state.disable_wp_cron,
            wp_constants: Arc::clone(&state.wp_constants),
            block_external_http: state.block_external_http,
            show_post_preview: false,
            preview_meta_active: false,
            comment_status_notify: false,
            mail: Arc::clone(&state.mail),
            is_multisite: is_ms,
            subdomain_install: state.multisite.subdomain_install,
            network_id,
            blog_id,
            network_domain: state
                .multisite
                .domain_current_site
                .clone()
                .unwrap_or_default(),
            network_path: state.multisite.path_current_site.clone(),
            current_site_domain: state
                .multisite
                .domain_current_site
                .clone()
                .unwrap_or_default(),
            current_site_path: state.multisite.path_current_site.clone(),
            switched_blogs: Vec::new(),
        }
    }

    /// `wp-includes/ms-blogs.php::switch_to_blog( $new_blog_id )`.
    pub fn switch_to_blog(&mut self, new_blog_id: i64) {
        let target = new_blog_id.max(1);
        self.switched_blogs
            .push((self.blog_id, Arc::clone(&self.database)));
        if target != self.blog_id {
            self.blog_id = target;
            self.database = Arc::new(self.database.for_blog(target));
            self.cache.switch_to_blog(target);
            self.roles = Default::default();
            self.rewrite_cache = Default::default();
        }
    }

    /// `wp-includes/ms-blogs.php::restore_current_blog()`.
    pub fn restore_current_blog(&mut self) -> bool {
        let Some((prev_id, prev_db)) = self.switched_blogs.pop() else {
            return false;
        };
        if prev_id != self.blog_id {
            self.blog_id = prev_id;
            self.database = prev_db;
            self.cache.switch_to_blog(prev_id);
            self.roles = Default::default();
            self.rewrite_cache = Default::default();
        }
        true
    }

    /// Apply a resolved multisite target during request entry (`ms-settings.php`).
    fn apply_resolved_site(&mut self, resolved: &wprs_query::ms_load::ResolvedSite) {
        self.network_id = resolved.network_id;
        self.blog_id = resolved.blog_id;
        self.network_domain = resolved.network_domain.clone();
        self.network_path = resolved.network_path.clone();
        self.current_site_domain = resolved.site_domain.clone();
        self.current_site_path = resolved.site_path.clone();
        self.database = Arc::new(self.database.for_blog(resolved.blog_id));
        self.cache.switch_to_blog(resolved.blog_id);
        self.roles = Default::default();
        self.rewrite_cache = Default::default();
        if resolved.blog_id > 1 {
            let blog_prefix = self.database.prefix().to_string();
            self.hooks.add(
                &format!("auth_user_meta_{blog_prefix}persisted_preferences"),
                "__return_true",
                10,
                wprs_hooks::Callback {
                    accepted_args: 1,
                    function: Arc::new(|_, _| wprs_php::Value::Bool(true)),
                },
            );
        }
        wprs_hooks::do_action(self, "ms_loaded", &[]);
    }

    /// WordPress `AUTOSAVE_INTERVAL` constant (default 60 seconds).
    pub(crate) fn autosave_interval(&self) -> wprs_php::Value {
        self.wp_constants
            .get("AUTOSAVE_INTERVAL")
            .map(config::Constant::to_php_value)
            .unwrap_or(wprs_php::Value::Int(60))
    }
}

pub struct Boot {
    asset_root: PathBuf,
    asset_cache: Arc<assets::AssetCache>,
    js_bundles: Arc<js_bundle::JsBundleCache>,
    workers: rayon::ThreadPool,
    pub database: Arc<wprs_db::Database>,
    shared_cache: Option<Arc<dyn wprs_cache::PersistentCache>>,
    page_cache: Option<Arc<wprs_cache::PageCache>>,
    server_limits: config::ServerConfig,
    hooks: Arc<wprs_hooks::Registry<Ctx>>,
    plugins: Arc<wprs_sdk::PluginRegistry<Ctx>>,
    shared_state: wprs_sdk::SharedStateMap,
    entities: Arc<wprs_formatting::entities::EntityTables>,
    secrets: Arc<wprs_auth::cookie::Secrets>,
    unported_login_constant: Option<&'static str>,
    unported_write_constant: Option<&'static str>,
    disable_wp_cron: bool,
    wp_constants: Arc<std::collections::BTreeMap<String, config::Constant>>,
    /// WP_HTTP_BLOCK_EXTERNAL: outbound HTTP to other hosts fails as
    /// WP_Http::block_request() makes it (wprs has no HTTP client otherwise).
    block_external_http: bool,
    mail: Arc<wprs_mail::MailConfig>,
    /// Multisite runtime configuration (`wprs.toml` / `ms-settings.php`).
    multisite: config::MultisiteConfig,
    /// Pluggable uploads storage (`local`, `s3`/R2, `vercel_blob`).
    storage: Arc<wprs_media::storage::UploadStorage>,
    /// Setup mode (an empty database): install.php runs the installation.
    setup: Option<install::Setup>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SqlDebugMode {
    Off,
    Count,
    Log,
}

fn sql_debug_mode() -> SqlDebugMode {
    static MODE: std::sync::OnceLock<SqlDebugMode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("WPRS_SQL_DEBUG").as_deref() {
        Ok("count" | "header") => SqlDebugMode::Count,
        Ok("log" | "1" | "true" | "verbose") => SqlDebugMode::Log,
        _ => SqlDebugMode::Off,
    })
}

fn log_request_sql(path: &str, query: &str, status: u16, queries: &[String]) {
    let uri = if query.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{query}")
    };
    if let Ok(log_path) = std::env::var("WPRS_SQL_LOG_FILE")
        && !log_path.is_empty()
    {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        if let Ok(_guard) = LOCK.lock()
            && let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
        {
            use std::io::Write;
            let entry = json!({
                "uri": uri,
                "status": status,
                "count": queries.len(),
                "queries": queries,
            });
            let _ = writeln!(file, "{entry}");
        }
        return;
    }
    eprintln!("[wprs-sql] {uri} status={status} queries={}", queries.len());
    for (i, sql) in queries.iter().enumerate() {
        eprintln!("  [{:3}] {sql}", i + 1);
    }
}

/// Constants whose REST post-write effects (trash lifetime, revision limits,
/// media trash) are not ported; their defaults are.
const WRITE_CONSTANTS: &[&str] = &["EMPTY_TRASH_DAYS", "WP_POST_REVISIONS", "MEDIA_TRASH"];

/// Constants whose wp-login.php effects (cookie paths/names, relocation,
/// script concatenation and compression, locale) are not ported.
const LOGIN_CONSTANTS: &[&str] = &[
    "RELOCATE",
    "COOKIEPATH",
    "SITECOOKIEPATH",
    "ADMIN_COOKIE_PATH",
    "PLUGINS_COOKIE_PATH",
    "COOKIE_DOMAIN",
    "COOKIEHASH",
    "TEST_COOKIE",
    "AUTH_COOKIE",
    "SECURE_AUTH_COOKIE",
    "LOGGED_IN_COOKIE",
    "USER_COOKIE",
    "PASS_COOKIE",
    "WP_PLUGIN_URL",
    "CONCATENATE_SCRIPTS",
    "COMPRESS_SCRIPTS",
    "COMPRESS_CSS",
    "ENFORCE_GZIP",
    "SCRIPT_DEBUG",
    "WP_CONTENT_URL",
    "WPLANG",
    "WP_LANG_DIR",
];

struct PrebuiltPageHeaders {
    status: StatusCode,
    raw_headers: axum::http::HeaderMap,
    gzip_headers: Option<axum::http::HeaderMap>,
    br_headers: Option<axum::http::HeaderMap>,
}

fn vary_contains_accept_encoding(value: &str) -> bool {
    value.split(',').any(|part| {
        let trimmed = part.trim();
        trimmed == "*" || trimmed.eq_ignore_ascii_case("accept-encoding")
    })
}

fn build_encoded_header_map(
    raw_headers: &[(axum::http::HeaderName, axum::http::HeaderValue)],
    encoding: &'static str,
    encoded_len: usize,
) -> axum::http::HeaderMap {
    let mut encoded = Vec::with_capacity(raw_headers.len() + 3);
    let mut has_vary_ae = false;
    let mut saw_vary = false;
    for (hname, hval) in raw_headers {
        if *hname == axum::http::header::CONTENT_LENGTH {
            continue;
        }
        if *hname == axum::http::header::VARY {
            saw_vary = true;
            if let Ok(text) = hval.to_str()
                && vary_contains_accept_encoding(text)
            {
                has_vary_ae = true;
            }
        }
        encoded.push((hname.clone(), hval.clone()));
    }
    if !has_vary_ae {
        if saw_vary {
            // Append Accept-Encoding to the first Vary header cleanly.
            if let Some((_, existing)) = encoded
                .iter_mut()
                .find(|(n, _)| *n == axum::http::header::VARY)
                && let Ok(text) = existing.to_str()
                && let Ok(merged) =
                    axum::http::HeaderValue::from_str(&format!("{text}, Accept-Encoding"))
            {
                *existing = merged;
            } else {
                encoded.push((
                    axum::http::header::VARY,
                    axum::http::HeaderValue::from_static("Accept-Encoding"),
                ));
            }
        } else {
            encoded.push((
                axum::http::header::VARY,
                axum::http::HeaderValue::from_static("Accept-Encoding"),
            ));
        }
    }
    encoded.push((
        axum::http::header::CONTENT_ENCODING,
        axum::http::HeaderValue::from_static(encoding),
    ));
    encoded.push((
        axum::http::header::CONTENT_LENGTH,
        axum::http::HeaderValue::from(encoded_len),
    ));
    let mut map = axum::http::HeaderMap::with_capacity(encoded.len());
    for (name, value) in encoded {
        map.append(name, value);
    }
    map
}

fn build_prebuilt_page_headers(cached: &wprs_cache::CachedHttpResponse) -> PrebuiltPageHeaders {
    let status = StatusCode::from_u16(cached.status).unwrap_or(StatusCode::OK);
    let mut raw_pairs = Vec::with_capacity(cached.headers.len());
    let mut raw_headers = axum::http::HeaderMap::with_capacity(cached.headers.len());
    for (name, value) in cached.headers.iter() {
        if let (Ok(hname), Ok(hval)) = (
            axum::http::HeaderName::from_bytes(name.as_bytes()),
            axum::http::HeaderValue::from_str(value),
        ) {
            raw_headers.append(hname.clone(), hval.clone());
            raw_pairs.push((hname, hval));
        }
    }
    let gzip_headers = cached
        .gzip
        .as_ref()
        .map(|gz| build_encoded_header_map(&raw_pairs, "gzip", gz.len()));
    let br_headers = cached
        .brotli
        .as_ref()
        .map(|br| build_encoded_header_map(&raw_pairs, "br", br.len()));
    PrebuiltPageHeaders {
        status,
        raw_headers,
        gzip_headers,
        br_headers,
    }
}

fn build_not_modified_response(
    etag: &str,
    headers: &[(String, String)],
    include_sql_zero: bool,
) -> axum::response::Response {
    let mut response = axum::response::Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::NOT_MODIFIED;
    if let Ok(value) = axum::http::HeaderValue::from_str(etag) {
        response
            .headers_mut()
            .insert(axum::http::header::ETAG, value);
    }
    for (name, value) in headers {
        if (name.eq_ignore_ascii_case("cache-control")
            || name.eq_ignore_ascii_case("vary")
            || name.eq_ignore_ascii_case("expires"))
            && let (Ok(name), Ok(value)) = (
                axum::http::HeaderName::from_bytes(name.as_bytes()),
                axum::http::HeaderValue::from_str(value),
            )
        {
            response.headers_mut().append(name, value);
        }
    }
    if include_sql_zero {
        response.headers_mut().insert(
            axum::http::HeaderName::from_static("x-wprs-sql-count"),
            axum::http::HeaderValue::from_static("0"),
        );
    }
    response
}

fn build_cached_page_response(
    cached: &wprs_cache::CachedHttpResponse,
    head: bool,
    accepted: wprs_cache::AcceptedEncodings,
    include_sql_zero: bool,
) -> axum::response::Response {
    let prebuilt = cached
        .get_or_init_prebuilt(|| build_prebuilt_page_headers(cached))
        .expect("prebuilt page headers type");
    let encoding = accepted.choose(cached.brotli.is_some(), cached.gzip.is_some());
    let (body, header_map) = match encoding {
        wprs_cache::ContentEncoding::Brotli
            if cached.brotli.is_some() && prebuilt.br_headers.is_some() =>
        {
            let body = if head {
                axum::body::Body::empty()
            } else {
                axum::body::Body::from(cached.brotli.as_ref().unwrap().clone())
            };
            (body, prebuilt.br_headers.as_ref().unwrap())
        }
        wprs_cache::ContentEncoding::Gzip
            if cached.gzip.is_some() && prebuilt.gzip_headers.is_some() =>
        {
            let body = if head {
                axum::body::Body::empty()
            } else {
                axum::body::Body::from(cached.gzip.as_ref().unwrap().clone())
            };
            (body, prebuilt.gzip_headers.as_ref().unwrap())
        }
        _ => {
            let body = if head {
                axum::body::Body::empty()
            } else {
                axum::body::Body::from(cached.body.clone())
            };
            (body, &prebuilt.raw_headers)
        }
    };
    let mut response = axum::response::Response::new(body);
    *response.status_mut() = prebuilt.status;
    *response.headers_mut() = header_map.clone();
    if include_sql_zero {
        response.headers_mut().insert(
            axum::http::HeaderName::from_static("x-wprs-sql-count"),
            axum::http::HeaderValue::from_static("0"),
        );
    }
    response
}

fn build_dynamic_response(
    status: u16,
    headers: Vec<(String, String)>,
    body: bytes::Bytes,
    head: bool,
    accepted: wprs_cache::AcceptedEncodings,
) -> axum::response::Response {
    let chosen = accepted.choose(true, true);
    let can_compress = chosen != wprs_cache::ContentEncoding::Identity
        && !head
        && !matches!(status, 100..=199 | 204 | 206 | 304)
        && body.len() >= wprs_cache::page_cache::MIN_GZIP_BYTES;
    let mut already_encoded = false;
    let mut no_transform = false;
    let mut compressible_ct = false;
    if can_compress {
        for (name, value) in &headers {
            if name.eq_ignore_ascii_case("content-encoding") {
                already_encoded = true;
                break;
            }
            if name.eq_ignore_ascii_case("cache-control")
                && value
                    .as_bytes()
                    .windows(12)
                    .any(|w| w.eq_ignore_ascii_case(b"no-transform"))
            {
                no_transform = true;
                break;
            }
            if name.eq_ignore_ascii_case("content-type")
                && wprs_cache::page_cache::is_compressible_content_type(value)
            {
                compressible_ct = true;
            }
        }
    }
    let compressed: Option<(bytes::Bytes, &'static str)> =
        if can_compress && !already_encoded && !no_transform && compressible_ct {
            match chosen {
                wprs_cache::ContentEncoding::Brotli => {
                    wprs_cache::page_cache::brotli_compress_bytes(
                        &body,
                        wprs_cache::page_cache::DYNAMIC_BROTLI_QUALITY,
                    )
                    .map(|b| (b, "br"))
                }
                wprs_cache::ContentEncoding::Gzip => {
                    wprs_cache::page_cache::gzip_compress_bytes(&body, flate2::Compression::fast())
                        .map(|b| (b, "gzip"))
                }
                wprs_cache::ContentEncoding::Identity => None,
            }
        } else {
            None
        };

    if let Some((encoded, ce_name)) = compressed {
        let encoded_len = encoded.len();
        let mut response = axum::response::Response::new(axum::body::Body::from(encoded));
        *response.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
        let headers_mut = response.headers_mut();
        headers_mut.reserve(headers.len() + 3);
        let mut has_vary_ae = false;
        let mut saw_vary = false;
        for (name, value) in headers {
            if name.eq_ignore_ascii_case("content-length") {
                continue;
            }
            if let (Ok(hname), Ok(hval)) = (
                axum::http::HeaderName::from_bytes(name.as_bytes()),
                axum::http::HeaderValue::from_str(&value),
            ) {
                if hname == axum::http::header::VARY {
                    saw_vary = true;
                    if vary_contains_accept_encoding(&value) {
                        has_vary_ae = true;
                    }
                }
                headers_mut.append(hname, hval);
            }
        }
        if !has_vary_ae {
            if saw_vary {
                if let Some(existing) = headers_mut.get(axum::http::header::VARY)
                    && let Ok(text) = existing.to_str()
                    && let Ok(merged) =
                        axum::http::HeaderValue::from_str(&format!("{text}, Accept-Encoding"))
                {
                    headers_mut.insert(axum::http::header::VARY, merged);
                } else {
                    headers_mut.append(
                        axum::http::header::VARY,
                        axum::http::HeaderValue::from_static("Accept-Encoding"),
                    );
                }
            } else {
                headers_mut.insert(
                    axum::http::header::VARY,
                    axum::http::HeaderValue::from_static("Accept-Encoding"),
                );
            }
        }
        headers_mut.insert(
            axum::http::header::CONTENT_ENCODING,
            axum::http::HeaderValue::from_static(ce_name),
        );
        headers_mut.insert(
            axum::http::header::CONTENT_LENGTH,
            axum::http::HeaderValue::from(encoded_len),
        );
        return response;
    }

    let mut response = axum::response::Response::new(if head {
        axum::body::Body::empty()
    } else {
        axum::body::Body::from(body)
    });
    *response.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    let headers_mut = response.headers_mut();
    headers_mut.reserve(headers.len());
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (
            axum::http::HeaderName::from_bytes(name.as_bytes()),
            axum::http::HeaderValue::from_str(&value),
        ) {
            headers_mut.append(name, value);
        }
    }
    response
}

fn has_uncacheable_cookie_headers(headers: &axum::http::HeaderMap) -> bool {
    for value in headers.get_all(axum::http::header::COOKIE) {
        for pair in value.as_bytes().split(|c| *c == b';') {
            let pair = pair.trim_ascii();
            let raw_name = match pair.iter().position(|c| *c == b'=') {
                Some(at) => pair[..at].trim_ascii(),
                None => pair,
            };
            if raw_name.is_empty() {
                continue;
            }
            if raw_name.contains(&b'%') || raw_name.contains(&b'+') {
                let decoded = wprs_php::functions::urldecode(raw_name);
                if wprs_cache::page_cache::is_uncacheable_cookie_name(&decoded) {
                    return true;
                }
            } else if wprs_cache::page_cache::is_uncacheable_cookie_name(raw_name) {
                return true;
            }
        }
    }
    false
}

fn is_mobile_request(headers: &axum::http::HeaderMap, user_agent: Option<&[u8]>) -> bool {
    headers.get("sec-ch-ua-mobile").map_or_else(
        || {
            user_agent.is_some_and(|ua| {
                [
                    b"Mobile".as_slice(),
                    b"Android",
                    b"Silk/",
                    b"Kindle",
                    b"BlackBerry",
                    b"Opera Mini",
                    b"Opera Mobi",
                ]
                .iter()
                .any(|s| ua.windows(s.len()).any(|w| w == *s))
            })
        },
        |hint| hint.as_bytes() == b"?1",
    )
}

#[inline]
fn subdirectory_multisite_asset_tail<'a>(boot: &Boot, raw_path: &'a str) -> Option<&'a str> {
    if !boot.multisite.enabled || boot.multisite.subdomain_install {
        return None;
    }
    let rest = raw_path.strip_prefix('/')?;
    let slash = rest.find('/')?;
    let tail = &rest[slash + 1..];
    if tail.starts_with("wp-includes/")
        || tail.starts_with("wp-admin/")
        || tail.starts_with("wp-content/")
    {
        Some(&raw_path[1 + slash..])
    } else {
        None
    }
}

async fn entry_point(boot: &Arc<Boot>, request: Request) -> impl IntoResponse {
    // Borrow request metadata first so static asset and PageCache hits return
    // directly on the Tokio async edge with near-zero heap allocations.
    let raw_method = request.method().as_str();
    let head = request.method() == axum::http::Method::HEAD;
    let raw_path = request.uri().path();
    let raw_query = request.uri().query().unwrap_or("");
    let headers = request.headers();
    let accepted_encodings = if boot.server_limits.compression {
        wprs_cache::AcceptedEncodings::parse(
            headers
                .get(axum::http::header::ACCEPT_ENCODING)
                .map(|v| v.as_bytes()),
        )
    } else {
        wprs_cache::AcceptedEncodings::IDENTITY
    };
    let if_none_match = headers
        .get(axum::http::header::IF_NONE_MATCH)
        .map(|v| v.as_bytes());
    let range = headers.get(axum::http::header::RANGE).map(|v| v.as_bytes());

    // Fast path 0: Immutable bundled wp-admin JavaScript served zero-copy on
    // the Tokio edge (`[server] bundle_admin_scripts = true`).
    if raw_path.starts_with("/__wprs/bundle/")
        && let Some(response) = boot
            .js_bundles
            .serve_edge(raw_method, raw_path, accepted_encodings)
    {
        return response;
    }

    // Fast path 1: Warm static assets and combined load-scripts.php /
    // load-styles.php bundles served zero-copy directly on the Tokio edge.
    if assets::is_asset_candidate(raw_path)
        && let Some(response) = boot.asset_cache.try_serve_edge(
            raw_method,
            raw_path,
            raw_query,
            if_none_match,
            range,
            accepted_encodings,
        )
    {
        return response;
    }
    if let Some(stripped_asset_path) = subdirectory_multisite_asset_tail(boot, raw_path)
        && assets::is_asset_candidate(stripped_asset_path)
        && let Some(response) = boot.asset_cache.try_serve_edge(
            raw_method,
            stripped_asset_path,
            raw_query,
            if_none_match,
            range,
            accepted_encodings,
        )
    {
        return response;
    }

    let user_agent_ref = headers
        .get(axum::http::header::USER_AGENT)
        .map(|v| v.as_bytes());
    let ie = is_ie(user_agent_ref);
    let mobile = is_mobile_request(headers, user_agent_ref);
    let authorization = headers.contains_key(axum::http::header::AUTHORIZATION);
    let has_wp_nonce = headers.contains_key("x-wp-nonce");
    let has_method_override = headers.contains_key("x-http-method-override");

    // Fast path 2: Opt-in strictly coherent anonymous full-page micro-cache
    // served zero-copy directly on the async edge without spawning onto Rayon
    // or checking out a MySQL connection. Concurrent misses on the same key
    // coalesce via single-flight so only one leader executes on Rayon.
    let setup_pending = boot.setup.as_ref().is_some_and(install::Setup::pending);
    let request_timeout =
        std::time::Duration::from_secs(boot.server_limits.request_timeout_secs.max(1));
    let mut flight_guard: Option<wprs_cache::FlightGuard> = None;
    if !setup_pending && let Some(page_cache) = &boot.page_cache {
        if wprs_cache::page_cache::is_request_cacheable_parts(
            raw_method,
            raw_path,
            raw_query,
            has_uncacheable_cookie_headers(headers),
            authorization,
            has_wp_nonce,
            has_method_override,
        ) {
            let host_bytes = headers
                .get(axum::http::header::HOST)
                .map_or(&b""[..], |v| v.as_bytes());
            let host_cow = String::from_utf8_lossy(host_bytes);
            let origin_ref = headers
                .get(axum::http::header::ORIGIN)
                .map_or(&b""[..], |v| v.as_bytes());
            let accept_ref = headers
                .get(axum::http::header::ACCEPT)
                .map_or(&b""[..], |v| v.as_bytes());
            let key_ref = wprs_cache::PageCacheKeyRef {
                host: host_cow.as_ref(),
                path: raw_path,
                query: raw_query,
                mobile,
                ie,
                origin: origin_ref,
                accept: accept_ref,
            };
            let include_sql_zero = sql_debug_mode() != SqlDebugMode::Off;
            match page_cache.lookup_ref(&key_ref, if_none_match) {
                wprs_cache::PageCacheLookup::Hit(cached) => {
                    return build_cached_page_response(
                        &cached,
                        head,
                        accepted_encodings,
                        include_sql_zero,
                    );
                }
                wprs_cache::PageCacheLookup::NotModified { etag, headers } => {
                    return build_not_modified_response(&etag, &headers, include_sql_zero);
                }
                wprs_cache::PageCacheLookup::Miss => {
                    let dep_mask =
                        wprs_cache::page_cache::classify_page_dep_mask(raw_path, raw_query);
                    match page_cache.acquire_flight(key_ref.to_owned_key(), dep_mask, if_none_match)
                    {
                        wprs_cache::FlightSlot::Hit(cached) => {
                            return build_cached_page_response(
                                &cached,
                                head,
                                accepted_encodings,
                                include_sql_zero,
                            );
                        }
                        wprs_cache::FlightSlot::NotModified { etag, headers } => {
                            return build_not_modified_response(&etag, &headers, include_sql_zero);
                        }
                        wprs_cache::FlightSlot::Leader(guard) => {
                            flight_guard = Some(guard);
                        }
                        wprs_cache::FlightSlot::Follower(waiter) => {
                            match tokio::time::timeout(request_timeout, waiter.wait()).await {
                                Ok(wprs_cache::FlightOutcome::Cached(cached)) => {
                                    if cached.status == 200
                                        && let Some(inm) = if_none_match
                                        && wprs_cache::page_cache::if_none_match_matches(
                                            inm,
                                            &cached.etag,
                                        )
                                    {
                                        return build_not_modified_response(
                                            &cached.etag,
                                            &cached.headers,
                                            include_sql_zero,
                                        );
                                    }
                                    return build_cached_page_response(
                                        &cached,
                                        head,
                                        accepted_encodings,
                                        include_sql_zero,
                                    );
                                }
                                Ok(wprs_cache::FlightOutcome::Bypass) => {
                                    // Leader could not cache (non-cacheable response, concurrent
                                    // write, or error/panic); fall through and render normally.
                                }
                                Err(_) => {
                                    tracing::error!(
                                        "Coalesced request timed out after {}s",
                                        request_timeout.as_secs()
                                    );
                                    return (
                                        StatusCode::GATEWAY_TIMEOUT,
                                        Json(json!({"code": "wprs_request_timeout"})),
                                    )
                                        .into_response();
                                }
                            }
                        }
                        wprs_cache::FlightSlot::Disabled => {}
                    }
                }
            }
        } else {
            page_cache.record_bypass();
        }
    }

    // Slow path: materialize owned request fields and dispatch to the blocking worker pool.
    // HEAD runs as GET for WordPress controllers and sends headers only:
    // template-loader.php exits on HEAD (exit_on_http_head) and the REST server
    // matches HEAD to GET routes and drops the body.
    let method: std::borrow::Cow<'static, str> = if head || raw_method == "GET" {
        std::borrow::Cow::Borrowed("GET")
    } else if raw_method == "POST" {
        std::borrow::Cow::Borrowed("POST")
    } else {
        std::borrow::Cow::Owned(raw_method.to_string())
    };
    let path = raw_path.to_string();
    let query = raw_query.to_string();
    let peer = request
        .extensions()
        .get::<axum::extract::ConnectInfo<PeerAddr>>()
        .map(|peer| peer.0.0.ip())
        .or_else(|| {
            request
                .extensions()
                .get::<axum::extract::ConnectInfo<SocketAddr>>()
                .map(|peer| peer.0.ip())
        });
    let request_ip = client_ip(
        headers,
        peer,
        boot.server_limits.client_ip_header.as_deref(),
    );
    let user_agent = user_agent_ref.map(<[u8]>::to_vec);
    let http_referer = headers
        .get(axum::http::header::REFERER)
        .map(|v| v.as_bytes().to_vec());
    let http_accept_encoding = headers
        .get(axum::http::header::ACCEPT_ENCODING)
        .map(|v| v.as_bytes().to_vec());
    let request_host = headers
        .get(axum::http::header::HOST)
        .map(|value| value.as_bytes().to_vec())
        .unwrap_or_default();
    let request_uri = request
        .uri()
        .path_and_query()
        .map_or_else(|| path.clone(), |p| p.as_str().to_string());
    let http_origin = headers
        .get(axum::http::header::ORIGIN)
        .map(|value| value.as_bytes().to_vec());
    let asset_etag = if_none_match.map(<[u8]>::to_vec);
    let asset_range = range.map(<[u8]>::to_vec);
    let method_override = headers
        .get("x-http-method-override")
        .map(|v| v.as_bytes().to_vec());
    // PHP's cookie parser: `;`-separated pairs, URL-decoded values; the first
    // occurrence of a name wins. Name mangling of `.`/space is not ported and
    // such names are kept verbatim.
    let mut cookies: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for value in headers.get_all(axum::http::header::COOKIE) {
        for pair in value.as_bytes().split(|c| *c == b';') {
            let pair = pair.trim_ascii();
            let (name, value) = match pair.iter().position(|c| *c == b'=') {
                Some(at) => (&pair[..at], &pair[at + 1..]),
                None => (pair, &b""[..]),
            };
            let name = wprs_php::functions::urldecode(name.trim_ascii());
            if !name.is_empty() && !cookies.iter().any(|(n, _)| *n == name) {
                cookies.push((name, wprs_php::functions::urldecode(value)));
            }
        }
    }
    let wp_nonce = headers
        .get("x-wp-nonce")
        .map(|value| value.as_bytes().to_vec());
    let accept = headers
        .get(axum::http::header::ACCEPT)
        .map(|value| value.as_bytes().to_vec());
    let request_headers: Vec<(String, Vec<u8>)> = [
        "content-disposition",
        "content-md5",
        "authorization",
        "if-none-match",
        "if-modified-since",
        "x-forwarded-proto",
    ]
    .iter()
    .filter_map(|name| {
        headers
            .get(*name)
            .map(|value| (name.to_string(), value.as_bytes().to_vec()))
    })
    .collect();
    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .map(|value| value.as_bytes().to_vec());

    let max_body = boot.server_limits.max_body_bytes;
    let body = if head
        || (raw_method == "GET"
            && !headers.contains_key(axum::http::header::CONTENT_LENGTH)
            && !headers.contains_key(axum::http::header::TRANSFER_ENCODING))
    {
        Vec::new()
    } else {
        match axum::body::to_bytes(request.into_body(), max_body).await {
            Ok(body) => body.to_vec(),
            Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        }
    };
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let state = Arc::clone(boot);
    boot.workers.spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let mut flight_guard = flight_guard;
            let prefers_html = accept.as_deref().is_some_and(accept_prefers_html);
            let not_implemented = |function: &str, detail: Option<&str>| {
                not_implemented_response(prefers_html, function, detail)
            };
            let asset_method = if head { "HEAD" } else { method.as_ref() };
            if let Some(response) = assets::serve_with_cache(
                &state.asset_root,
                Some(&state.asset_cache),
                asset_method,
                &path,
                &query,
                asset_etag.as_deref(),
                asset_range.as_deref(),
                accepted_encodings,
            ) {
                return response;
            }
            // Subdirectory multisite static asset rewrite:
            // `^([_0-9a-zA-Z-]+/)?(wp-(content|admin|includes).*) -> /$2`
            if let Some(stripped_asset_path) = subdirectory_multisite_asset_tail(&state, &path)
                && let Some(response) = assets::serve_with_cache(
                    &state.asset_root,
                    Some(&state.asset_cache),
                    asset_method,
                    stripped_asset_path,
                    &query,
                    asset_etag.as_deref(),
                    asset_range.as_deref(),
                    accepted_encodings,
                )
            {
                return response;
            }
            let connection = if state.shared_cache.is_some() && !setup_pending {
                state.database.lazy_connection()
            } else {
                match state.database.connection() {
                    Ok(connection) => connection,
                    Err(error) => {
                        tracing::error!(%error, "Database checkout failed");
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(json!({"code":"wprs_database_unavailable"})),
                        )
                            .into_response();
                    }
                }
            };
            let sql_debug = sql_debug_mode();
            let mut ctx = Ctx {
                installing: state.setup.as_ref().is_some_and(install::Setup::pending),
                request_uri: request_uri.into_bytes(),
                request_host,
                request_ip,
                user_agent,
                http_referer,
                http_accept_encoding,
                http_origin,
                method_override,
                cookies,
                wp_nonce,
                authorization,
                rest_body: (body, content_type),
                request_headers,
                accept,
                ..Ctx::booted(&state, &method, connection)
            };
            if sql_debug == SqlDebugMode::Log {
                ctx.connection.set_record_queries(true);
            }
            ctx.theme.mobile = mobile;
            match ie {
                Some(ie) => ctx.theme.is_ie = ie,
                None => ctx.theme.chrome_frame = true,
            }
            let installing = state.setup.as_ref().is_some_and(install::Setup::pending);
            // Multisite bootstrap (`wp-includes/ms-settings.php`): resolve current
            // network and site from `wp_site`/`wp_blogs` and strip sub-site path
            // prefix on subdirectory installs before plugin load & route dispatch.
            let mut effective_path = path.clone();
            if state.multisite.enabled && !installing {
                let ms_cfg = wprs_query::ms_load::MsBootstrapConfig {
                    subdomain_install: state.multisite.subdomain_install,
                    domain_current_site: state.multisite.domain_current_site.clone(),
                    path_current_site: state.multisite.path_current_site.clone(),
                    site_id_current_site: state.multisite.site_id_current_site,
                    blog_id_current_site: state.multisite.blog_id_current_site,
                };
                let host_str = String::from_utf8_lossy(&ctx.request_host).into_owned();
                match wprs_query::ms_load::ms_load_current_site_and_network(
                    &mut ctx, &ms_cfg, &host_str, &path,
                ) {
                    Ok(resolved) => {
                        effective_path = resolved.strip_from_path(&path).into_owned();
                        ctx.apply_resolved_site(&resolved);
                        let is_network_admin = effective_path.starts_with("/wp-admin/network");
                        if !is_network_admin {
                            match resolved.status {
                                wprs_query::ms_load::SiteStatus::Active => {}
                                wprs_query::ms_load::SiteStatus::NotFound => {
                                    return (
                                        StatusCode::NOT_FOUND,
                                        [(
                                            axum::http::header::CONTENT_TYPE,
                                            "text/html; charset=UTF-8",
                                        )],
                                        "The site you have requested is not installed properly.",
                                    )
                                        .into_response();
                                }
                                wprs_query::ms_load::SiteStatus::Deleted => {
                                    return (
                                        StatusCode::GONE,
                                        [(
                                            axum::http::header::CONTENT_TYPE,
                                            "text/html; charset=UTF-8",
                                        )],
                                        "This site is no longer available.",
                                    )
                                        .into_response();
                                }
                                wprs_query::ms_load::SiteStatus::Archived => {
                                    return (
                                        StatusCode::FORBIDDEN,
                                        [(
                                            axum::http::header::CONTENT_TYPE,
                                            "text/html; charset=UTF-8",
                                        )],
                                        "This site has been archived or suspended.",
                                    )
                                        .into_response();
                                }
                                wprs_query::ms_load::SiteStatus::Spam => {
                                    return (
                                        StatusCode::FORBIDDEN,
                                        [(
                                            axum::http::header::CONTENT_TYPE,
                                            "text/html; charset=UTF-8",
                                        )],
                                        "This site has been archived or suspended.",
                                    )
                                        .into_response();
                                }
                            }
                        }
                    }
                    Err(error) => {
                        tracing::error!(%error, path, "Multisite site resolution failed");
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({"code": "wprs_multisite_error"})),
                        )
                            .into_response();
                    }
                }
            }
            if !installing && !state.plugins.is_empty() {
                let active = match active_plugin_files(&mut ctx) {
                    Ok(active) => active,
                    Err(error) => {
                        tracing::error!(%error, "Could not read active plugins");
                        return not_implemented("active_plugins", Some(&error.to_string()));
                    }
                };
                if !active.is_empty() {
                    if active.iter().any(|file| !ctx.is_plugin_installed(file)) {
                        return not_implemented(
                            "an uncompiled active plugin",
                            Some(
                                "One or more active plugins are not compiled into this WPRS server.",
                            ),
                        );
                    }
                    ctx.loaded_plugin_files = active.clone();
                    let errors = state.plugins.load_active(&active, &mut ctx);
                    if !errors.is_empty() {
                        for error in errors {
                            tracing::error!(%error, path, "Compiled plugin failed during load");
                        }
                        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                    }
                    wprs_sdk::hooks::do_action(&mut ctx, wprs_sdk::hooks::PLUGINS_LOADED, &[]);
                }
            }
            if !installing && let Err(error) = admin::theme_switch::wp_widgets_init(&mut ctx) {
                tracing::warn!(%error, path, "WordPress behavior is not implemented");
                return not_implemented("wp_widgets_init", Some(&error));
            }
            let routed = if effective_path == "/wp-admin/setup-config.php" {
                setup_config::config_exists(&query, &ctx.rest_body.0, ctx.rest_body.1.as_deref())
                    .map(Some)
            } else if effective_path == "/wp-admin/install.php" {
                install::serve(&mut ctx, &state, &query)
            } else if state.setup.as_ref().is_some_and(install::Setup::pending) {
                install::wp_not_installed(&mut ctx)
            } else {
                dispatch(&mut ctx, &effective_path, &query)
            };
            let mut response = match routed {
                Ok(Some(mut feed)) => {
                    if state.server_limits.bundle_admin_scripts
                        && feed.status == 200
                        && effective_path.starts_with("/wp-admin/")
                        && feed.body.len() > 256
                        && feed.headers.iter().any(|(k, v)| {
                            k.eq_ignore_ascii_case("content-type")
                                && v.to_ascii_lowercase().starts_with("text/html")
                        })
                    {
                        feed.body = js_bundle::bundle_admin_html(
                            feed.body,
                            &state.asset_cache,
                            &state.js_bundles,
                        );
                    }
                    if ctx
                        .plugin_extensions
                        .security_policy
                        .as_ref()
                        .is_some_and(|p| p.security_headers)
                    {
                        for (name, val) in [
                            ("X-Content-Type-Options", "nosniff"),
                            ("X-Frame-Options", "SAMEORIGIN"),
                            ("Referrer-Policy", "strict-origin-when-cross-origin"),
                            (
                                "Permissions-Policy",
                                "camera=(), microphone=(), geolocation=()",
                            ),
                        ] {
                            if !feed
                                .headers
                                .iter()
                                .any(|(k, _)| k.eq_ignore_ascii_case(name))
                            {
                                feed.headers.push((name.to_owned(), val.to_owned()));
                            }
                        }
                    }
                    let body_bytes = bytes::Bytes::from(feed.body);
                    if let Some(guard) = flight_guard.take() {
                        if wprs_cache::page_cache::is_response_cacheable(
                            feed.status,
                            &feed.headers,
                            body_bytes.len(),
                        ) && guard.is_stamp_valid()
                            && let Some(cached) = guard.finish_store(
                                feed.status,
                                feed.headers.clone(),
                                body_bytes.clone(),
                            )
                        {
                            build_cached_page_response(&cached, head, accepted_encodings, false)
                        } else {
                            build_dynamic_response(
                                feed.status,
                                feed.headers,
                                body_bytes,
                                head,
                                accepted_encodings,
                            )
                        }
                    } else {
                        build_dynamic_response(
                            feed.status,
                            feed.headers,
                            body_bytes,
                            head,
                            accepted_encodings,
                        )
                    }
                }
                Ok(None) => not_implemented("dispatch_entry_point", None),
                Err(error) => {
                    tracing::warn!(%error, path, "WordPress behavior is not implemented");
                    not_implemented("dispatch_entry_point", Some(&error))
                }
            };
            if sql_debug != SqlDebugMode::Off {
                let count = ctx.connection.query_count();
                if let Ok(value) = axum::http::HeaderValue::from_str(&count.to_string()) {
                    response.headers_mut().insert(
                        axum::http::HeaderName::from_static("x-wprs-sql-count"),
                        value,
                    );
                }
                if sql_debug == SqlDebugMode::Log {
                    log_request_sql(
                        &path,
                        &query,
                        response.status().as_u16(),
                        ctx.connection.queries(),
                    );
                }
            }
            response
        }));
        match outcome {
            Ok(response) => {
                let _ = sender.send(response);
            }
            Err(_) => {
                tracing::error!("Request handler panicked; recovered at request boundary");
                let _ = sender.send(
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"code": "wprs_internal_error"})),
                    )
                        .into_response(),
                );
            }
        }
    });
    match tokio::time::timeout(request_timeout, receiver).await {
        Ok(Ok(response)) if head => {
            let (parts, _) = response.into_parts();
            axum::response::Response::from_parts(parts, axum::body::Body::empty())
        }
        Ok(Ok(response)) => response,
        Ok(Err(_)) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        Err(_) => {
            tracing::error!("Request timed out after {}s", request_timeout.as_secs());
            (
                StatusCode::GATEWAY_TIMEOUT,
                Json(json!({"code": "wprs_request_timeout"})),
            )
                .into_response()
        }
    }
}

/// Returns `true` when an `Accept` header prefers HTML (`text/html` with a
/// positive quality value at least as high as any JSON media range). API,
/// JSON, and default test requests without `text/html` return `false`.
fn accept_prefers_html(accept: &[u8]) -> bool {
    let accept = String::from_utf8_lossy(accept);
    let mut html_q: Option<f32> = None;
    let mut json_q: Option<f32> = None;
    for raw_item in accept.split(',') {
        let mut parts = raw_item.split(';');
        let media = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        if media.is_empty() {
            continue;
        }
        let mut q = 1.0_f32;
        for param in parts {
            let param = param.trim();
            if let Some((k, v)) = param.split_once('=')
                && k.trim().eq_ignore_ascii_case("q")
                && let Ok(parsed) = v.trim().parse::<f32>()
            {
                q = parsed;
            }
        }
        if media == "text/html" {
            html_q = Some(html_q.map_or(q, |prev| prev.max(q)));
        } else if media == "application/json"
            || (media.starts_with("application/") && media.ends_with("+json"))
        {
            json_q = Some(json_q.map_or(q, |prev| prev.max(q)));
        }
    }
    html_q.is_some_and(|hq| hq > 0.0 && json_q.is_none_or(|jq| hq >= jq))
}

fn escape_html_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Builds a `501 Not Implemented` response: styled WordPress-like HTML for
/// browsers (`Accept: text/html`), or the standard JSON payload for API/test
/// clients.
fn not_implemented_response(
    prefers_html: bool,
    function: &str,
    detail: Option<&str>,
) -> axum::response::Response {
    if !prefers_html {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({"code": "wprs_not_implemented", "function": function})),
        )
            .into_response();
    }
    let reason = detail
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("This WordPress feature or endpoint is not yet implemented in WPRS.");
    let escaped_reason = escape_html_text(reason);
    let style = include_str!("wp_die_style.html");
    let html = format!(
        "<!DOCTYPE html>\n\
<html lang=\"en-US\">\n\
<head>\n\
\t<meta http-equiv=\"Content-Type\" content=\"text/html; charset=UTF-8\" />\n\
\t<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\" />\n\
\t<meta name=\"robots\" content=\"noindex, nofollow\" />\n\
\t<title>Feature Not Yet Supported &rsaquo; WPRS</title>\n\
{style}\n\
</head>\n\
<body id=\"error-page\">\n\
\t<h1>Feature Not Yet Supported</h1>\n\
\t<div class=\"wp-die-message\">\n\
\t\t<p>Sorry, this request uses a WordPress feature that is not yet implemented in WPRS.</p>\n\
\t\t<p><code>{escaped_reason}</code></p>\n\
\t</div>\n\
\t<p>\n\
\t\t<a class=\"button button-large\" href=\"javascript:history.back()\">&laquo; Go Back</a>\n\
\t\t<a class=\"button button-large\" href=\"/wp-admin/\">Back to Dashboard</a>\n\
\t</p>\n\
</body>\n\
</html>\n"
    );
    (
        StatusCode::NOT_IMPLEMENTED,
        [
            (axum::http::header::CONTENT_TYPE, "text/html; charset=UTF-8"),
            (
                axum::http::header::CACHE_CONTROL,
                "no-cache, must-revalidate, max-age=0, no-store, private",
            ),
        ],
        html,
    )
        .into_response()
}

/// The front controller's state: the booted site, or setup-config.php
/// until a configuration file exists.
struct Front {
    boot: std::sync::RwLock<Option<Arc<Boot>>>,
    boot_fast: std::sync::OnceLock<Arc<Boot>>,
    setup_config: Option<setup_config::SetupConfig>,
    started_at: std::time::Instant,
}

async fn health_endpoint(State(front): State<Arc<Front>>) -> impl IntoResponse {
    let uptime_seconds = front.started_at.elapsed().as_secs();
    let boot = front.boot.read().expect("front lock").clone();
    let Some(boot) = boot else {
        return (
            StatusCode::OK,
            Json(json!({
                "service": "wprs",
                "status": "setup",
                "version": env!("CARGO_PKG_VERSION"),
                "uptime_seconds": uptime_seconds,
                "db_ready": false,
                "cache": {"shared": false},
            })),
        );
    };
    let setup_pending = boot.setup.as_ref().is_some_and(install::Setup::pending);
    let db = Arc::clone(&boot.database);
    let db_ready = tokio::task::spawn_blocking(move || db.ping().is_ok())
        .await
        .unwrap_or(false);
    let cache = match &boot.shared_cache {
        Some(shared) => {
            let stats = shared.stats();
            json!({
                "shared": true,
                "entries": stats.entries,
                "max_entries": stats.max_entries,
                "ttl_secs": stats.ttl_secs,
                "hits": stats.hits,
                "misses": stats.misses,
                "evictions": stats.evictions,
                "invalidations": stats.invalidations,
                "write_epoch": stats.write_epoch,
            })
        }
        None => json!({"shared": false}),
    };
    let page_cache_json = match &boot.page_cache {
        Some(pc) => {
            let s = pc.stats();
            json!({
                "enabled": true,
                "entries": s.entries,
                "max_entries": s.max_entries,
                "ttl_secs": s.ttl_secs,
                "hits": s.hits,
                "hits_304": s.hits_304,
                "misses": s.misses,
                "coalesced": s.coalesced,
                "stores": s.stores,
                "bypasses": s.bypasses,
                "evictions": s.evictions,
                "write_epoch": s.write_epoch,
            })
        }
        None => json!({"enabled": false}),
    };
    let (code, status) = if setup_pending {
        (StatusCode::OK, "setup")
    } else if db_ready {
        (StatusCode::OK, "ok")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "degraded")
    };
    (
        code,
        Json(json!({
            "service": "wprs",
            "status": status,
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_seconds": uptime_seconds,
            "db_ready": db_ready,
            "cache": cache,
            "page_cache": page_cache_json,
        })),
    )
}

async fn front_entry(
    State(front): State<Arc<Front>>,
    request: Request,
) -> axum::response::Response {
    if let Some(boot) = front.boot_fast.get() {
        return entry_point(boot, request).await.into_response();
    }
    let boot = front.boot.read().expect("front lock").clone();
    match boot {
        Some(boot) => {
            let _ = front.boot_fast.set(Arc::clone(&boot));
            entry_point(&boot, request).await.into_response()
        }
        None => setup_config::entry(front, request).await,
    }
}

/// The client address: the socket peer, or the address a reverse proxy
/// (Cloudflare, Vercel, Caddy/Nginx) forwarded.
///
/// Forwarding headers are client-controlled unless a proxy overwrites them, so
/// they are read only where a proxy is known to be in front: `trusted_header`
/// (`[server] client_ip_header`) names the one header that proxy sets, and
/// without it the usual headers are accepted only from a loopback or private
/// peer, never from a client connected directly.
fn client_ip(
    headers: &axum::http::HeaderMap,
    peer: Option<std::net::IpAddr>,
    trusted_header: Option<&str>,
) -> Option<String> {
    let header_ip = |name: &str, last: bool| {
        let value = headers.get(name)?.to_str().ok()?;
        let mut hops = value.split(',');
        let candidate = if last { hops.next_back() } else { hops.next() }?.trim();
        candidate
            .parse::<std::net::IpAddr>()
            .is_ok()
            .then(|| candidate.to_owned())
    };
    let forwarded = match trusted_header {
        // A proxy appends the address it saw, so its entry is the last one.
        Some(name) => header_ip(&name.to_ascii_lowercase(), true),
        None if peer.is_none_or(is_proxy_peer) => {
            ["cf-connecting-ip", "x-real-ip", "x-forwarded-for"]
                .into_iter()
                .find_map(|name| header_ip(name, false))
        }
        None => None,
    };
    forwarded.or_else(|| peer.map(|ip| ip.to_string()))
}

/// Whether a connection comes from an address only a local or platform proxy
/// can have: loopback, private, link-local, carrier-grade NAT or unique local.
fn is_proxy_peer(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || (v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64)
        }
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_proxy_peer(std::net::IpAddr::V4(v4)),
            None => v6.is_loopback() || v6.segments()[0] & 0xfe00 == 0xfc00,
        },
    }
}

/// Extensions (compiled plugins, classic themes, CLI/XML-RPC dispatchers, and
/// build-time discovery tables) registered by the thin `wprs` binary crate at startup.
pub use wprs_feeds::Response;

/// Handler function for optional HTTP/AJAX extension endpoints registered by the binary crate.
pub type RequestHandler = fn(&mut Ctx, &str) -> Result<Option<Response>, String>;

pub struct RuntimeExtensions {
    pub plugins: Arc<wprs_sdk::PluginRegistry<Ctx>>,
    pub classic_themes: &'static [&'static dyn wprs_theme::classic::Theme<Ctx>],
    pub discovered_plugins: &'static [wprs_sdk::DiscoveredExtension],
    pub discovered_themes: &'static [wprs_sdk::DiscoveredExtension],
    pub cli_main: Option<fn(Vec<String>) -> i32>,
    pub xmlrpc_serve: Option<RequestHandler>,
    pub extra_admin_screens: &'static [&'static [admin::routes::Screen]],
    pub extra_admin_ajax: Option<RequestHandler>,
}

static RUNTIME_EXTENSIONS: std::sync::OnceLock<RuntimeExtensions> = std::sync::OnceLock::new();

pub(crate) fn extra_admin_screens() -> &'static [&'static [admin::routes::Screen]] {
    RUNTIME_EXTENSIONS
        .get()
        .map(|ext| ext.extra_admin_screens)
        .unwrap_or(&[])
}

pub(crate) fn dispatch_extra_admin_ajax(
    ctx: &mut Ctx,
    query: &str,
) -> Result<Option<Response>, String> {
    if let Some(handler) = RUNTIME_EXTENSIONS
        .get()
        .and_then(|ext| ext.extra_admin_ajax)
    {
        handler(ctx, query)
    } else {
        Ok(None)
    }
}

/// Compiled-in Rust plugin registry registered by the binary crate (SPEC §9.4).
fn compiled_plugins() -> Arc<wprs_sdk::PluginRegistry<Ctx>> {
    RUNTIME_EXTENSIONS
        .get()
        .map(|ext| Arc::clone(&ext.plugins))
        .unwrap_or_else(|| Arc::new(wprs_sdk::PluginRegistry::new()))
}

/// Compiled-in classic themes registered by the binary crate (ADR 0014).
pub(crate) fn classic_themes() -> &'static [&'static dyn wprs_theme::classic::Theme<Ctx>] {
    RUNTIME_EXTENSIONS
        .get()
        .map(|ext| ext.classic_themes)
        .unwrap_or(&[])
}

impl Ctx {
    /// Compiled-in plugins whose corresponding entry exists in the active site's
    /// `wp-content/plugins/` directory.
    pub fn installed_plugins(&self) -> Vec<wprs_sdk::PluginMeta> {
        let Some(root) = login::INSTALL_ROOT.get() else {
            return Vec::new();
        };
        let plugins_dir = root.join("wp-content/plugins");
        if !plugins_dir.is_dir() {
            return Vec::new();
        }
        self.plugins
            .list()
            .into_iter()
            .filter(|meta| {
                plugins_dir.join(&meta.file).exists() || plugins_dir.join(&meta.slug).exists()
            })
            .collect()
    }

    /// True if `file` names a compiled-in plugin installed in the active site root.
    pub(crate) fn is_plugin_installed(&self, file: &str) -> bool {
        let Some(meta) = self.plugins.meta(file) else {
            return false;
        };
        let Some(root) = login::INSTALL_ROOT.get() else {
            return false;
        };
        let plugins_dir = root.join("wp-content/plugins");
        plugins_dir.join(&meta.file).exists() || plugins_dir.join(&meta.slug).exists()
    }
}

impl wprs_sdk::ExtensionContext for Ctx {
    fn extensions(&mut self) -> &mut wprs_sdk::ExtensionRegistry<Self> {
        &mut self.plugin_extensions
    }

    fn extensions_ref(&self) -> &wprs_sdk::ExtensionRegistry<Self> {
        &self.plugin_extensions
    }

    fn on_register_shortcode(&mut self, tag: &str) {
        let _ = self.feed.shortcodes.registry.add(
            tag.as_bytes(),
            wprs_php::Value::String(format!("wprs_plugin_shortcode_{tag}").into_bytes()),
        );
    }
}

impl wprs_sdk::PluginHost for Ctx {
    fn host_site_url(&mut self) -> String {
        login::site_url(self, "", None)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    }

    fn host_admin_url(&mut self, path: &str) -> String {
        login::admin_url(self, path, "admin")
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_else(|_| format!("/wp-admin/{path}"))
    }

    fn host_current_user_can(&mut self, cap: &str) -> bool {
        wprs_auth::capabilities::current_user_can(self, cap.as_bytes(), &[]).unwrap_or(false)
    }

    fn host_create_nonce(&mut self, action: &str) -> String {
        admin::page::nonce(self, action).unwrap_or_default()
    }

    fn host_verify_nonce(&mut self, nonce: &str, action: &str) -> bool {
        admin::media_ajax::verify_nonce(self, nonce.as_bytes(), action).unwrap_or(false)
    }

    fn host_shared_state(&self) -> &wprs_sdk::SharedStateMap {
        &self.shared_state
    }

    fn host_current_post_id(&mut self) -> Option<i64> {
        self.feed
            .post
            .as_ref()
            .map(wprs_query::wp_query::post_id)
            .filter(|&id| id > 0)
    }

    fn host_post_type(&mut self, post_id: i64) -> Option<String> {
        if post_id <= 0 {
            return None;
        }
        let row = wprs_query::cache::get_post(self, post_id).ok()??;
        let pt = wprs_query::wp_query::post_field(&row, "post_type")?;
        Some(String::from_utf8_lossy(pt).into_owned())
    }

    fn host_get_post_meta(&mut self, post_id: i64, key: &str) -> Option<String> {
        if post_id <= 0 {
            return None;
        }
        let values = wprs_query::cache::get_meta_values(
            self,
            wprs_cache::MetaGroup::Post,
            post_id,
            key.as_bytes(),
        )
        .ok()?;
        values
            .into_iter()
            .next()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    fn host_update_post_meta(
        &mut self,
        post_id: i64,
        key: &str,
        value: &str,
    ) -> Result<(), String> {
        if post_id <= 0 {
            return Err("Invalid post ID".into());
        }
        wprs_rest::media_writes::set_meta(
            self,
            post_id,
            key,
            &wprs_php::Value::String(value.as_bytes().to_vec()),
        )
        .map_err(|e| e.to_string())
    }

    fn host_delete_post_meta(&mut self, post_id: i64, key: &str) -> Result<(), String> {
        if post_id <= 0 {
            return Ok(());
        }
        let p = wprs_query::QueryContext::table_prefix(self);
        let esc_key = String::from_utf8_lossy(&wprs_db::esc_sql(key.as_bytes())).into_owned();
        wprs_query::QueryContext::query_rows(
            self,
            &format!(
                "DELETE FROM {p}postmeta WHERE post_id = {post_id} AND meta_key = '{esc_key}'"
            ),
        )
        .map_err(|e| e.to_string())?;
        let _ = self
            .cache
            .delete(&wprs_php::Value::Int(post_id), b"post_meta");
        Ok(())
    }

    fn host_attachment_info(&mut self, attachment_id: i64) -> Option<wprs_sdk::HostAttachmentInfo> {
        if attachment_id <= 0 {
            return None;
        }
        let row = wprs_query::cache::get_post(self, attachment_id).ok()??;
        if wprs_query::wp_query::post_field(&row, "post_type") != Some(b"attachment") {
            return None;
        }
        let url = wprs_feeds::FeedContext::attachment_url(self, attachment_id)
            .ok()
            .flatten()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_else(|| {
                String::from_utf8_lossy(&wprs_feeds::content::field(&row, "guid")).into_owned()
            });
        let title =
            String::from_utf8_lossy(&wprs_feeds::content::field(&row, "post_title")).into_owned();
        let alt = self
            .host_get_post_meta(attachment_id, "_wp_attachment_image_alt")
            .unwrap_or_default();
        let mut width = 0u32;
        let mut height = 0u32;
        if let Some(meta_raw) = self.host_get_post_meta(attachment_id, "_wp_attachment_metadata")
            && let wprs_php::Value::Array(arr) =
                wprs_php::storage::maybe_unserialize_php(meta_raw.as_bytes())
        {
            if let Some(w) = arr.get(&wprs_php::Key::from_bytes(b"width".to_vec())) {
                width = u32::try_from(w.to_int()).unwrap_or(0);
            }
            if let Some(h) = arr.get(&wprs_php::Key::from_bytes(b"height".to_vec())) {
                height = u32::try_from(h.to_int()).unwrap_or(0);
            }
        }
        Some(wprs_sdk::HostAttachmentInfo {
            id: attachment_id,
            url,
            alt,
            title,
            width,
            height,
        })
    }

    fn host_post_summary(&mut self, post_id: i64) -> Option<wprs_sdk::HostPostSummary> {
        if post_id <= 0 {
            return None;
        }
        let p = wprs_query::QueryContext::table_prefix(self);
        let row = wprs_query::QueryContext::query_rows(
            self,
            &format!("SELECT * FROM {p}posts WHERE ID = {post_id} LIMIT 1"),
        )
        .ok()?
        .into_iter()
        .next()?;
        let url = wprs_feeds::content::get_permalink(self, &row)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        Some(wprs_sdk::HostPostSummary {
            id: post_id,
            title: String::from_utf8_lossy(&wprs_feeds::content::field(&row, "post_title"))
                .into_owned(),
            url,
            post_type: String::from_utf8_lossy(&wprs_feeds::content::field(&row, "post_type"))
                .into_owned(),
            status: String::from_utf8_lossy(&wprs_feeds::content::field(&row, "post_status"))
                .into_owned(),
        })
    }

    fn host_list_posts(&mut self, limit: usize) -> Vec<wprs_sdk::HostPostSummary> {
        let p = wprs_query::QueryContext::table_prefix(self);
        let Ok(rows) = wprs_query::QueryContext::query_rows(
            self,
            &format!(
                "SELECT * FROM {p}posts WHERE post_type IN ('post', 'page') AND post_status NOT IN ('auto-draft', 'trash', 'inherit') ORDER BY ID DESC LIMIT {limit}"
            ),
        ) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let id = wprs_query::wp_query::post_id(&row);
            let url = wprs_feeds::content::get_permalink(self, &row)
                .ok()
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            out.push(wprs_sdk::HostPostSummary {
                id,
                title: String::from_utf8_lossy(&wprs_feeds::content::field(&row, "post_title"))
                    .into_owned(),
                url,
                post_type: String::from_utf8_lossy(&wprs_feeds::content::field(&row, "post_type"))
                    .into_owned(),
                status: String::from_utf8_lossy(&wprs_feeds::content::field(&row, "post_status"))
                    .into_owned(),
            });
        }
        out
    }

    fn host_is_singular(&mut self) -> bool {
        wprs_theme::ThemeContext::theme_state(self)
            .main
            .as_ref()
            .is_some_and(|query| query.flags.is_singular)
    }

    fn host_post_excerpt(&mut self, post_id: i64) -> Option<String> {
        post_column(self, post_id, "post_excerpt")
    }

    fn host_post_content(&mut self, post_id: i64) -> Option<String> {
        post_column(self, post_id, "post_content")
    }

    fn host_theme_json_dirs(&mut self) -> Vec<std::path::PathBuf> {
        let Some(root) = login::INSTALL_ROOT.get() else {
            return Vec::new();
        };
        let stylesheet = match wprs_options::get(self, "stylesheet", None) {
            Ok(wprs_php::Value::String(s)) => String::from_utf8_lossy(&s).into_owned(),
            _ => return Vec::new(),
        };
        if stylesheet.is_empty()
            || stylesheet.contains("..")
            || stylesheet.contains('/')
            || stylesheet.contains('\\')
        {
            return Vec::new();
        }
        let direct = root.join("wp-content/themes").join(&stylesheet);
        let theme_root = if direct.is_dir() {
            direct
        } else {
            let assets = root.join("assets/wp-content/themes").join(&stylesheet);
            if assets.is_dir() { assets } else { direct }
        };
        vec![theme_root.join("wprs-cf-json"), theme_root.join("acf-json")]
    }
}

fn post_column(ctx: &mut Ctx, post_id: i64, column: &str) -> Option<String> {
    if post_id <= 0 {
        return None;
    }
    let row = wprs_query::cache::get_post(ctx, post_id).ok()??;
    let bytes = wprs_query::wp_query::post_field(&row, column)?;
    let text = String::from_utf8_lossy(bytes).trim().to_owned();
    if text.is_empty() { None } else { Some(text) }
}

/// Extract active plugin files from `active_sitewide_plugins` (in multisite)
/// plus the current blog's `active_plugins` option.
fn active_plugin_files(ctx: &mut Ctx) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    if ctx.is_multisite {
        let value = wprs_options::site::get(
            ctx,
            "active_sitewide_plugins",
            wprs_php::Value::Array(wprs_php::PhpArray::new()),
        )
        .map_err(|e| e.to_string())?;
        let wprs_php::Value::Array(sitewide) = value else {
            return Err("active_sitewide_plugins is not an array".into());
        };
        for (key, _) in sitewide.iter() {
            let file = match key {
                wprs_php::Key::String(file) => std::str::from_utf8(file)
                    .map(str::to_owned)
                    .map_err(|e| e.to_string())?,
                _ => return Err("active_sitewide_plugins contains a non-string key".into()),
            };
            if !files.contains(&file) {
                files.push(file);
            }
        }
    }
    let value = wprs_options::get(ctx, "active_plugins", None).map_err(|e| e.to_string())?;
    let wprs_php::Value::Array(active) = value else {
        return Err("active_plugins is not an array".into());
    };
    for (_, value) in active.iter() {
        let file = match value {
            wprs_php::Value::String(file) => std::str::from_utf8(file)
                .map(str::to_owned)
                .map_err(|e| e.to_string())?,
            _ => return Err("active_plugins contains a non-string entry".into()),
        };
        if !files.contains(&file) {
            files.push(file);
        }
    }
    Ok(files)
}

/// Boot the site from its configuration file: an installed database, or
/// setup mode (wp-admin/install.php) for an empty one. Any other unmarked
/// database is refused (SPEC §5.1). Must run inside the Tokio runtime.
fn start(
    config_path: &std::path::Path,
    asset_root: &std::path::Path,
    workers: u16,
) -> Result<Arc<Boot>, Box<dyn std::error::Error + Send + Sync>> {
    let boot = boot(config_path, asset_root, workers)?;
    // Verify multisite global tables exist before serving when multisite is enabled
    // on an already-installed database (matching WordPress ms-settings.php).
    if boot.multisite.enabled && boot.setup.is_none() {
        let mut conn = boot.database.connection()?;
        if !boot.database.has_multisite_tables(&mut conn)? {
            return Err(
                "Multisite is enabled in wprs.toml, but multisite network tables are missing; \
                 run `wprs install --multisite` or `wprs wp core multisite-convert` first"
                    .into(),
            );
        }
    }
    // DISABLE_WP_CRON turns off the in-process scheduler, as it turns
    // off spawn_cron(); wp-cron.php still answers. In setup mode it
    // starts once install.php has installed the site.
    if !boot.disable_wp_cron && boot.setup.is_none() {
        cron::spawn_scheduler(Arc::clone(&boot));
    }
    Ok(boot)
}

impl Boot {
    /// Present when the site database is empty and setup mode is active.
    pub fn is_setup(&self) -> bool {
        self.setup.is_some()
    }
}

/// [`start`] without the in-process cron scheduler (`wprs wp`).
pub fn boot(
    config_path: &std::path::Path,
    asset_root: &std::path::Path,
    workers: u16,
) -> Result<Arc<Boot>, Box<dyn std::error::Error + Send + Sync>> {
    let config = config::Config::read(config_path)?;
    for name in &config.themes.installed {
        if !classic_themes()
            .iter()
            .any(|theme| theme.stylesheet() == name)
        {
            return Err(format!(
                "[themes] installed names {name:?}, which is not a compiled classic theme"
            )
            .into());
        }
    }
    let _ = admin::INSTALLED_CLASSIC_THEMES.set(config.themes.installed.clone());
    let disable_cron = config
        .constant("DISABLE_WP_CRON")
        .is_some_and(config::Constant::to_bool);
    let (database, setup) = match wprs_db::Database::connect(&config.database) {
        Ok(database) => (database, None),
        Err(error) => match wprs_db::Database::open_empty(&config.database)? {
            Some(database) => {
                tracing::info!("Empty database: serving wp-admin/install.php");
                let defined = |name: &str| config.constant(name).is_some();
                let setup = install::Setup {
                    database: config.database.clone(),
                    force_ssl_admin: matches!(
                        config.wordpress.get("FORCE_SSL_ADMIN"),
                        Some(config::Constant::Bool(true))
                    ),
                    do_not_upgrade_global_tables: defined("DO_NOT_UPGRADE_GLOBAL_TABLES"),
                    site_url_constant: defined("WP_SITEURL") || defined("WP_HOME"),
                    installed: Default::default(),
                    cron: !disable_cron,
                    runtime: tokio::runtime::Handle::current(),
                };
                (database, Some(setup))
            }
            None => return Err(error.into()),
        },
    };
    let mut hooks = wprs_hooks::Registry::default();
    wprs_options::register_autoload_filter(&mut hooks);
    wprs_formatting::kses::register_defaults(&mut hooks);
    wprs_blocks::render::register_defaults(&mut hooks);
    wprs_feeds::content::register_defaults(&mut hooks);
    wprs_theme::classic::post_template::register_defaults(&mut hooks);
    wprs_auth::capabilities::register_defaults(&mut hooks, database.prefix());
    // user_register's wp_maybe_update_user_counts (registration).
    wprs_model::user::register_defaults(&mut hooks);
    let secrets = Arc::new(config.secrets());
    let unported_login_constant = LOGIN_CONSTANTS
        .iter()
        .copied()
        .find(|name| config.constant(name).is_some());
    let shared_cache: Option<Arc<dyn wprs_cache::PersistentCache>> = if config.cache.shared {
        let cache = Arc::new(wprs_cache::SharedObjectCache::new(
            wprs_cache::SharedCacheConfig {
                max_entries: config.cache.max_entries,
                ttl_secs: config.cache.ttl_secs,
            },
        ));
        Some(cache)
    } else {
        None
    };
    let page_cache: Option<Arc<wprs_cache::PageCache>> = if config.cache.page_cache {
        let shared_epochs = shared_cache.as_ref().and_then(|c| c.page_epochs_arc());
        Some(Arc::new(wprs_cache::PageCache::with_epochs(
            wprs_cache::PageCacheConfig {
                max_entries: config.cache.page_cache_max_entries,
                ttl_secs: config.cache.page_cache_ttl_secs,
            },
            shared_epochs,
        )))
    } else {
        None
    };
    let database = if shared_cache.is_some() || page_cache.is_some() {
        let observer_cache = shared_cache.clone();
        let observer_page = page_cache.clone();
        database.with_write_observer(Arc::new(move |sql| {
            if let Some(shared) = &observer_cache {
                shared.invalidate_sql(sql);
            } else if let Some(pc) = &observer_page {
                pc.invalidate_sql(sql);
            }
        }))
    } else {
        database
    };
    let asset_revalidation = if shared_cache.is_some() || page_cache.is_some() {
        std::time::Duration::from_secs(2)
    } else {
        std::time::Duration::ZERO
    };
    let storage = Arc::new(wprs_media::storage::UploadStorage::new(
        config.storage.clone(),
    )?);
    let boot = Arc::new(Boot {
        mail: Arc::new(config.mail.clone()),
        multisite: config.multisite_config(),
        asset_root: asset_root.to_path_buf(),
        asset_cache: Arc::new(
            assets::AssetCache::with_revalidation(asset_root, asset_revalidation)
                .with_storage(Arc::clone(&storage)),
        ),
        storage,
        js_bundles: Arc::new(js_bundle::JsBundleCache::new()),
        secrets,
        unported_login_constant,
        unported_write_constant: WRITE_CONSTANTS
            .iter()
            .copied()
            .find(|name| config.constant(name).is_some()),
        disable_wp_cron: disable_cron,
        wp_constants: Arc::new(config.wordpress.clone()),
        block_external_http: config
            .constant("WP_HTTP_BLOCK_EXTERNAL")
            .is_some_and(config::Constant::to_bool),
        database: Arc::new(database),
        shared_cache,
        page_cache,
        server_limits: config.server.clone(),
        hooks: Arc::new(hooks),
        plugins: compiled_plugins(),
        shared_state: wprs_sdk::SharedStateMap::new(),
        entities: Arc::new(wprs_formatting::entities::EntityTables::default()),
        workers: rayon::ThreadPoolBuilder::new()
            .num_threads(usize::from(workers))
            .thread_name(|i| format!("wprs-request-{i}"))
            .build()?,
        setup,
    });
    Ok(boot)
}

async fn shutdown() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "Failed to listen for SIGINT");
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::error!(%error, "Failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => tracing::info!("Received SIGINT, shutting down gracefully"),
        () = terminate => tracing::info!("Received SIGTERM, shutting down gracefully"),
    }
}

/// vars.php's browser detection, reduced to `$is_IE`. Chrome Frame agents
/// (whose result depends on a filter and adds a header) give None.
fn is_ie(user_agent: Option<&[u8]>) -> Option<bool> {
    let Some(ua) = user_agent else {
        return Some(false);
    };
    let has = |s: &[u8]| ua.windows(s.len()).any(|w| w == s);
    let has_i = |s: &[u8]| ua.windows(s.len()).any(|w| w.eq_ignore_ascii_case(s));
    Some(
        if has(b"Lynx") || has(b"Edg") || has(b"Opera") || has(b"OPR/") {
            false
        } else if has_i(b"chrome") {
            if has_i(b"chromeframe") {
                return None;
            }
            false
        } else if has_i(b"safari") {
            false
        } else if (has(b"MSIE") || has(b"Trident")) && has(b"Win") {
            true
        } else {
            has(b"MSIE") && has(b"Mac")
        },
    )
}

/// Peer socket address extracted from [`CappedListener`] for `ConnectInfo`.
#[derive(Clone, Copy, Debug)]
struct PeerAddr(SocketAddr);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, CappedListener>>
    for PeerAddr
{
    fn connect_info(target: axum::serve::IncomingStream<'_, CappedListener>) -> Self {
        Self(*target.remote_addr())
    }
}

/// TCP stream wrapper holding a connection-cap permit until the socket closes.
struct CappedStream {
    inner: tokio::net::TcpStream,
    _permit: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl tokio::io::AsyncRead for CappedStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for CappedStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Listener wrapper that caps concurrent accepted TCP connections.
struct CappedListener {
    inner: tokio::net::TcpListener,
    permits: Option<Arc<tokio::sync::Semaphore>>,
}

impl axum::serve::Listener for CappedListener {
    type Io = CappedStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let permit = match self.permits {
                Some(ref sem) => match Arc::clone(sem).acquire_owned().await {
                    Ok(p) => Some(p),
                    Err(_) => {
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        continue;
                    }
                },
                None => None,
            };
            match self.inner.accept().await {
                Ok((stream, addr)) => {
                    let _ = stream.set_nodelay(true);
                    return (
                        CappedStream {
                            inner: stream,
                            _permit: permit,
                        },
                        addr,
                    );
                }
                Err(err) => {
                    drop(permit);
                    tracing::warn!(%err, "TCP accept error");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// `wprs serve`: boot the site (or setup-config.php without a configuration
/// file) and answer HTTP on `listen` until shutdown.
async fn serve(
    config: &std::path::Path,
    listen: SocketAddr,
    workers: u16,
    root: &std::path::Path,
    pid_file: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let asset_root = root.canonicalize()?;
    let _ = login::INSTALL_ROOT.set(asset_root.clone());
    // Without a configuration file, setup-config.php writes one and
    // the site boots from it (SPEC §4.5).
    let front = Arc::new(Front {
        boot: std::sync::RwLock::new(None),
        boot_fast: std::sync::OnceLock::new(),
        setup_config: (!config.exists()).then(|| setup_config::SetupConfig {
            config_path: config.to_path_buf(),
            asset_root: asset_root.clone(),
            workers,
            runtime: tokio::runtime::Handle::current(),
            failed: std::sync::Mutex::new(None),
        }),
        started_at: std::time::Instant::now(),
    });
    let max_connections = if front.setup_config.is_some() {
        tracing::info!("No configuration file: serving wp-admin/setup-config.php");
        config::ServerConfig::default().max_connections
    } else {
        let boot = start(config, &asset_root, workers)
            .map_err(|error| -> Box<dyn std::error::Error> { error })?;
        let cap = boot.server_limits.max_connections;
        let _ = front.boot_fast.set(Arc::clone(&boot));
        *front.boot.write().expect("front lock") = Some(boot);
        cap
    };
    let app = Router::new()
        .route("/__wprs/health", get(health_endpoint))
        .fallback(front_entry)
        .layer(DefaultBodyLimit::max(8 * 1024 * 1024))
        .with_state(front);
    let tcp_listener = tokio::net::TcpListener::bind(listen).await?;
    let listener = CappedListener {
        inner: tcp_listener,
        permits: (max_connections > 0)
            .then(|| Arc::new(tokio::sync::Semaphore::new(max_connections))),
    };
    let _pid_guard = match pid_file {
        Some(path) => Some(ops::PidFileGuard::create(path)?),
        None => None,
    };
    tracing::info!(%listen, workers, max_connections, "HTTP front end listening");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<PeerAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await?;
    Ok(())
}

/// Entry point invoked by the thin `wprs` binary after registering compiled-in
/// plugins and classic themes.
pub async fn run_cli(extensions: RuntimeExtensions) -> Result<(), Box<dyn std::error::Error>> {
    let _ = RUNTIME_EXTENSIONS.set(extensions);
    run().await
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    // WP-CLI output is compared byte for byte: no log lines on stdout.
    if let Command::Wp { args } = args.command {
        let Some(cli_main) = RUNTIME_EXTENSIONS.get().and_then(|ext| ext.cli_main) else {
            eprintln!(
                "wprs: WP-CLI (`wprs wp`) was not compiled into this binary (rebuild with `--features cli`)"
            );
            std::process::exit(1);
        };
        std::process::exit(cli_main(args));
    }
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "wprs=info".into()),
        )
        .init();
    match args.command {
        Command::Wp { .. } => unreachable!("handled before logging starts"),
        Command::Serve {
            config,
            listen,
            workers,
            root,
            pid_file,
        } => serve(&config, listen, workers, &root, pid_file.as_deref()).await?,
        Command::InstallSchema { config } => tooling::install_schema(&config)?,
        Command::Install {
            config,
            url,
            title,
            admin_user,
            admin_email,
            admin_password_stdin,
            private,
            multisite,
            subdomains,
            network_title,
        } => tooling::install(
            &config,
            &url,
            &title,
            &admin_user,
            &admin_email,
            admin_password_stdin,
            private,
            multisite,
            subdomains,
            network_title.as_deref(),
        )?,
        Command::Import {
            config,
            file,
            user,
            authors,
            import_attachment_metadata,
            fetch_attachments,
            debug,
        } => tooling::import_wxr(
            &config,
            &file,
            user,
            &authors,
            import_attachment_metadata,
            fetch_attachments,
            debug,
        )?,
        Command::New { kind } => match kind {
            NewCommand::Plugin { name, root } => {
                tooling::new_extension(tooling::ExtensionKind::Plugin, &name, &root)?
            }
            NewCommand::Theme { name, root } => {
                tooling::new_extension(tooling::ExtensionKind::Theme, &name, &root)?
            }
        },
        Command::Doctor { config, root } => tooling::doctor(&config, &root)?,
        Command::Build { release } => tooling::build_site(release)?,
        Command::Bench {
            config,
            root,
            url,
            paths,
            requests,
            concurrency,
            warmup,
            runs,
            workers,
            host,
            json,
        } => ops::bench(ops::BenchOptions {
            config,
            root,
            url,
            paths,
            requests,
            concurrency,
            warmup,
            runs,
            workers,
            host,
            json,
        })?,
        Command::Restart {
            pid_file,
            binary,
            config,
            root,
            listen,
            workers,
            timeout_secs,
            dry_run,
        } => ops::restart(ops::RestartOptions {
            pid_file,
            binary,
            config,
            root,
            listen,
            workers,
            timeout_secs,
            dry_run,
        })?,
    }
    Ok(())
}

impl wprs_model::RowContext for Ctx {
    fn insert_row(
        &mut self,
        table: &str,
        fields: &[(&str, wprs_model::Field)],
    ) -> Result<u64, wprs_model::ModelError> {
        let id = self
            .database
            .insert_row(&mut self.connection, table, fields)
            .map_err(|_| wprs_model::ModelError::Database)?;
        wprs_query::cache::invalidate_table_write(&mut self.cache, table);
        Ok(id)
    }
    fn update_rows(
        &mut self,
        table: &str,
        set: &[(&str, wprs_model::Field)],
        conditions: &[(&str, wprs_model::Field)],
    ) -> Result<u64, wprs_model::ModelError> {
        let count = self
            .database
            .update_rows(&mut self.connection, table, set, conditions)
            .map_err(|_| wprs_model::ModelError::Database)?;
        wprs_query::cache::invalidate_table_write(&mut self.cache, table);
        Ok(count)
    }
    fn delete_rows(
        &mut self,
        table: &str,
        conditions: &[(&str, wprs_model::Field)],
    ) -> Result<u64, wprs_model::ModelError> {
        let count = self
            .database
            .delete_rows(&mut self.connection, table, conditions)
            .map_err(|_| wprs_model::ModelError::Database)?;
        wprs_query::cache::invalidate_table_write(&mut self.cache, table);
        Ok(count)
    }
    fn select_column(
        &mut self,
        table: &str,
        column: &str,
        conditions: &[(&str, wprs_model::Field)],
        order_by: &str,
    ) -> Result<Vec<Vec<u8>>, wprs_model::ModelError> {
        self.database
            .select_column(&mut self.connection, table, column, conditions, order_by)
            .map_err(|_| wprs_model::ModelError::Database)
    }
    fn deferred_error(&mut self) -> &mut Option<wprs_model::ModelError> {
        &mut self.deferred
    }
}
/// PHP json_encode shape for development comparisons: list arrays become JSON
/// arrays, other arrays objects; byte strings are decoded lossily as UTF-8.
pub fn php_json(value: &wprs_php::Value) -> serde_json::Value {
    use wprs_php::{Key, Value};
    match value {
        Value::Null => serde_json::Value::Null,
        Value::Bool(b) => (*b).into(),
        Value::Int(n) => (*n).into(),
        Value::Float(n) => {
            serde_json::Number::from_f64(*n).map_or(serde_json::Value::Null, Into::into)
        }
        Value::String(s) => String::from_utf8_lossy(s).into_owned().into(),
        Value::Array(list) => {
            let is_list = list
                .iter()
                .enumerate()
                .all(|(i, (k, _))| *k == Key::Int(i as i64));
            if is_list {
                list.iter().map(|(_, v)| php_json(v)).collect()
            } else {
                serde_json::Value::Object(
                    list.iter()
                        .map(|(k, v)| {
                            let k = match k {
                                Key::Int(n) => n.to_string(),
                                Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                            };
                            (k, php_json(v))
                        })
                        .collect(),
                )
            }
        }
        Value::Object { properties, .. } => php_json(&Value::Array(properties.clone())),
    }
}

fn option_text(ctx: &mut Ctx, name: &str) -> Vec<u8> {
    match wprs_options::get(ctx, name, None) {
        Ok(wprs_php::Value::String(s)) => s,
        _ => Vec::new(),
    }
}
impl wprs_blocks::render::RenderContext for Ctx {
    fn wp_unique_id(&mut self, prefix: &[u8]) -> Result<Vec<u8>, wprs_blocks::render::RenderError> {
        Ok(wprs_theme::wp_unique_id(self, prefix))
    }
    fn image_lightbox(
        &mut self,
        block: &wprs_blocks::Block,
        content: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_blocks::render::RenderError> {
        let context = wprs_blocks::render::RenderContext::render_state(self)
            .context
            .clone();
        wprs_theme::lightbox::render(self, block, content, &context)
            .map(Some)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }

    fn process_interactivity(
        &mut self,
        block: &wprs_blocks::Block,
        content: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_blocks::render::RenderError> {
        wprs_theme::process_interactivity(self, block, content)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }
    fn render_states_support(
        &mut self,
        block: &wprs_php::Value,
        content: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_blocks::render::RenderError> {
        wprs_theme::layout::states(self, block, content)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }
    fn render_block_visibility(
        &mut self,
        viewport: &wprs_php::Value,
        content: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_blocks::render::RenderError> {
        wprs_theme::block_visibility::render(self, viewport, content)
            .map(Some)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }
    fn navigation_container_classes(
        &mut self,
        block: &wprs_php::Value,
        content: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_blocks::render::RenderError> {
        wprs_theme::layout::navigation_container(self, block, content)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }
    fn global_duotone_enabled(
        &mut self,
        block_name: &[u8],
    ) -> Result<Option<bool>, wprs_blocks::render::RenderError> {
        wprs_theme::global_styles::has_global_duotone(self, &String::from_utf8_lossy(block_name))
            .map(Some)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }

    fn render_duotone_support(
        &mut self,
        block: &wprs_php::Value,
        content: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_blocks::render::RenderError> {
        wprs_theme::duotone::render(self, block, content)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }

    fn render_layout_support(
        &mut self,
        block: &wprs_php::Value,
        content: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_blocks::render::RenderError> {
        wprs_theme::layout::render(self, block, content)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }

    fn block_style_variation(
        &mut self,
        block: wprs_php::Value,
    ) -> Result<wprs_php::Value, wprs_blocks::render::RenderError> {
        wprs_theme::variations::apply(self, block)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }

    fn theme_has_theme_json(&mut self) -> bool {
        wprs_theme::classic::loaded(self).is_none()
    }
    fn render_typography_support(
        &mut self,
        block: &wprs_php::Value,
        content: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_blocks::render::RenderError> {
        wprs_theme::supports::render_typography(self, block, content)
            .map(Some)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }

    fn render_background_support(
        &mut self,
        block: &wprs_php::Value,
        content: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_blocks::render::RenderError> {
        wprs_theme::supports::render_background(self, block, content)
            .map(Some)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }

    fn render_position_support(
        &mut self,
        block: &wprs_php::Value,
        content: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_blocks::render::RenderError> {
        wprs_theme::supports::render_position(self, block, content)
            .map(Some)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }

    fn elements_support_styles(
        &mut self,
        block: wprs_php::Value,
    ) -> Result<wprs_php::Value, wprs_blocks::render::RenderError> {
        wprs_theme::elements::support_styles(self, block)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }

    fn custom_css_support_styles(
        &mut self,
        block: wprs_php::Value,
    ) -> Result<wprs_php::Value, wprs_blocks::render::RenderError> {
        wprs_theme::custom_css::support_styles(self, block)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }

    fn block_level_preset_styles(
        &mut self,
        block: &wprs_php::Value,
        class_name: &[u8],
    ) -> Result<(), wprs_blocks::render::RenderError> {
        wprs_theme::block_settings::preset_styles(self, block, &String::from_utf8_lossy(class_name))
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }

    fn render_dynamic_block(
        &mut self,
        block: &wprs_blocks::Block,
        content: &[u8],
    ) -> Result<Option<Vec<u8>>, wprs_blocks::render::RenderError> {
        // WP_Block::render restores global $post after a render_callback.
        let global_post = wprs_feeds::FeedContext::feed_state(self).post.clone();
        let rendered = wprs_theme::blocks::render(self, block, content)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()));
        wprs_feeds::FeedContext::feed_state(self).post = global_post;
        rendered
    }

    fn plugin_block_bindings_source(
        &mut self,
        name: &[u8],
    ) -> Result<bool, wprs_blocks::render::RenderError> {
        if self.plugin_extensions.block_binding_sources.is_empty() {
            return Ok(false);
        }
        let Ok(name) = std::str::from_utf8(name) else {
            return Ok(false);
        };
        Ok(self
            .plugin_extensions
            .find_block_binding_source(name)
            .is_some())
    }

    fn plugin_block_bindings_value(
        &mut self,
        name: &[u8],
        args: &wprs_php::PhpArray,
        context: &wprs_php::PhpArray,
        attribute: &str,
    ) -> Result<Option<wprs_php::Value>, wprs_blocks::render::RenderError> {
        let Ok(name) = std::str::from_utf8(name) else {
            return Ok(None);
        };
        let Some(source) = self.plugin_extensions.find_block_binding_source(name) else {
            return Ok(None);
        };
        Ok((source.get_value)(self, args, context, attribute))
    }

    fn theme_block_bindings_source(
        &mut self,
        name: &[u8],
    ) -> Result<bool, wprs_blocks::render::RenderError> {
        // Of the bundled themes, only Twenty Twenty-Five's functions.php
        // registers a source (twentytwentyfive_register_block_bindings).
        let (stylesheet, _) = wprs_theme::bundled::current(self)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))?;
        Ok(stylesheet == "twentytwentyfive" && name == b"twentytwentyfive/format")
    }
    fn theme_block_bindings_value(
        &mut self,
        name: &[u8],
        _args: &wprs_php::PhpArray,
        _attribute: &str,
    ) -> Result<Option<wprs_php::Value>, wprs_blocks::render::RenderError> {
        if name != b"twentytwentyfive/format" {
            return Err(wprs_blocks::render::RenderError::Unsupported(format!(
                "block bindings: {} values",
                String::from_utf8_lossy(name)
            )));
        }
        // twentytwentyfive_format_binding: get_post_format() of the global
        // post; the name of any format but 'standard', else nothing (null).
        if self.feed.post.is_none() {
            return Ok(None);
        }
        let format = wprs_theme::classic::post::get_post_format(self)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))?;
        Ok(match format {
            Some(slug) if !slug.is_empty() && slug != b"standard" => Some(wprs_php::Value::String(
                wprs_query::wp_query::get_post_format_string(&slug)
                    .as_bytes()
                    .to_vec(),
            )),
            _ => None,
        })
    }
    fn post_data_value(
        &mut self,
        post_id: &wprs_php::Value,
        field: &[u8],
    ) -> Result<Option<wprs_php::Value>, wprs_blocks::render::RenderError> {
        wprs_theme::blocks::post_data_value_of(self, post_id, field)
            .map(|value| value.map(wprs_php::Value::String))
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }
    fn post_meta_value(
        &mut self,
        post_id: &wprs_php::Value,
        meta_key: &[u8],
    ) -> Result<Option<wprs_php::Value>, wprs_blocks::render::RenderError> {
        wprs_theme::blocks::post_meta_value_of(self, post_id, meta_key)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }
    fn term_data_value(
        &mut self,
        term_id: &wprs_php::Value,
        taxonomy: &wprs_php::Value,
        field: &[u8],
    ) -> Result<Option<wprs_php::Value>, wprs_blocks::render::RenderError> {
        wprs_theme::blocks::term_data_value_of(self, term_id, taxonomy, field)
            .map(|value| value.map(wprs_php::Value::String))
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }
    fn kses_post(&mut self, data: &[u8]) -> Result<Vec<u8>, wprs_blocks::render::RenderError> {
        wprs_theme::classic::general::wp_kses_post(self, data)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(error.to_string()))
    }
    fn set_html_attribute(
        &mut self,
        processor: &mut wprs_html::tag_processor::TagProcessor,
        name: &[u8],
        value: wprs_html::tag_processor::AttributeValue,
    ) -> Result<bool, wprs_blocks::render::RenderError> {
        wprs_formatting::html_api::set_attribute(self, processor, name, value)
            .map_err(|error| wprs_blocks::render::RenderError::Unsupported(format!("{error:?}")))
    }
    fn render_state(&mut self) -> &mut wprs_blocks::render::RenderState {
        &mut self.render
    }
    fn current_post(&self) -> Option<(i64, Vec<u8>)> {
        self.feed.post.as_ref().map(|post| {
            (
                wprs_query::wp_query::post_id(post),
                wprs_query::wp_query::post_field(post, "post_type")
                    .unwrap_or_default()
                    .to_vec(),
            )
        })
    }
}
impl wprs_rest::RestContext for Ctx {
    fn set_current_user(&mut self, user_id: u64) {
        self.current_user = user_id;
    }
    fn http_origin(&self) -> Option<Vec<u8>> {
        self.http_origin.clone()
    }
    fn method_override(&self) -> Option<Vec<u8>> {
        self.method_override.clone()
    }
    fn request_method(&self) -> &str {
        &self.method
    }
    fn cookie(&self, name: &[u8]) -> Option<&[u8]> {
        self.cookies
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_slice())
    }
    fn cookie_names(&self) -> Vec<&[u8]> {
        self.cookies.iter().map(|(n, _)| n.as_slice()).collect()
    }
    fn wp_nonce_header(&self) -> Option<&[u8]> {
        self.wp_nonce.as_deref()
    }
    fn has_authorization(&self) -> bool {
        self.authorization
    }
    fn is_ssl(&self) -> bool {
        self.request_headers
            .iter()
            .find(|(n, _)| n == "x-forwarded-proto")
            .is_some_and(|(_, v)| v.eq_ignore_ascii_case(b"https"))
    }
    fn request_body(&self) -> (&[u8], Option<&[u8]>) {
        (&self.rest_body.0, self.rest_body.1.as_deref())
    }
    fn remote_addr(&self) -> Option<Vec<u8>> {
        self.request_ip.clone().map(String::into_bytes)
    }
    fn request_header(&self, name: &str) -> Option<Vec<u8>> {
        self.request_headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    }
    fn uploads_basedir(&self) -> Option<std::path::PathBuf> {
        login::INSTALL_ROOT
            .get()
            .map(|root| root.join("wp-content").join("uploads"))
    }
    fn on_upload_written(&self, abs_path: &std::path::Path, data: &[u8]) {
        if !self.storage.is_remote() {
            return;
        }
        let Some(base) = self.uploads_basedir() else {
            return;
        };
        let Ok(rel) = abs_path.strip_prefix(&base) else {
            return;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let ext = abs_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let content_type = wprs_media::mime::allowed_mime_types(true)
            .into_iter()
            .find_map(|(exts, mime)| {
                exts.split('|')
                    .any(|e| e.eq_ignore_ascii_case(&ext))
                    .then_some(mime)
            })
            .unwrap_or("application/octet-stream");
        if let Err(err) = self.storage.put(&rel_str, data, content_type) {
            tracing::warn!(%err, key = %rel_str, "failed to mirror upload to remote storage");
        }
    }
    fn on_upload_deleted(&self, abs_path: &std::path::Path) {
        if !self.storage.is_remote() {
            return;
        }
        let Some(base) = self.uploads_basedir() else {
            return;
        };
        let Ok(rel) = abs_path.strip_prefix(&base) else {
            return;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if let Err(err) = self.storage.delete(&rel_str) {
            tracing::warn!(%err, key = %rel_str, "failed to delete upload from remote storage");
        }
    }
    fn block_rest_user_enum(&self) -> bool {
        self.plugin_extensions
            .security_policy
            .as_ref()
            .is_some_and(|p| p.block_rest_user_enum)
    }
    fn disable_application_passwords(&self) -> bool {
        self.plugin_extensions
            .security_policy
            .as_ref()
            .is_some_and(|p| p.disable_app_passwords)
    }
    fn auth_check_lockout(&self, username: &str, kind: &str) -> Option<u64> {
        let sec = self.plugin_extensions.security_policy.as_ref()?;
        if !sec.rate_limit_enabled {
            return None;
        }
        let gate = self.plugin_extensions.security_gate.as_ref()?;
        let ip = self.request_ip.as_deref().unwrap_or("unknown");
        let remaining_mins = gate.check_lockout(ip)?;
        gate.record_block(
            ip,
            username,
            kind,
            &format!("rejected (locked out, {remaining_mins}m remaining)"),
        );
        Some(remaining_mins)
    }
    fn auth_record_failure(&self, username: &str, kind: &str) {
        if let Some(ref sec) = self.plugin_extensions.security_policy
            && sec.rate_limit_enabled
            && let Some(ref gate) = self.plugin_extensions.security_gate
        {
            let ip = self.request_ip.as_deref().unwrap_or("unknown");
            let _ = gate.record_failure(
                ip,
                username,
                kind,
                sec.max_login_attempts,
                sec.attempt_window_mins,
                sec.lockout_duration_mins,
            );
        }
    }
    fn auth_clear_failures(&self) {
        if let Some(ref sec) = self.plugin_extensions.security_policy
            && sec.rate_limit_enabled
            && let Some(ref gate) = self.plugin_extensions.security_gate
        {
            let ip = self.request_ip.as_deref().unwrap_or("unknown");
            gate.clear_failures(ip);
        }
    }
    fn unported_write_constant(&self) -> Option<&'static str> {
        self.unported_write_constant
    }
    fn site_health_test(&mut self, check: &str) -> Result<serde_json::Value, String> {
        admin::site_health_test(self, check)
    }
    fn site_health_sizes(
        &mut self,
    ) -> Result<Result<serde_json::Value, serde_json::Value>, String> {
        admin::site_health_sizes(self)
    }
    fn site_health_scheduled_check(&mut self, run: bool) -> Result<(), String> {
        admin::site_health_scheduled_check(self, run)
    }
    fn generic_ping(&mut self) -> Result<(), String> {
        comment_pings::generic_ping(self, 0).map(|_| ())
    }
    fn available_languages(&mut self) -> Result<Vec<Vec<u8>>, String> {
        login::get_available_languages(self)
    }
    fn has_compiled_plugins(&self) -> bool {
        !self.installed_plugins().is_empty()
    }
    fn plugin_rest_post_fields(
        &mut self,
        post_id: i64,
        post_type: &str,
    ) -> Result<Vec<(String, wprs_php::Value)>, wprs_rest::RestError> {
        if self.plugin_extensions.rest_post_fields.is_empty() {
            return Ok(Vec::new());
        }
        let regs = self.plugin_extensions.rest_post_fields_for(post_type);
        let mut out = Vec::new();
        for reg in regs {
            if let Some(value) = (reg.get_callback)(self, post_id, post_type) {
                out.push((reg.field_name, value));
            }
        }
        Ok(out)
    }
    fn plugin_rest_update_post_fields(
        &mut self,
        post_id: i64,
        post_type: &str,
        args: &wprs_php::PhpArray,
    ) -> Result<(), wprs_rest::RestError> {
        if !self.plugin_extensions.rest_post_fields.is_empty() {
            let regs = self.plugin_extensions.rest_post_fields_for(post_type);
            for reg in regs {
                let Some(update) = reg.update_callback else {
                    continue;
                };
                if let Some(val) = args
                    .get(&wprs_php::Key::from_bytes(
                        reg.field_name.as_bytes().to_vec(),
                    ))
                    .cloned()
                {
                    update(self, post_id, post_type, &val)
                        .map_err(wprs_rest::RestError::Unsupported)?;
                }
            }
        }
        if !self.plugin_extensions.meta_boxes.is_empty() {
            let boxes = self.plugin_extensions.meta_boxes_for(post_type);
            for mb in boxes {
                if let Some(save) = mb.save_post {
                    save(self, post_id, args);
                }
            }
        }
        Ok(())
    }
    fn insert_rest_comment(
        &mut self,
        comment: &wprs_rest::NewRestComment,
    ) -> Result<wprs_rest::CommentInsert, String> {
        comment_post::insert_rest_comment(self, comment)
    }
    fn update_rest_comment(
        &mut self,
        update: &wprs_rest::RestCommentUpdate,
    ) -> Result<bool, String> {
        comment_post::update_rest_comment(self, update)
    }
    fn comment_status_notify_check(
        &mut self,
        comment_id: i64,
        status: &[u8],
        approving: bool,
    ) -> Result<(), String> {
        if approving {
            self.comment_status_notify = true;
        }
        if !self.comment_status_notify {
            return Ok(());
        }
        comment_notify::status_check(self, comment_id, status)
    }
    fn comment_status_set(&mut self, comment_id: i64) -> Result<(), String> {
        if !self.comment_status_notify {
            return Ok(());
        }
        comment_notify::new_comment_notify_postauthor(self, comment_id)
    }
    fn rest_insert_comment(&mut self, comment_id: i64, creating: bool) -> Result<(), String> {
        comment_notify::rest_insert_comment(self, comment_id, creating)
    }
}

/// wp-admin/admin-ajax.php: requests with auth cookies (src/admin), logged-out
/// POST requests (src/admin/ajax.rs), and anonymous GET requests whose action
/// has no wp_ajax_nopriv_ handler: wp_die( '0', 400 ) through
/// _ajax_wp_die_handler.
fn admin_ajax(ctx: &mut Ctx, query: &str) -> Result<Option<wprs_feeds::Response>, String> {
    // A logged-in request dispatches wp_ajax_{action} after admin_init.
    if ctx.cookies.iter().any(|(name, _)| {
        name.starts_with(b"wordpress_logged_in_")
            || name.starts_with(b"wordpress_sec_")
            || name.starts_with(b"wordpress_")
    }) {
        return admin::ajax(ctx, query).map(Some);
    }
    // Logged-out POST requests: wp_ajax_nopriv_heartbeat (src/admin/ajax.rs).
    if ctx.method == "POST" {
        return admin::ajax_logged_out_post(ctx, query).map(Some);
    }
    if ctx.method != "GET" {
        return Ok(None);
    }
    let Some(get) = wprs_php::functions::parse_str(query.as_bytes()) else {
        return Ok(None);
    };
    let action = get
        .get(&wprs_php::Key::from_bytes(b"action".to_vec()))
        .cloned();
    let charset = match wprs_options::get(ctx, "blog_charset", None).map_err(|e| e.to_string())? {
        wprs_php::Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
        _ => String::new(),
    };
    let empty = match &action {
        None => true,
        Some(wprs_php::Value::String(s)) => s.is_empty() || s == b"0",
        Some(wprs_php::Value::Array(_)) => true,
        Some(value) => !value.to_bool(),
    };
    if !empty {
        // Core registers these no-privilege handlers before dispatching.
        if let Some(wprs_php::Value::String(s)) = &action {
            if s == b"heartbeat" {
                return Err("admin-ajax.php no-privilege core actions".into());
            }
            if s == b"generate-password" {
                if ctx.hooks.has("admin_init", None, None).to_bool() {
                    return Err("admin_init callbacks for admin-ajax.php".into());
                }
                if ctx
                    .hooks
                    .has("wp_ajax_nopriv_generate-password", None, None)
                    .to_bool()
                {
                    return Err("wp_ajax_nopriv_generate-password callbacks".into());
                }
                return Ok(Some(admin::utility_ajax::generate_password_ajax(ctx)?));
            }
        }
        if ctx.hooks.has("admin_init", None, None).to_bool() {
            return Err("admin_init callbacks for admin-ajax.php".into());
        }
    }
    Ok(Some(wprs_feeds::Response {
        status: 400,
        headers: vec![
            (
                "Content-Type".into(),
                format!("text/html; charset={charset}"),
            ),
            ("X-Robots-Tag".into(), "noindex".into()),
            ("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()),
            (
                "Cache-Control".into(),
                "no-cache, must-revalidate, max-age=0, no-store, private".into(),
            ),
        ],
        body: b"0".to_vec(),
    }))
}

/// A PHP entry point outside wp-admin and index.php that answers by its own
/// file name: the request path, whether only GET reaches it (other methods
/// fall through to the routes below), and its handler with the query string.
struct EntryPoint {
    path: &'static str,
    get_only: bool,
    serve: fn(&mut Ctx, &str) -> Result<Option<wprs_feeds::Response>, String>,
}

/// Root entry points dispatch() answers before admin::serve and index.php.
const ENTRY_POINTS: &[EntryPoint] = &[
    EntryPoint {
        path: "/wp-admin/admin-ajax.php",
        get_only: false,
        serve: admin_ajax,
    },
    EntryPoint {
        path: "/xmlrpc.php",
        get_only: false,
        serve: dispatch_xmlrpc,
    },
    EntryPoint {
        path: "/wp-login.php",
        get_only: false,
        serve: login::serve,
    },
    EntryPoint {
        path: "/wp-comments-post.php",
        get_only: false,
        serve: |ctx, _| comment_post::serve(ctx),
    },
    EntryPoint {
        path: "/wp-cron.php",
        get_only: false,
        serve: cron::serve,
    },
    // wp-config.php and wp-load.php only bootstrap WordPress (wp-settings.php,
    // init) and print nothing; PHP's default_mimetype and default_charset
    // give the only header.
    EntryPoint {
        path: "/wp-config.php",
        get_only: true,
        serve: bootstrap_only,
    },
    EntryPoint {
        path: "/wp-load.php",
        get_only: true,
        serve: bootstrap_only,
    },
    EntryPoint {
        path: "/wp-links-opml.php",
        get_only: false,
        serve: |ctx, _| opml::serve(ctx),
    },
    EntryPoint {
        path: "/wp-signup.php",
        get_only: false,
        serve: wp_signup::serve_signup,
    },
    EntryPoint {
        path: "/wp-activate.php",
        get_only: false,
        serve: wp_signup::serve_activate,
    },
];

fn dispatch_xmlrpc(ctx: &mut Ctx, query: &str) -> Result<Option<wprs_feeds::Response>, String> {
    if let Some(xmlrpc_serve) = RUNTIME_EXTENSIONS.get().and_then(|ext| ext.xmlrpc_serve) {
        xmlrpc_serve(ctx, query)
    } else {
        Ok(Some(wprs_feeds::Response {
            status: 405,
            headers: vec![("Content-Type".into(), "text/plain; charset=UTF-8".into())],
            body: b"XML-RPC services are disabled in this build.\n".to_vec(),
        }))
    }
}

fn bootstrap_only(_: &mut Ctx, _: &str) -> Result<Option<wprs_feeds::Response>, String> {
    Ok(Some(wprs_feeds::Response {
        status: 200,
        headers: vec![("Content-Type".into(), "text/html; charset=UTF-8".into())],
        body: Vec::new(),
    }))
}

fn dispatch(
    ctx: &mut Ctx,
    path: &str,
    query: &str,
) -> Result<Option<wprs_feeds::Response>, String> {
    // check_theme_switched() on init (priority 99) of every WordPress load.
    admin::check_theme_switched(ctx)?;
    if let Some(policy) = ctx.plugin_extensions.security_policy.clone() {
        if policy.disable_xmlrpc && path == "/xmlrpc.php" {
            let ip = ctx.request_ip.as_deref().unwrap_or("unknown");
            if let Some(ref gate) = ctx.plugin_extensions.security_gate {
                gate.record_block(ip, "", "xmlrpc", "blocked /xmlrpc.php (403)");
            }
            return Ok(Some(wprs_feeds::Response {
                status: 403,
                headers: vec![
                    ("Content-Type".into(), "text/plain; charset=UTF-8".into()),
                    (
                        "Cache-Control".into(),
                        "no-cache, must-revalidate, max-age=0, no-store, private".into(),
                    ),
                ],
                body: b"XML-RPC services are disabled on this site.".to_vec(),
            }));
        }
        if let Some(ref slug) = policy.custom_login_slug {
            let trimmed = path.trim_end_matches('/');
            let logged_in = ctx
                .cookies
                .iter()
                .any(|(n, _)| n.starts_with(b"wordpress_logged_in_"));
            let is_hidden_login = matches!(trimmed, "/wp-login.php" | "/login" | "/login.php")
                || (!logged_in && matches!(trimmed, "/admin" | "/dashboard" | "/wp-admin"));
            if is_hidden_login {
                let ip = ctx.request_ip.as_deref().unwrap_or("unknown");
                if let Some(ref gate) = ctx.plugin_extensions.security_gate {
                    gate.record_block(ip, "", "hidden-login", &format!("blocked {trimmed} (404)"));
                }
                return Ok(Some(wprs_feeds::Response {
                    status: 404,
                    headers: vec![
                        ("Content-Type".into(), "text/html; charset=UTF-8".into()),
                        (
                            "Cache-Control".into(),
                            "no-cache, must-revalidate, max-age=0, no-store, private".into(),
                        ),
                    ],
                    body: b"<!doctype html><html><head><title>404 Not Found</title></head><body><h1>404 Not Found</h1></body></html>".to_vec(),
                }));
            }
            if trimmed.strip_prefix('/') == Some(slug.as_str()) {
                return login::serve(ctx, query);
            }
        }
    }
    if let Some(entry) = ENTRY_POINTS
        .iter()
        .find(|entry| entry.path == path && (!entry.get_only || ctx.method == "GET"))
    {
        return (entry.serve)(ctx, query);
    }
    if let Some(response) = admin::serve(ctx, path, query)? {
        return Ok(Some(response));
    }
    front::serve(ctx, path, query)
}

#[cfg(test)]
mod tests {
    use super::{ENTRY_POINTS, client_ip};

    #[test]
    fn client_ip_reads_forwarding_headers_only_behind_a_proxy() {
        let headers = |pairs: &[(&'static str, &'static str)]| {
            let mut map = axum::http::HeaderMap::new();
            for (name, value) in pairs {
                map.insert(*name, value.parse().unwrap());
            }
            map
        };
        let ip = |s: &str| Some(s.parse::<std::net::IpAddr>().unwrap());
        let spoofed = headers(&[
            ("cf-connecting-ip", "9.9.9.9"),
            ("x-real-ip", "203.0.113.7"),
            ("x-forwarded-for", "9.9.9.9, 203.0.113.7"),
        ]);
        // A client connected directly cannot name its own address.
        assert_eq!(
            client_ip(&spoofed, ip("198.51.100.4"), None).as_deref(),
            Some("198.51.100.4")
        );
        // Behind a local proxy with no header configured: the previous order.
        assert_eq!(
            client_ip(&spoofed, ip("127.0.0.1"), None).as_deref(),
            Some("9.9.9.9")
        );
        assert_eq!(
            client_ip(&headers(&[]), ip("10.0.0.2"), None).as_deref(),
            Some("10.0.0.2")
        );
        // With the proxy's header configured, only that header counts, and for
        // a list the entry the proxy appended.
        assert_eq!(
            client_ip(&spoofed, ip("127.0.0.1"), Some("X-Real-IP")).as_deref(),
            Some("203.0.113.7")
        );
        assert_eq!(
            client_ip(&spoofed, ip("127.0.0.1"), Some("x-forwarded-for")).as_deref(),
            Some("203.0.113.7")
        );
        assert_eq!(
            client_ip(
                &headers(&[("cf-connecting-ip", "9.9.9.9")]),
                ip("127.0.0.1"),
                Some("x-real-ip")
            )
            .as_deref(),
            Some("127.0.0.1")
        );
    }

    #[test]
    fn cap_constants_read_from_wp_constants() {
        let mut map = std::collections::BTreeMap::new();
        assert_eq!(
            crate::ctx::auth::cap_constants_from_map(&map),
            wprs_auth::capabilities::CapConstants::default()
        );

        map.insert("WP_DEBUG".into(), crate::config::Constant::Bool(true));
        map.insert(
            "DISALLOW_FILE_EDIT".into(),
            crate::config::Constant::Bool(true),
        );
        map.insert(
            "DISALLOW_FILE_MODS".into(),
            crate::config::Constant::Bool(true),
        );
        map.insert(
            "ALLOW_UNFILTERED_UPLOADS".into(),
            crate::config::Constant::Bool(true),
        );
        map.insert(
            "DISALLOW_UNFILTERED_HTML".into(),
            crate::config::Constant::Bool(true),
        );
        let caps = crate::ctx::auth::cap_constants_from_map(&map);
        assert!(caps.wp_debug);
        assert!(caps.disallow_file_edit);
        assert!(caps.disallow_file_mods);
        assert!(caps.allow_unfiltered_uploads);
        assert!(caps.disallow_unfiltered_html);
    }

    #[test]
    fn server_config_defaults_include_connection_cap() {
        let cfg = crate::config::ServerConfig::default();
        assert_eq!(cfg.max_connections, 1024);
    }

    /// dispatch() takes the first entry whose path matches, so a second entry
    /// for the same path would never answer.
    #[test]
    fn entry_point_paths_are_unique() {
        let mut paths: Vec<&str> = ENTRY_POINTS.iter().map(|e| e.path).collect();
        let count = paths.len();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(paths.len(), count, "duplicate path in ENTRY_POINTS");
        assert!(ENTRY_POINTS.iter().all(|e| e.path.starts_with('/')));
    }

    #[test]
    fn not_implemented_prefers_html_only_for_browser_accept() {
        use super::{accept_prefers_html, not_implemented_response};
        assert!(accept_prefers_html(
            b"text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
        ));
        assert!(accept_prefers_html(b"text/html"));
        assert!(accept_prefers_html(b"text/html, application/json;q=0.5"));
        assert!(!accept_prefers_html(b"application/json"));
        assert!(!accept_prefers_html(b"application/json, text/plain, */*"));
        assert!(!accept_prefers_html(b"*/*"));
        assert!(!accept_prefers_html(b"application/json, text/html;q=0.5"));
        assert!(!accept_prefers_html(b"text/html;q=0"));

        let json_resp = not_implemented_response(false, "dispatch_entry_point", Some("reason"));
        assert_eq!(json_resp.status(), axum::http::StatusCode::NOT_IMPLEMENTED);
        assert_eq!(
            json_resp.headers().get(axum::http::header::CONTENT_TYPE),
            Some(&axum::http::HeaderValue::from_static("application/json"))
        );

        let html_resp = not_implemented_response(
            true,
            "dispatch_entry_point",
            Some("custom <script> feature"),
        );
        assert_eq!(html_resp.status(), axum::http::StatusCode::NOT_IMPLEMENTED);
        assert_eq!(
            html_resp.headers().get(axum::http::header::CONTENT_TYPE),
            Some(&axum::http::HeaderValue::from_static(
                "text/html; charset=UTF-8"
            ))
        );
    }

    #[test]
    fn multisite_super_admin_caps_and_grant_revoke() {
        use std::collections::HashMap;
        use wprs_auth::capabilities::{
            CapConstants, CapError, CapPost, CapState, CapTerm, CapabilityContext, MetaKind,
            grant_super_admin_for, is_super_admin, revoke_super_admin_for, user_can,
        };
        use wprs_cache::ObjectCache;
        use wprs_hooks::{HookContext, Hooks};
        use wprs_options::{Flags, OptionError, OptionsContext, OptionsWriteContext, Rows};
        use wprs_php::{Key, PhpArray, Value};

        struct MockCapCtx {
            hooks: Hooks<Self>,
            cache: ObjectCache,
            roles: wprs_auth::roles::RoleState,
            caps: CapState,
            utf8: Option<bool>,
            protocols: wprs_formatting::protocols::ProtocolState,
            kses: wprs_formatting::kses::KsesState<OptionError>,
            entities: wprs_formatting::entities::EntityTables,
            current_user: u64,
            users: HashMap<u64, Vec<u8>>,
            sitemeta: HashMap<(i64, Vec<u8>), Vec<u8>>,
        }

        impl HookContext for MockCapCtx {
            fn hooks(&mut self) -> &mut Hooks<Self> {
                &mut self.hooks
            }
        }
        impl wprs_formatting::protocols::ProtocolContext for MockCapCtx {
            fn protocol_state(&mut self) -> &mut wprs_formatting::protocols::ProtocolState {
                &mut self.protocols
            }
        }
        impl wprs_formatting::url::UrlContext for MockCapCtx {
            fn url_entity_tables(&self) -> &wprs_formatting::entities::EntityTables {
                &self.entities
            }
        }
        impl wprs_formatting::escaping::EscapeContext for MockCapCtx {
            fn entity_tables(&self) -> &wprs_formatting::entities::EntityTables {
                &self.entities
            }
        }
        impl wprs_formatting::utf8::Utf8Context for MockCapCtx {
            type Error = OptionError;
            fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
                &mut self.utf8
            }
            fn blog_charset(&mut self) -> Result<Value, Self::Error> {
                Ok(Value::String(b"UTF-8".to_vec()))
            }
        }
        impl wprs_formatting::kses::KsesContext for MockCapCtx {
            fn kses_state(&mut self) -> &mut wprs_formatting::kses::KsesState<Self::Error> {
                &mut self.kses
            }
        }
        impl wprs_formatting::OptionSanitizeContext for MockCapCtx {}
        impl OptionsContext for MockCapCtx {
            fn cache(&mut self) -> &mut ObjectCache {
                &mut self.cache
            }
            fn option_flags(&self) -> Flags {
                Flags {
                    multisite: true,
                    ..Default::default()
                }
            }
            fn option_rows(&mut self, _: Option<&[Vec<u8>]>) -> Result<Rows, OptionError> {
                Ok(Vec::new())
            }
            fn option_rows_named(&mut self, _: &[Vec<u8>]) -> Result<Rows, OptionError> {
                Ok(Vec::new())
            }
            fn option_value(&mut self, _: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
                Ok(None)
            }
            fn network_option_value(
                &mut self,
                nid: i64,
                name: &[u8],
            ) -> Result<Option<Vec<u8>>, OptionError> {
                Ok(self.sitemeta.get(&(nid, name.to_vec())).cloned())
            }
        }
        impl OptionsWriteContext for MockCapCtx {
            fn autoload_candidates(
                &mut self,
                _: &[Vec<u8>],
                _: &[Vec<u8>],
            ) -> Result<Vec<Vec<u8>>, OptionError> {
                Ok(Vec::new())
            }
            fn set_autoload_rows(&mut self, _: &[Vec<u8>], _: &[u8]) -> Result<bool, OptionError> {
                Ok(false)
            }
            fn update_option_row(
                &mut self,
                _: &[u8],
                _: &[u8],
                _: Option<&[u8]>,
            ) -> Result<bool, OptionError> {
                Ok(false)
            }
            fn insert_option_row(
                &mut self,
                _: &[u8],
                _: &[u8],
                _: &[u8],
            ) -> Result<bool, OptionError> {
                Ok(false)
            }
            fn option_autoload(&mut self, _: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
                Ok(None)
            }
            fn delete_option_row(&mut self, _: &[u8]) -> Result<bool, OptionError> {
                Ok(false)
            }
            fn insert_network_option_row(
                &mut self,
                nid: i64,
                name: &[u8],
                value: &[u8],
            ) -> Result<bool, OptionError> {
                self.sitemeta.insert((nid, name.to_vec()), value.to_vec());
                Ok(true)
            }
            fn update_network_option_row(
                &mut self,
                nid: i64,
                name: &[u8],
                value: &[u8],
            ) -> Result<bool, OptionError> {
                self.sitemeta.insert((nid, name.to_vec()), value.to_vec());
                Ok(true)
            }
            fn delete_network_option_row(
                &mut self,
                nid: i64,
                name: &[u8],
            ) -> Result<bool, OptionError> {
                Ok(self.sitemeta.remove(&(nid, name.to_vec())).is_some())
            }
        }
        impl wprs_auth::roles::RoleContext for MockCapCtx {
            fn role_state(&mut self) -> &mut wprs_auth::roles::RoleState {
                &mut self.roles
            }
            fn role_key(&self) -> String {
                "wp_user_roles".into()
            }
        }
        impl CapabilityContext for MockCapCtx {
            fn cap_state(&mut self) -> &mut CapState {
                &mut self.caps
            }
            fn cap_constants(&self) -> CapConstants {
                CapConstants::default()
            }
            fn current_user_id(&self) -> u64 {
                self.current_user
            }
            fn cap_key(&self) -> String {
                "wp_capabilities".into()
            }
            fn cap_post(&mut self, _: u64) -> Result<Option<CapPost>, CapError> {
                Ok(None)
            }
            fn cap_comment_post_id(&mut self, _: i64) -> Result<Option<Vec<u8>>, CapError> {
                Ok(None)
            }
            fn cap_term_rows(&mut self, _: i64) -> Result<Vec<CapTerm>, CapError> {
                Ok(Vec::new())
            }
            fn cap_user_exists(&mut self, id: u64) -> Result<bool, CapError> {
                Ok(self.users.contains_key(&id))
            }
            fn cap_meta(
                &mut self,
                _: MetaKind,
                _: u64,
                _: &[u8],
            ) -> Result<Option<Value>, CapError> {
                Ok(None)
            }
            fn is_multisite(&self) -> bool {
                true
            }
            fn cap_user_login(&mut self, id: u64) -> Result<Option<Vec<u8>>, CapError> {
                Ok(self.users.get(&id).cloned())
            }
        }

        let mut cache = ObjectCache::new(true, 1);
        cache.add_global_groups(&[b"site-options".to_vec()]);
        let mut users = HashMap::new();
        users.insert(1, b"netadmin".to_vec());
        users.insert(2, b"regular".to_vec());
        let mut sitemeta = HashMap::new();
        let mut admins = PhpArray::new();
        admins.insert(Key::Int(0), Value::String(b"netadmin".to_vec()));
        sitemeta.insert(
            (1, b"site_admins".to_vec()),
            wprs_php::encode_stored(&Value::Array(admins)).unwrap(),
        );
        let mut ctx = MockCapCtx {
            hooks: Hooks::default(),
            cache,
            roles: Default::default(),
            caps: Default::default(),
            utf8: Some(true),
            protocols: Default::default(),
            kses: Default::default(),
            entities: Default::default(),
            current_user: 1,
            users,
            sitemeta,
        };

        assert!(is_super_admin(&mut ctx, 0).unwrap());
        assert!(is_super_admin(&mut ctx, 1).unwrap());
        assert!(!is_super_admin(&mut ctx, 2).unwrap());
        for cap in [
            b"manage_network".as_slice(),
            b"manage_sites",
            b"create_sites",
            b"delete_sites",
            b"manage_network_users",
            b"manage_network_themes",
            b"manage_network_plugins",
            b"manage_network_options",
            b"upgrade_network",
        ] {
            assert!(user_can(&mut ctx, 1, cap, &[]).unwrap());
            assert!(!user_can(&mut ctx, 2, cap, &[]).unwrap());
        }
        assert!(!user_can(&mut ctx, 1, b"do_not_allow", &[]).unwrap());
        assert!(grant_super_admin_for(&mut ctx, 2).unwrap());
        assert!(is_super_admin(&mut ctx, 2).unwrap());
        assert!(user_can(&mut ctx, 2, b"manage_network", &[]).unwrap());
        assert!(revoke_super_admin_for(&mut ctx, 2).unwrap());
        assert!(!is_super_admin(&mut ctx, 2).unwrap());
        assert!(!user_can(&mut ctx, 2, b"manage_network", &[]).unwrap());
    }
}
