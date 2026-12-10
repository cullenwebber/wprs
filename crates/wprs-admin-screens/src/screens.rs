#[allow(unused_imports)]
use wprs_runtime::admin::{
    INSTALLED_CLASSIC_THEMES, Result, ajax, apply_request_filter, block_editor_settings,
    comments_list, content_subdir, cron, customize, dashboard, edit, edit_form_blocks,
    iframe_assets, list_table, media, media_ajax, media_enqueue, menu, multisite_ops, options,
    page, permalink, profile, require_unhooked, routes, screens, site_health, terms, text,
    theme_dir, theme_switch, themes, unsupported, wprs_update,
};

#[path = "../../wprs-admin/src/screens/about.rs"]
pub(crate) mod about;
#[path = "../../wprs-admin/src/screens/authorize_application.rs"]
pub(crate) mod authorize_application;
#[path = "../../wprs-admin/src/screens/includes/ajax_actions/comments.rs"]
pub(crate) mod comment_ajax;
#[path = "../../wprs-admin/src/screens/customize_ajax.rs"]
pub(crate) mod customize_ajax;
#[path = "../../wprs-admin/src/screens/export.rs"]
pub(crate) mod export;
#[path = "../../wprs-admin/src/screens/includes/image_edit.rs"]
pub(crate) mod image_edit;
#[path = "../../wprs-admin/src/screens/import.rs"]
pub(crate) mod importers;
#[path = "../../wprs-admin/src/screens/media_list.rs"]
pub(crate) mod media_list;
#[path = "../../wprs-admin/src/screens/media_upload.rs"]
pub(crate) mod media_upload;
#[path = "../../wprs-admin/src/screens/multisite_entries.rs"]
pub(crate) mod multisite_entries;
#[path = "../../wprs-admin/src/screens/nav_menus.rs"]
pub(crate) mod nav_menus;
#[path = "../../wprs-admin/src/screens/network_admin.rs"]
pub(crate) mod network_admin;
#[path = "../../wprs-admin/src/screens/plugin_install.rs"]
pub(crate) mod plugin_install;
#[path = "../../wprs-admin/src/screens/plugins.rs"]
pub(crate) mod plugins;
#[path = "../../wprs-admin/src/screens/privacy.rs"]
pub(crate) mod privacy;
#[path = "../../wprs-admin/src/screens/site_editor.rs"]
pub(crate) mod site_editor;
#[path = "../../wprs-admin/src/screens/theme_editor.rs"]
pub(crate) mod theme_editor;
#[path = "../../wprs-admin/src/screens/theme_install.rs"]
pub(crate) mod theme_install;
#[path = "../../wprs-admin/src/screens/update.rs"]
pub(crate) mod update;
#[path = "../../wprs-admin/src/screens/update_core.rs"]
pub(crate) mod update_core;
#[path = "../../wprs-admin/src/screens/includes/ajax_actions/updates.rs"]
pub(crate) mod updates_ajax;
#[path = "../../wprs-admin/src/screens/upload.rs"]
pub(crate) mod upload;
#[path = "../../wprs-admin/src/screens/includes/ajax_actions/widgets_menus.rs"]
pub(crate) mod widgets_menus_ajax;
#[path = "../../wprs-admin/src/screens/wxr_import.rs"]
pub(crate) mod wxr_import;

use crate::{Ctx, login};
use wprs_feeds::Response;
use wprs_runtime::admin::routes::Screen;

/// Screens previously dispatched inline in `screens.rs` and `misc.rs`.
pub(crate) const EXTRA_ENTRY_SCREENS: &[Screen] = &[
    Screen::get("upload.php", |ctx, _, query| upload_screen(ctx, query)),
    Screen::get_post("nav-menus.php", nav_menus_screen),
    Screen::get_post("options-privacy.php", |ctx, _, query| {
        privacy_screen(ctx, query)
    }),
    Screen::get_post("my-sites.php", |ctx, _, query| my_sites(ctx, query)),
    Screen::get_post("network.php", |ctx, _, query| network(ctx, query)),
];

/// wp-admin/upload.php (the Media Library).
fn upload_screen(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let request = upload::Request::parse(query)?;
    let mut admin = match screens::bootstrap(ctx, "upload.php", "attachment")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let mode = match upload::prepare(ctx, &mut admin, &request)? {
        Ok(mode) => mode,
        Err(message) => return screens::die(ctx, &admin, &message, None, 500),
    };
    match &mode {
        upload::Mode::Redirect(location) => {
            let headers = page::response_headers(ctx, &admin)?;
            return login::redirect(ctx, headers, location.clone().into_bytes(), 302);
        }
        upload::Mode::Ays => return options::nonce_ays(ctx, &admin, None),
        upload::Mode::Die(message) => return screens::die(ctx, &admin, message, None, 500),
        _ => {}
    }
    let menu_html = menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    let content = match &mode {
        upload::Mode::Grid(message) => {
            upload::render(ctx, &mut admin, &request, message.as_deref())?
        }
        upload::Mode::List(table, message) => {
            media_list::render(ctx, &mut admin, table, message.as_deref())?
        }
        _ => unreachable!(),
    };
    body.extend(content.into_bytes());
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// wp-admin/nav-menus.php: permission + theme-support check, then menu UI.
fn nav_menus_screen(ctx: &mut Ctx, pagenow: &'static str, query: &str) -> Result<Response> {
    let mut admin = match screens::bootstrap(ctx, pagenow, "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let (menus, widgets) = match wprs_theme::bundled::current(ctx).map_err(|e| e.to_string())? {
        (_, Some(theme)) => {
            let supports =
                |feature: &str| wprs_theme::theme_info::theme_support(theme, feature).is_some();
            (supports("menus"), supports("widgets"))
        }
        (_, None) => {
            let mut supports = |feature: &str| -> Result<bool> {
                wprs_theme::classic::supports::current_theme_supports(ctx, feature, &[])
                    .map_err(|e| e.to_string())
            };
            (supports("menus")?, supports("widgets")?)
        }
    };
    if !menus && !widgets {
        return screens::die(
            ctx,
            &admin,
            "Your theme does not support navigation menus or widgets.",
            None,
            500,
        );
    }
    if !admin.can(ctx, "edit_theme_options")? {
        return screens::die(
            ctx,
            &admin,
            "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to edit theme options on this site.</p>",
            None,
            403,
        );
    }
    nav_menus::serve(ctx, admin, query, menus)
}

/// wp-admin/options-privacy.php: its action, then the settings tab.
fn privacy_screen(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let mut admin = match screens::bootstrap(ctx, "options-privacy.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let guide = match privacy::prepare(ctx, &mut admin, query)? {
        Ok(guide) => guide,
        Err(response) => return Ok(response),
    };
    let menu_html = menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    body.extend(privacy::render(ctx, guide)?.into_bytes());
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// my-sites.php: full My Sites screen on multisite; wp_die() on single-site.
fn my_sites(ctx: &mut Ctx, query: &str) -> Result<Response> {
    if ctx.is_multisite {
        return network_admin::serve_my_sites(ctx, query);
    }
    let admin = match screens::bootstrap(ctx, "my-sites.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    screens::die(ctx, &admin, "Multisite support is not enabled.", None, 500)
}

/// network.php: Network Setup when multisite or WP_ALLOW_MULTISITE is enabled;
/// otherwise single-site admin.php bootstrap + WP_ALLOW_MULTISITE wp_die().
fn network(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let allow_ms = ctx
        .wp_constants
        .get("WP_ALLOW_MULTISITE")
        .is_some_and(crate::config::Constant::to_bool);
    if ctx.is_multisite || allow_ms {
        return network_admin::serve_network_setup_entry(ctx, query);
    }
    let mut admin = match screens::bootstrap(ctx, "network.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if !admin.can(ctx, "setup_network")? {
        return screens::die(
            ctx,
            &admin,
            "Sorry, you are not allowed to manage options for this site.",
            None,
            500,
        );
    }
    screens::die(
        ctx,
        &admin,
        "You must define the <code>WP_ALLOW_MULTISITE</code> constant as true in your <code>wp-config.php</code> file to allow creation of a Network.",
        None,
        500,
    )
}
