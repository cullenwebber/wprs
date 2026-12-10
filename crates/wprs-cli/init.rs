//! Side effects of WordPress's `init` that every WP-CLI command triggers
//! while it loads WordPress.

use super::{Halt, unsupported};
use std::path::Path;
use wprs_php::{Key, PhpArray, Value};
use wprs_runtime::Ctx;

/// $wp_version from the pinned wp-includes/version.php.
const WP_VERSION: &[u8] = b"7.2";

/// The transient half of blocks/index.php::register_core_block_style_handles
/// (init, priority 9): re-glob the core block stylesheets and cache them in
/// `wp_core_block_css_files` when the cached list is missing or stale.
/// wprs never runs in development mode 'core', so the cache is always used.
pub(super) fn core_block_css_files(ctx: &mut Ctx, root: &Path) -> Result<(), Halt> {
    let name = "wp_core_block_css_files";
    let cached = wprs_options::transients::get(ctx, name)
        .map_err(|e| unsupported(format_args!("get_transient( '{name}' ) ({e})")))?;
    if let Value::Array(cached) = &cached {
        let version = cached.get(&Key::from_bytes(b"version".to_vec()));
        let files = cached.get(&Key::from_bytes(b"files".to_vec()));
        if version == Some(&Value::String(WP_VERSION.to_vec()))
            && files.is_some_and(|f| !matches!(f, Value::Null))
            && files.is_some_and(Value::to_bool)
        {
            return Ok(());
        }
    }
    // glob( BLOCKS_PATH . '**/**.css' ): `**` is `*`, one directory deep,
    // no dot files, sorted by byte order. In source checkouts where assets live
    // under `assets/wp-includes`, fall back there when `wp-includes/blocks` is
    // not present directly at `root`.
    let blocks = if root.join("wp-includes/blocks").is_dir() {
        root.join("wp-includes/blocks")
    } else {
        root.join("assets/wp-includes/blocks")
    };
    let mut files = Vec::new();
    if let Ok(dirs) = std::fs::read_dir(&blocks) {
        for dir in dirs.flatten() {
            let dir_name = dir.file_name();
            let Some(dir_name) = dir_name.to_str() else {
                continue;
            };
            if dir_name.starts_with('.') {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(dir.path()) else {
                continue;
            };
            for entry in entries.flatten() {
                let file = entry.file_name();
                let Some(file) = file.to_str() else { continue };
                if !file.starts_with('.') && file.ends_with(".css") {
                    files.push(format!("{dir_name}/{file}"));
                }
            }
        }
    }
    files.sort();
    let mut list = PhpArray::new();
    for (i, file) in files.into_iter().enumerate() {
        list.insert(Key::Int(i as i64), Value::String(file.into_bytes()));
    }
    let mut value = PhpArray::new();
    value.insert(
        Key::from_bytes(b"version".to_vec()),
        Value::String(WP_VERSION.to_vec()),
    );
    value.insert(Key::from_bytes(b"files".to_vec()), Value::Array(list));
    wprs_options::transients::set(ctx, name, Value::Array(value), &Value::Int(0))
        .map_err(|e| unsupported(format_args!("set_transient( '{name}' ) ({e})")))?;
    Ok(())
}

/// The cron events WordPress schedules while it loads, in load order:
/// WP_Recovery_Mode::initialize (wp-settings.php), then on `init`
/// wp_schedule_delete_old_privacy_export_files,
/// wp_schedule_personal_data_cleanup_requests and wp_schedule_update_checks,
/// then WP_Site_Health::maybe_create_scheduled_event. Each schedules its
/// event only when wp_next_scheduled() finds none.
pub(super) fn core_cron_events(ctx: &mut Ctx, installing: bool) -> Result<(), Halt> {
    use wprs_runtime::admin::cron;
    let events: [(&str, &str, i64); 7] = [
        ("recovery_mode_clean_expired_keys", "daily", 0),
        ("wp_privacy_delete_old_export_files", "hourly", 0),
        ("wp_privacy_personal_data_cleanup_requests", "daily", 0),
        ("wp_version_check", "twicedaily", 0),
        ("wp_update_plugins", "twicedaily", 0),
        ("wp_update_themes", "twicedaily", 0),
        ("wp_site_health_scheduled_check", "weekly", 86400),
    ];
    for (hook, recurrence, delay) in events {
        if installing && hook == "recovery_mode_clean_expired_keys" {
            continue;
        }
        let scheduled = cron::next_scheduled(ctx, hook).map_err(unsupported)?;
        if scheduled.is_none() {
            cron::schedule_event_at(ctx, delay, recurrence, hook).map_err(unsupported)?;
        }
    }
    Ok(())
}

/// WP_Upgrader::init() schedules weekly cleanup before attempting an upgrade.
pub(super) fn schedule_temp_backup_cleanup(ctx: &mut Ctx) -> Result<(), Halt> {
    use wprs_runtime::admin::cron;
    let hook = "wp_delete_temp_updater_backups";
    if cron::next_scheduled(ctx, hook)
        .map_err(super::theme::admin_error)?
        .is_none()
    {
        cron::schedule_event(ctx, "weekly", hook).map_err(super::theme::admin_error)?;
    }
    Ok(())
}

/// check_theme_switched() (init, priority 99): the `after_switch_theme`
/// callbacks once after `wp theme activate` switched themes. A classic
/// theme runs it from its own `init`, which WP-CLI loads but wprs's CLI
/// does not, so a pending switch under a classic theme is refused.
pub(super) fn check_theme_switched(ctx: &mut Ctx) -> Result<(), Halt> {
    let switched = wprs_options::get(ctx, "theme_switched", None)
        .map_err(|e| unsupported(format_args!("get_option( 'theme_switched' ) ({e})")))?;
    if !switched.to_bool() {
        return Ok(());
    }
    if wprs_theme::classic::active(ctx)
        .map_err(|e| unsupported(format_args!("the active theme ({e})")))?
        .is_some()
    {
        return Err(unsupported("check_theme_switched() under a classic theme"));
    }
    wprs_runtime::admin::theme_switch::check_theme_switched(ctx).map_err(unsupported)
}
