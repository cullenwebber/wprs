//! wp-admin/update.php. Installing, upgrading and uploading plugins and
//! themes needs code wprs cannot run or download (SPEC §2.3, §6.21); the
//! installs reachable from the admin fail at the plugins_api()/themes_api()
//! call, which is what WordPress shows with the directory unreachable.
use super::options::Request;
use super::page;
use super::routes::Screen;
use super::{Result, require_unhooked, unsupported};
use crate::Ctx;
use wprs_feeds::Response;
use wprs_php::{Key, Value};

const API_FAILED: &str = "An unexpected error occurred. Something may be wrong with WPRS or this server&#8217;s configuration. If you continue to have problems, please try the <a href=\"https://wprs.dev/\">support forums</a>.";

fn text(value: Option<Value>) -> Result<Vec<u8>> {
    match value {
        None => Ok(Vec::new()),
        Some(Value::String(s)) => Ok(super::options::unslash(&s)),
        Some(_) => unsupported("array update.php arguments"),
    }
}

/// The screens this module serves.
pub(crate) const SCREENS: &[Screen] = &[Screen::get_post("update.php", |ctx, _, query| {
    serve(ctx, query)
})];

/// wp_update_plugins() and wp_update_themes() on load-update.php and
/// load-update-core.php. The theme scan also refreshes expired theme roots.
pub(super) fn check_for_updates(ctx: &mut Ctx, timeout: i64) -> Result<()> {
    require_unhooked(ctx, "plugins_update_check_locales")?;
    super::themes::offline_update_check(ctx, "update_plugins", timeout, &[])?;
    require_unhooked(ctx, "themes_update_check_locales")?;
    let checked: Vec<(String, String)> = super::themes::installed(ctx)?
        .iter()
        .map(|theme| {
            (
                theme.stylesheet.to_string(),
                super::themes::file_header(theme, "Version"),
            )
        })
        .collect();
    super::themes::offline_update_check(ctx, "update_themes", timeout, &checked)
}

pub(crate) fn serve(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let request = Request::parse(ctx, query)?;
    let mut admin = match super::screens::bootstrap(ctx, "update.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    check_for_updates(ctx, 3600)?;
    let empty = |ctx: &mut Ctx, admin: &super::page::Admin| -> Result<Response> {
        let headers = page::response_headers(ctx, admin)?;
        Ok(Response {
            status: 200,
            headers,
            body: Vec::new(),
        })
    };
    if request
        .get
        .get(&Key::from_bytes(b"action".to_vec()))
        .is_none()
    {
        return empty(ctx, &admin);
    }
    // update.php uses the slashed request value in the dynamic action name.
    let action = request.request_slashed("action").unwrap_or_default();
    let action = String::from_utf8_lossy(&action);
    match action.as_ref() {
        "install-plugin" | "install-theme" => {
            let plugin = action == "install-plugin";
            let (cap, message) = if plugin {
                (
                    "install_plugins",
                    "Sorry, you are not allowed to install plugins on this site.",
                )
            } else {
                (
                    "install_themes",
                    "Sorry, you are not allowed to install themes on this site.",
                )
            };
            if ctx
                .wp_constants
                .get("DISALLOW_FILE_MODS")
                .is_some_and(crate::config::Constant::to_bool)
            {
                return super::screens::die(
                    ctx,
                    &admin,
                    "File modifications are disabled on this site (DISALLOW_FILE_MODS).",
                    None,
                    403,
                );
            }
            if !admin.can(ctx, cap)? {
                return super::screens::die(ctx, &admin, message, None, 500);
            }
            let slug = if plugin {
                String::from_utf8_lossy(text(request.request_value_slashed("plugin"))?.trim_ascii())
                    .into_owned()
            } else {
                // urldecode( $_REQUEST['theme'] ).
                let raw = text(request.request_value_slashed("theme"))?;
                String::from_utf8_lossy(&wprs_php::functions::urldecode(&raw)).into_owned()
            };
            let nonce_action = format!(
                "{}_{slug}",
                if plugin {
                    "install-plugin"
                } else {
                    "install-theme"
                }
            );
            if let Some(page) =
                super::terms::check_admin_referer(ctx, &admin, &request, &nonce_action, "_wpnonce")?
            {
                return Ok(page);
            }
            for hook in [
                "plugins_api_args",
                "plugins_api",
                "plugins_api_result",
                "themes_api_args",
                "themes_api",
                "themes_api_result",
                "pre_http_request",
            ] {
                require_unhooked(ctx, hook)?;
            }
            // wp_die( $api ): the blocked request's error.
            super::screens::die(ctx, &admin, API_FAILED, None, 500)
        }
        "upgrade-plugin" | "upgrade-theme" => {
            let plugin = action == "upgrade-plugin";
            let (cap, slug) = if plugin {
                (
                    "update_plugins",
                    String::from_utf8_lossy(
                        text(request.request_value_slashed("plugin"))?.trim_ascii(),
                    )
                    .into_owned(),
                )
            } else {
                let raw = text(request.request_value_slashed("theme"))?;
                (
                    "update_themes",
                    String::from_utf8_lossy(&wprs_php::functions::urldecode(&raw)).into_owned(),
                )
            };
            if ctx
                .wp_constants
                .get("DISALLOW_FILE_MODS")
                .is_some_and(crate::config::Constant::to_bool)
            {
                return super::screens::die(
                    ctx,
                    &admin,
                    "File modifications are disabled on this site (DISALLOW_FILE_MODS).",
                    None,
                    403,
                );
            }
            if !admin.can(ctx, cap)? {
                let message = if plugin {
                    "Sorry, you are not allowed to update plugins for this site."
                } else {
                    "Sorry, you are not allowed to update themes for this site."
                };
                return super::screens::die(ctx, &admin, message, None, 500);
            }
            let nonce_action = format!("{action}_{slug}");
            if let Some(page) =
                super::terms::check_admin_referer(ctx, &admin, &request, &nonce_action, "_wpnonce")?
            {
                return Ok(page);
            }
            // WP_Upgrader::init(): schedule_temp_backup_cleanup().
            if super::cron::next_scheduled(ctx, "wp_delete_temp_updater_backups")?.is_none() {
                super::cron::schedule_event_at(ctx, 0, "weekly", "wp_delete_temp_updater_backups")?;
            }
            // Plugin_Upgrader::upgrade() / Theme_Upgrader::upgrade(): no
            // stored offer for the item, so the skin reports up_to_date.
            let transient = if plugin {
                "update_plugins"
            } else {
                "update_themes"
            };
            let stored =
                wprs_options::site_transients::get(ctx, transient).map_err(|e| e.to_string())?;
            let offered = super::themes::stored_object(&stored).is_some_and(|(_, p)| {
                matches!(p.get(&Key::from_bytes(b"response".to_vec())), Some(Value::Array(r)) if r.get(&Key::from_bytes(slug.as_bytes().to_vec())).is_some())
            });
            if offered {
                return unsupported("update.php upgrades of items with a stored offer");
            }
            for hook in [
                "update_plugin_complete_actions",
                "update_theme_complete_actions",
                "upgrader_pre_download",
            ] {
                require_unhooked(ctx, hook)?;
            }
            let (title, kind, page_file, page_label) = if plugin {
                (
                    "Update Plugin",
                    "plugin",
                    "plugins.php",
                    "Go to Plugins page",
                )
            } else {
                ("Update Theme", "theme", "themes.php", "Go to Themes page")
            };
            admin.title = title.into();
            admin.parent_file = page_file.into();
            admin.submenu_file = Some(page_file.into());
            admin.enqueue_script("updates")?;
            super::themes::update_settings(ctx, &mut admin)?;
            let menu_html = super::menu::output(ctx, &mut admin)?;
            let mut body = page::header(ctx, &mut admin, &menu_html)?;
            let url = crate::login::admin_url(ctx, page_file, "admin")?;
            let link = page::esc_url(ctx, &url)?;
            body.extend(format!("<div class=\"wrap\"><h1>{title}</h1><p>The {kind} is at the latest version.</p>\n<p><a href=\"{link}\" target=\"_parent\">{page_label}</a></p>\n\n").into_bytes());
            body.extend(page::footer(ctx, &mut admin)?);
            let headers = page::response_headers(ctx, &admin)?;
            Ok(Response {
                status: 200,
                headers,
                body,
            })
        }
        "activate-plugin" => {
            if !admin.can(ctx, "update_plugins")? {
                return super::screens::die(
                    ctx,
                    &admin,
                    "Sorry, you are not allowed to update plugins for this site.",
                    None,
                    500,
                );
            }
            let slug = String::from_utf8_lossy(
                text(request.request_value_slashed("plugin"))?.trim_ascii(),
            )
            .into_owned();
            if let Some(page) = super::terms::check_admin_referer(
                ctx,
                &admin,
                &request,
                &format!("activate-plugin_{slug}"),
                "_wpnonce",
            )? {
                return Ok(page);
            }
            let has = |name: &str| {
                request
                    .get
                    .get(&Key::from_bytes(name.as_bytes().to_vec()))
                    .is_some()
            };
            if has("failure") || has("success") {
                // The failure frame includes the plugin file with display_errors
                // on. A file that is not there prints the two include()
                // warnings (update.php line 101); an installed plugin would run
                // its code, which wprs cannot do.
                let mut warnings = String::new();
                if has("failure") {
                    let root = crate::login::INSTALL_ROOT
                        .get()
                        .cloned()
                        .unwrap_or_default();
                    let safe = !slug.is_empty()
                        && !slug.starts_with('/')
                        && !slug.split('/').any(|part| part == ".." || part == ".")
                        && slug
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b));
                    if !safe {
                        return unsupported(
                            "the plugin reactivation failure frame for odd plugin names",
                        );
                    }
                    let file = root.join("wp-content/plugins").join(&slug);
                    if std::fs::symlink_metadata(&file).is_ok() {
                        return unsupported(
                            "the plugin reactivation failure frame of installed plugins",
                        );
                    }
                    let file = file.to_string_lossy().into_owned();
                    let script = root
                        .join("wp-admin/update.php")
                        .to_string_lossy()
                        .into_owned();
                    warnings = format!(
                        "<br />\n<b>Warning</b>:  include({file}): Failed to open stream: No such file or directory in <b>{script}</b> on line <b>101</b><br />\n<br />\n<b>Warning</b>:  include(): Failed opening '{file}' for inclusion (include_path='.:') in <b>{script}</b> on line <b>101</b><br />\n"
                    );
                }
                admin.drop_admin_bar(ctx);
                admin.enqueue_script("wp-a11y")?;
                let mut body = page::iframe_header(ctx, &mut admin, "Plugin Reactivation")?;
                if has("success") {
                    body.extend_from_slice(b"<p>Plugin reactivated successfully.</p>");
                }
                if has("failure") {
                    body.extend_from_slice(
                        b"<p>Plugin failed to reactivate due to a fatal error.</p>",
                    );
                    body.extend_from_slice(warnings.as_bytes());
                }
                body.extend(page::iframe_footer(ctx, &mut admin)?);
                let headers = page::response_headers(ctx, &admin)?;
                return Ok(Response {
                    status: 200,
                    headers,
                    body,
                });
            }
            // activate_plugin() of a plugin that is not installed fails
            // validate_plugin(); the success redirect follows either way.
            if super::page::option(ctx, "active_plugins")?.to_bool() {
                return unsupported("active plugins");
            }
            let token =
                String::from_utf8_lossy(&text(request.get_value_slashed("_wpnonce"))?).into_owned();
            let encoded =
                String::from_utf8_lossy(&wprs_formatting::query_arg::urlencode(slug.as_bytes()))
                    .into_owned();
            let location = crate::login::admin_url(
                ctx,
                &format!(
                    "update.php?action=activate-plugin&success=true&plugin={encoded}&_wpnonce={token}"
                ),
                "admin",
            )?;
            let headers = page::response_headers(ctx, &admin)?;
            crate::login::redirect(ctx, headers, location, 302)
        }
        "upload-plugin" | "upload-theme" => {
            let plugin = action == "upload-plugin";
            let (cap, nonce_action) = if plugin {
                ("upload_plugins", "plugin-upload")
            } else {
                ("upload_themes", "theme-upload")
            };
            if ctx
                .wp_constants
                .get("DISALLOW_FILE_MODS")
                .is_some_and(crate::config::Constant::to_bool)
            {
                return super::screens::die(
                    ctx,
                    &admin,
                    "File modifications are disabled on this site (DISALLOW_FILE_MODS).",
                    None,
                    403,
                );
            }
            if !admin.can(ctx, cap)? {
                let message = if plugin {
                    "Sorry, you are not allowed to install plugins on this site."
                } else {
                    "Sorry, you are not allowed to install themes on this site."
                };
                return super::screens::die(ctx, &admin, message, None, 500);
            }
            let content_type = ctx
                .rest_body
                .1
                .as_deref()
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            let is_multipart = content_type.starts_with("multipart/");
            if is_multipart {
                let nonce_val =
                    extract_multipart_field(&ctx.rest_body.0, &content_type, "_wpnonce")
                        .map(|b| String::from_utf8_lossy(&b).into_owned())
                        .unwrap_or_default();
                if !wprs_sdk::PluginHost::host_verify_nonce(ctx, &nonce_val, nonce_action) {
                    return super::screens::die(
                        ctx,
                        &admin,
                        "The link you followed has expired.",
                        None,
                        403,
                    );
                }
                let field_name = if plugin { "pluginzip" } else { "themezip" };
                let Some(zip_bytes) =
                    extract_multipart_field(&ctx.rest_body.0, &content_type, field_name)
                else {
                    return super::screens::die(
                        ctx,
                        &admin,
                        "Please select a valid .zip file to upload.",
                        None,
                        400,
                    );
                };
                let Some(content_dir) = crate::login::INSTALL_ROOT
                    .get()
                    .map(|r| r.join("wp-content"))
                else {
                    return super::screens::die(
                        ctx,
                        &admin,
                        "Site root is not configured.",
                        None,
                        500,
                    );
                };
                match wprs_runtime::ext_cli::install_dropin_zip(plugin, &zip_bytes, &content_dir) {
                    Ok(installed) => {
                        let _ = wprs_runtime::dropin::save_persisted_package(
                            ctx,
                            plugin,
                            &installed.slug,
                            &installed.version,
                            &zip_bytes,
                            &installed.dest_dir,
                        );
                        let title = if plugin {
                            "Installing Plugin from uploaded file"
                        } else {
                            "Installing Theme from uploaded file"
                        };
                        admin.title = if plugin {
                            "Upload Plugin".into()
                        } else {
                            "Upload Theme".into()
                        };
                        admin.parent_file = if plugin {
                            "plugins.php".into()
                        } else {
                            "themes.php".into()
                        };
                        admin.submenu_file = Some(if plugin {
                            "plugin-install.php".into()
                        } else {
                            "theme-install.php".into()
                        });
                        let (activate_link, secondary_link) = if let Some(ref pfile) =
                            installed.plugin_file
                        {
                            let nonce = page::nonce(ctx, &format!("activate-plugin_{pfile}"))?;
                            let url = crate::login::admin_url(
                                ctx,
                                &format!(
                                    "plugins.php?action=activate&plugin={}&_wpnonce={nonce}",
                                    pfile.replace('/', "%2F")
                                ),
                                "admin",
                            )?;
                            let back_url =
                                crate::login::admin_url(ctx, "plugin-install.php", "admin")?;
                            (
                                format!(
                                    "<a href=\"{}\" class=\"button button-primary\">Activate Plugin</a>",
                                    page::esc_attr(ctx, &url)?
                                ),
                                format!(
                                    " <a href=\"{}\" class=\"button\">Go to Plugin Installer</a>",
                                    page::esc_attr(ctx, &back_url)?
                                ),
                            )
                        } else {
                            let url = crate::login::admin_url(ctx, "themes.php", "admin")?;
                            let back_url =
                                crate::login::admin_url(ctx, "theme-install.php", "admin")?;
                            (
                                format!(
                                    "<a href=\"{}\" class=\"button button-primary\">Go to Themes page</a>",
                                    page::esc_attr(ctx, &url)?
                                ),
                                format!(
                                    " <a href=\"{}\" class=\"button\">Go to Theme Installer</a>",
                                    page::esc_attr(ctx, &back_url)?
                                ),
                            )
                        };
                        let esc_name = page::esc_html(ctx, installed.name.as_bytes())?;
                        let esc_ver = page::esc_html(ctx, installed.version.as_bytes())?;
                        let menu_html = super::menu::output(ctx, &mut admin)?;
                        let mut body = page::header(ctx, &mut admin, &menu_html)?;
                        body.extend_from_slice(
                            format!(
                                "<div class=\"wrap\">\n\
                                 \t<h1>{title}</h1>\n\
                                 \t<p>Unpacking the package&#8230;</p>\n\
                                 \t<p>Installing {kind} <strong>{esc_name}</strong> (v{esc_ver})&#8230;</p>\n\
                                 \t<p>{kind_cap} installed successfully.</p>\n\
                                 \t<p>{activate_link}{secondary_link}</p>\n\
                                 </div>\n",
                                kind = if plugin { "plugin" } else { "theme" },
                                kind_cap = if plugin { "Plugin" } else { "Theme" },
                            )
                            .as_bytes(),
                        );
                        body.extend_from_slice(&page::footer(ctx, &mut admin)?);
                        let headers = page::response_headers(ctx, &admin)?;
                        return Ok(Response {
                            status: 200,
                            headers,
                            body,
                        });
                    }
                    Err(err) => {
                        let safe_err = page::esc_html(ctx, err.as_bytes())?;
                        return super::screens::die(ctx, &admin, &safe_err, None, 400);
                    }
                }
            }
            if let Some(page) =
                super::terms::check_admin_referer(ctx, &admin, &request, nonce_action, "_wpnonce")?
            {
                return Ok(page);
            }
            if request
                .get
                .get(&Key::from_bytes(b"package".to_vec()))
                .is_some()
            {
                return unsupported("installing uploaded plugins and themes by package id");
            }
            super::screens::die(ctx, &admin, "Please select a file", None, 500)
        }
        "upload-plugin-cancel-overwrite" | "upload-theme-cancel-overwrite" => {
            let plugin = action == "upload-plugin-cancel-overwrite";
            let cap = if plugin {
                "upload_plugins"
            } else {
                "upload_themes"
            };
            if ctx
                .wp_constants
                .get("DISALLOW_FILE_MODS")
                .is_some_and(crate::config::Constant::to_bool)
            {
                return super::screens::die(
                    ctx,
                    &admin,
                    "File modifications are disabled on this site (DISALLOW_FILE_MODS).",
                    None,
                    403,
                );
            }
            if !admin.can(ctx, cap)? {
                let message = if plugin {
                    "Sorry, you are not allowed to install plugins on this site."
                } else {
                    "Sorry, you are not allowed to install themes on this site."
                };
                return super::screens::die(ctx, &admin, message, None, 500);
            }
            let nonce_action = if plugin {
                "plugin-upload-cancel-overwrite"
            } else {
                "theme-upload-cancel-overwrite"
            };
            if let Some(page) =
                super::terms::check_admin_referer(ctx, &admin, &request, nonce_action, "_wpnonce")?
            {
                return Ok(page);
            }
            if request
                .get
                .get(&Key::from_bytes(b"package".to_vec()))
                .is_some_and(|v| v.to_bool())
            {
                return unsupported("cancelling an uploaded package");
            }
            let location = crate::login::admin_url(
                ctx,
                if plugin {
                    "plugin-install.php"
                } else {
                    "theme-install.php"
                },
                "admin",
            )?;
            let headers = page::response_headers(ctx, &admin)?;
            crate::login::redirect(ctx, headers, location, 302)
        }
        "update-selected" | "update-selected-themes" => {
            bulk_update(ctx, &mut admin, &request, action == "update-selected")
        }
        other => {
            wprs_theme::classic::ob_start(ctx);
            wprs_hooks::do_action(ctx, &format!("update-custom_{other}"), &[]);
            let body = wprs_theme::classic::ob_get_clean(ctx).unwrap_or_default();
            wprs_theme::classic::take_hook_error(ctx).map_err(|error| error.to_string())?;
            let mut response = empty(ctx, &admin)?;
            response.body = body;
            Ok(response)
        }
    }
}

/// update.php `update-selected` / `update-selected-themes`: the bulk
/// upgrader in an iframe. Only items without a stored update offer are
/// reachable (the skin reports each as up to date); an offered item would
/// download a package, which wprs cannot unpack (SPEC §6.21).
fn bulk_update(
    ctx: &mut Ctx,
    admin: &mut super::page::Admin,
    request: &Request,
    plugins: bool,
) -> Result<Response> {
    let (cap, message, nonce_action, param) = if plugins {
        (
            "update_plugins",
            "Sorry, you are not allowed to update plugins for this site.",
            "bulk-update-plugins",
            "plugins",
        )
    } else {
        (
            "update_themes",
            "Sorry, you are not allowed to update themes for this site.",
            "bulk-update-themes",
            "themes",
        )
    };
    if !admin.can(ctx, cap)? {
        return super::screens::die(ctx, admin, message, None, 500);
    }
    if let Some(page) =
        super::terms::check_admin_referer(ctx, admin, request, nonce_action, "_wpnonce")?
    {
        return Ok(page);
    }
    let mut items: Vec<Vec<u8>> = Vec::new();
    if let Some(value) = request.get_value_slashed(param) {
        // explode( ',', stripslashes( $_GET[...] ) ), the request is
        // slashed by wp_magic_quotes() (the GET half is slashed here).
        match value {
            Value::String(s) => {
                let raw = super::options::unslash(&s);
                items.extend(raw.split(|&b| b == b',').map(<[u8]>::to_vec));
            }
            _ => return unsupported("array bulk update arguments"),
        }
    } else if let Some(value) = request.post.get(&Key::from_bytes(b"checked".to_vec())) {
        match value {
            Value::Array(list) => {
                for (_, v) in list.iter() {
                    match v {
                        Value::String(s) => items.push(super::options::unslash(s)),
                        _ => return unsupported("non-string bulk update arguments"),
                    }
                }
            }
            _ => return unsupported("scalar bulk update arguments"),
        }
    }
    let items: Vec<Vec<u8>> = items
        .iter()
        .map(|i| wprs_php::functions::urldecode(i))
        .collect();
    for hook in [
        "update_bulk_plugins_complete_actions",
        "update_bulk_theme_complete_actions",
        "upgrader_process_complete",
        "upgrader_pre_download",
        "plugins_update_check_locales",
        "themes_update_check_locales",
        "wp_delete_temp_updater_backups",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let transient = if plugins {
        "update_plugins"
    } else {
        "update_themes"
    };
    // WP_Upgrader::init(): schedule_temp_backup_cleanup().
    if super::cron::next_scheduled(ctx, "wp_delete_temp_updater_backups")?.is_none() {
        super::cron::schedule_event_at(ctx, 0, "weekly", "wp_delete_temp_updater_backups")?;
    }
    let stored = wprs_options::site_transients::get(ctx, transient).map_err(|e| e.to_string())?;
    let offers = super::themes::stored_object(&stored).and_then(|(_, p)| {
        match p.get(&Key::from_bytes(b"response".to_vec())) {
            Some(Value::Array(r)) => Some(r.clone()),
            _ => None,
        }
    });
    let root = crate::login::INSTALL_ROOT
        .get()
        .cloned()
        .unwrap_or_default();
    // (title, warning printed before the item's heading)
    let mut names: Vec<(String, String)> = Vec::new();
    for item in &items {
        if offers
            .as_ref()
            .is_some_and(|r| r.get(&Key::from_bytes(item.clone())).is_some())
        {
            return unsupported("bulk updates of items with a stored offer");
        }
        if plugins {
            // Plugin_Upgrader::bulk_upgrade(): get_plugin_data() of the file
            // reads it with file_get_contents(); a file that is not there warns
            // (functions.php line 7038) and leaves the name empty. Installed
            // plugins would need their headers parsed and a real upgrade check.
            let safe = !item.is_empty()
                && !item.starts_with(b"/")
                && !item
                    .split(|&b| b == b'/')
                    .any(|part| part == b".." || part == b".")
                && item
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-/ ".contains(b));
            if !safe {
                return unsupported("bulk updates naming plugins with odd file names");
            }
            let file = root
                .join("wp-content/plugins")
                .join(String::from_utf8_lossy(item).as_ref());
            if std::fs::symlink_metadata(&file).is_ok() {
                return unsupported("bulk updates naming installed plugins");
            }
            let file = file.to_string_lossy().into_owned();
            let functions = root
                .join("wp-includes/functions.php")
                .to_string_lossy()
                .into_owned();
            names.push((
                String::new(),
                format!(
                    "<br />\n<b>Warning</b>:  file_get_contents({file}): Failed to open stream: No such file or directory in <b>{functions}</b> on line <b>7038</b><br />\n"
                ),
            ));
            continue;
        }
        // Theme_Upgrader::theme_info() of a theme that is not installed is
        // false, and the skin's display() call is a fatal error.
        let Some(theme) = super::themes::named_theme(ctx, item)? else {
            return unsupported("bulk updates naming themes that are not installed");
        };
        names.push((super::themes::theme_data(ctx, theme)?.name, String::new()));
    }
    admin.drop_admin_bar(ctx);
    admin.enqueue_script("wp-a11y")?;
    admin.enqueue_script("updates")?;
    super::themes::update_settings(ctx, admin)?;
    let mut body = page::iframe_header(ctx, admin, "")?;
    // Bulk_Upgrader_Skin::bulk_header().
    body.extend_from_slice(
        b"<p>The update process is starting. This process may take a while on some hosts, so please be patient.</p>\n",
    );
    let count = items.len();
    let (kind, upper) = if plugins {
        ("plugin", "Plugin")
    } else {
        ("theme", "Theme")
    };
    for (index, (name, warning)) in names.iter().enumerate() {
        let n = index + 1;
        body.extend_from_slice(warning.as_bytes());
        // before(), feedback( 'up_to_date' ) and after() of a result that is
        // a success: the skin's result is the string 'up_to_date'.
        body.extend(format!(
            "<h2>Updating {upper} {name} ({n}/{count}) <span class=\"spinner waiting-{n}\"></span></h2><script>jQuery('.waiting-{n}').css(\"display\", \"inline-block\");</script><div class=\"update-messages hide-if-js\" id=\"progress-{n}\"><p>The {kind} is at the latest version.<br />\n</p></div><div class=\"updated js-update-details\" data-update-details=\"progress-{n}\"><p>{name} updated successfully. <button type=\"button\" class=\"hide-if-no-js button-link js-update-details-toggle\" aria-expanded=\"false\">More details.<span class=\"dashicons dashicons-arrow-down\" aria-hidden=\"true\"></span></button></p></div><script>jQuery('.waiting-{n}').hide();</script>"
        ).into_bytes());
        if !plugins {
            // decrement_update_count( 'theme' ): IFRAME_REQUEST.
            body.extend_from_slice(
                b"<script>\n\t\t\t\t\tif ( window.postMessage && JSON ) {\n\t\t\t\t\t\twindow.parent.postMessage(\n\t\t\t\t\t\t\tJSON.stringify( {\n\t\t\t\t\t\t\t\taction: \"decrementUpdateCount\",\n\t\t\t\t\t\t\t\tupgradeType: \"theme\"\n\t\t\t\t\t\t\t} ),\n\t\t\t\t\t\t\twindow.location.protocol + \"//\" + window.location.hostname\n\t\t\t\t\t\t\t\t+ ( \"\" !== window.location.port ? \":\" + window.location.port : \"\" )\n\t\t\t\t\t\t);\n\t\t\t\t\t}\n\t\t\t\t</script>",
            );
        }
    }
    // wp_clean_plugins_cache() / wp_clean_themes_cache().
    wprs_options::site_transients::delete(ctx, transient).map_err(|e| e.to_string())?;
    if !plugins {
        // search_theme_directories( true ), then WP_Theme::cache_delete() of
        // every theme, which drops its pattern file cache.
        for theme in super::themes::installed(ctx)? {
            super::theme_switch::delete_pattern_cache(ctx, theme.stylesheet)?;
        }
    }
    // upgrader_process_complete: wp_version_check(), wp_update_plugins(),
    // wp_update_themes() and the language pack upgrader (nothing to do).
    super::screens::wp_version_check(ctx, false)?;
    super::themes::offline_update_check(ctx, "update_plugins", 0, &[])?;
    let checked: Vec<(String, String)> = super::themes::installed(ctx)?
        .iter()
        .map(|t| {
            (
                t.stylesheet.to_string(),
                super::themes::file_header(t, "Version"),
            )
        })
        .collect();
    super::themes::offline_update_check(ctx, "update_themes", 0, &checked)?;
    // bulk_footer().
    body.extend_from_slice(b"<p>All updates have been completed.</p>\n");
    let mut actions = Vec::new();
    let (page_file, label, show) = if plugins {
        (
            "plugins.php",
            "Go to Plugins page",
            admin.can(ctx, "activate_plugins")?,
        )
    } else {
        (
            "themes.php",
            "Go to Themes page",
            admin.can(ctx, "switch_themes")? || admin.can(ctx, "edit_theme_options")?,
        )
    };
    require_unhooked(ctx, "self_admin_url")?;
    if show {
        let url = crate::login::admin_url(ctx, page_file, "admin")?;
        actions.push(format!(
            "<a href=\"{}\" target=\"_parent\">{label}</a>",
            String::from_utf8_lossy(&url)
        ));
    }
    let url = crate::login::admin_url(ctx, "update-core.php", "admin")?;
    actions.push(format!(
        "<a href=\"{}\" target=\"_parent\">Go to WPRS Updates page</a>",
        String::from_utf8_lossy(&url)
    ));
    body.extend(format!("<p>{}</p>\n", actions.join(" | ")).into_bytes());
    // auto_plugin_theme_update_emails: the entries of updated items go.
    let mut past = match super::page::option(ctx, "auto_plugin_theme_update_emails")? {
        Value::Bool(false) | Value::Null => wprs_php::PhpArray::new(),
        Value::Array(a) => a,
        _ => return unsupported("non-array auto_plugin_theme_update_emails"),
    };
    for item in &items {
        past.remove(&Key::from_bytes(item.clone()));
    }
    wprs_options::update(
        ctx,
        "auto_plugin_theme_update_emails",
        Value::Array(past),
        &Value::Null,
    )
    .map_err(|e| e.to_string())?;
    body.extend(page::iframe_footer(ctx, admin)?);
    let headers = page::response_headers(ctx, admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// Extract a named field's raw bytes from a `multipart/form-data` body.
fn extract_multipart_field(body: &[u8], content_type: &str, field_name: &str) -> Option<Vec<u8>> {
    let boundary = content_type.split(';').map(str::trim).find_map(|part| {
        let val = part
            .strip_prefix("boundary=")
            .or_else(|| part.strip_prefix("BOUNDARY="))?;
        Some(val.trim_matches('"').to_owned())
    })?;
    if boundary.is_empty() {
        return None;
    }
    let delim = format!("--{boundary}").into_bytes();
    let needle = format!("name=\"{field_name}\"");
    let mut pos = 0;
    while pos + delim.len() <= body.len() {
        let Some(rel) = body[pos..]
            .windows(delim.len())
            .position(|w| w == delim.as_slice())
        else {
            break;
        };
        let mut part_start = pos + rel + delim.len();
        if body[part_start..].starts_with(b"--") {
            break;
        }
        if body[part_start..].starts_with(b"\r\n") {
            part_start += 2;
        } else if body[part_start..].starts_with(b"\n") {
            part_start += 1;
        }
        let next_delim = body[part_start..]
            .windows(delim.len())
            .position(|w| w == delim.as_slice())
            .map(|r| part_start + r)
            .unwrap_or(body.len());
        let part = &body[part_start..next_delim];
        let (hdr_end, sep_len) = part
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|p| (p, 4))
            .or_else(|| part.windows(2).position(|w| w == b"\n\n").map(|p| (p, 2)))?;
        let headers = String::from_utf8_lossy(&part[..hdr_end]);
        if headers.contains(&needle) {
            let mut data = &part[hdr_end + sep_len..];
            if let Some(stripped) = data.strip_suffix(b"\r\n") {
                data = stripped;
            } else if let Some(stripped) = data.strip_suffix(b"\n") {
                data = stripped;
            }
            return Some(data.to_vec());
        }
        pos = next_delim;
    }
    None
}
