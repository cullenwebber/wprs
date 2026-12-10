#![forbid(unsafe_code)]
#![allow(dead_code)]
//! Leaf `wp-admin` screens and `admin-ajax.php` handlers extracted from
//! `wprs-runtime` so they compile in parallel with `wprs-cli`, `wprs-xmlrpc`,
//! plugins, and themes.

pub use wprs_runtime::{Ctx, comment_post, config, dropin, login, wxr};

mod screens;

/// All `wp-admin` screen tables provided by `wprs-admin-screens`.
pub const SCREENS: &[&[wprs_runtime::admin::routes::Screen]] = &[
    screens::EXTRA_ENTRY_SCREENS,
    screens::about::SCREENS,
    screens::authorize_application::SCREENS,
    screens::export::SCREENS,
    screens::importers::SCREENS,
    screens::media_upload::SCREENS,
    screens::multisite_entries::SCREENS,
    screens::plugin_install::SCREENS,
    screens::plugins::SCREENS,
    screens::privacy::SCREENS,
    screens::site_editor::SCREENS,
    screens::theme_editor::SCREENS,
    screens::theme_install::SCREENS,
    screens::update::SCREENS,
    screens::update_core::SCREENS,
];

/// Dispatch authenticated `admin-ajax.php` actions owned by `wprs-admin-screens`.
pub fn serve_ajax(ctx: &mut Ctx, query: &str) -> Result<Option<wprs_runtime::Response>, String> {
    if let Some(response) = screens::updates_ajax::serve(ctx, query)? {
        return Ok(Some(response));
    }
    if let Some(response) = screens::comment_ajax::serve(ctx, query)? {
        return Ok(Some(response));
    }
    if let Some(response) = screens::widgets_menus_ajax::serve(ctx, query)? {
        return Ok(Some(response));
    }
    if let Some(response) = screens::image_edit::serve(ctx, query)? {
        return Ok(Some(response));
    }
    if let Some(response) = screens::customize_ajax::serve(ctx, query)? {
        return Ok(Some(response));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_files_are_unique() {
        let mut files: Vec<&str> = SCREENS
            .iter()
            .flat_map(|t| t.iter())
            .map(|s| s.file)
            .collect();
        let count = files.len();
        files.sort_unstable();
        files.dedup();
        assert_eq!(files.len(), count);
    }
}
