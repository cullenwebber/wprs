#![forbid(unsafe_code)]
//! Administration and installation. The fresh single-site installer is
//! available; the admin HTTP entry points remain unfinished.
// The server binary compiles the screens/ modules through its #[path] declaration.
pub mod admin_extras;
pub mod ajax_misc_api;
pub mod class_ftp;
pub mod class_ftp_transports;
pub mod comments_users_list_tables;
pub mod community_credits;
pub mod dashboard_api;
pub mod deprecated;
pub mod entity_actions;
pub mod entity_fields;
pub mod icons;
mod icons_data;
pub mod install;
pub mod menu;
pub mod meta_boxes;
pub mod misc;
pub mod ms_admin;
pub mod ms_list_tables;
pub mod noop;
pub mod plugin;
pub mod plugin_install;
pub mod plugin_install_list_table;
pub mod plugins_list_table;
pub mod post_admin;
pub mod screen_health_hooks;
pub mod template;
pub mod theme;
pub mod update;
pub mod update_core;
pub mod upgrade;
pub mod upgrade_helpers;
pub mod upgrade_historical;
pub mod upgrade_legacy;
pub mod upgrade_schema_extra;
pub mod user;
pub mod wp_automatic_updater;
pub mod wp_debug_data;
pub mod wp_importer;
pub mod wp_internal_pointers;
pub mod wp_site_health_auto_updates;
pub mod wp_upgrader;
