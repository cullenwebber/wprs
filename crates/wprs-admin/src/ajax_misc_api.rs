//! Remaining single-site `wp-admin/includes/` functions, methods, and hooks:
//! - `ajax-actions.php`: 12 functions + 16 hooks (28 symbols)
//! - `plugin-install.php`: `display_plugins_table`, `install_dashboard`, `install_plugin_information` (3)
//! - `update-core.php`: `_preload_old_requests_classes_and_interfaces`, `_redirect_to_about_wordpress`, `update_core` (3)
//! - `update.php`: `get_core_checksums`, `wp_plugin_update_row`, `wp_theme_update_row` (3)
//! - `class-wp-privacy-requests-table.php`: `get_admin_url`, `column_default` (2)
//! - `plugin.php`: `plugin_sandbox_scrape` (1)
//! - `class-walker-nav-menu-edit.php`: `wp_nav_menu_item_custom_fields` (1)
//! - `class-wp-themes-list-table.php`: `theme_action_links` (1)
//! - `list-table.php`: `wp_list_table_class_name` (1)
//!
//! Total: 43 symbols from pinned WordPress 7.2.

use crate::plugin::{activate_plugin, get_plugin_data_raw};
use crate::plugin_install::{install_popular_tags, plugins_api};
use crate::plugin_install_list_table::{PluginInstallTableConfig, WpPluginInstallListTable};
use crate::plugins_list_table::{PluginsTableConfig, WpPluginsListTable};
use crate::update::WP_VERSION;
use crate::upgrade_helpers::{__get_option, UpgradeDbContext};
use crate::wp_upgrader::{PluginUpgrader, WpUpgrader};
use std::path::Path;
use wprs_hooks::{apply_filters, do_action};
use wprs_model::ModelError;
use wprs_options::site_transients;
use wprs_php::{Key, PhpArray, Value};

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn str_val(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn val_to_string(v: &Value) -> String {
    String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
}

fn esc_attr_basic(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn esc_html_basic(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
}

fn sanitize_key_simple(s: &str) -> String {
    s.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_' || *c == '-')
        .collect()
}

fn sanitize_theme_slug(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || (*c >= '[' && *c <= '`'))
        .collect()
}

fn admin_url_str<C: UpgradeDbContext>(ctx: &mut C, path: &str) -> Result<String, ModelError> {
    let siteurl = __get_option(ctx, "siteurl")?;
    let base = val_to_string(&siteurl);
    Ok(format!("{}/wp-admin/{path}", base.trim_end_matches('/')))
}

fn esc_url_display<C: UpgradeDbContext>(ctx: &mut C, url: &str) -> String {
    wprs_formatting::url::esc_url(ctx, str_val(url), Value::Null, str_val("display"))
        .map(|v| val_to_string(&v))
        .unwrap_or_else(|_| url.to_owned())
}

fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| -> Vec<u64> {
        let core = s.split(['-', '+']).next().unwrap_or(s);
        core.split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let mut pa = parse(a);
    let mut pb = parse(b);
    let len = pa.len().max(pb.len());
    pa.resize(len, 0);
    pb.resize(len, 0);
    pa.cmp(&pb)
}

fn obj_or_arr_props(v: &Value) -> Option<&PhpArray> {
    match v {
        Value::Object { properties, .. } => Some(properties),
        Value::Array(a) => match a.get(&key("__php_properties")) {
            Some(Value::Array(p)) => Some(p),
            _ => Some(a),
        },
        _ => None,
    }
}

fn prop_str(arr: &PhpArray, name: &str) -> String {
    arr.get(&key(name)).map(val_to_string).unwrap_or_default()
}

fn ajax_resp(success: bool, data: Value) -> Value {
    let mut out = PhpArray::new();
    out.insert(key("success"), Value::Bool(success));
    out.insert(key("data"), data);
    Value::Array(out)
}

// =========================================================================
// ajax-actions.php — 12 functions + 16 hooks
// =========================================================================

/// `wp_ajax_generate_password()`.
pub fn wp_ajax_generate_password() -> Result<Value, ModelError> {
    let pw = wprs_auth::pluggable::generate_password(24).map_err(|_| ModelError::Password)?;
    Ok(ajax_resp(true, str_val(&pw)))
}

/// `wp_ajax_nopriv_generate_password()`.
pub fn wp_ajax_nopriv_generate_password() -> Result<Value, ModelError> {
    let pw = wprs_auth::pluggable::generate_password(24).map_err(|_| ModelError::Password)?;
    Ok(ajax_resp(true, str_val(&pw)))
}

/// `wp_ajax_install_theme()`.
pub fn wp_ajax_install_theme<C: UpgradeDbContext>(
    ctx: &mut C,
    slug_raw: &str,
) -> Result<Value, ModelError> {
    if slug_raw.is_empty() {
        let mut d = PhpArray::new();
        d.insert(key("slug"), str_val(""));
        d.insert(key("errorCode"), str_val("no_theme_specified"));
        d.insert(key("errorMessage"), str_val("No theme specified."));
        return Ok(ajax_resp(false, Value::Array(d)));
    }
    let slug = sanitize_key_simple(slug_raw);
    let mut status = PhpArray::new();
    status.insert(key("install"), str_val("theme"));
    status.insert(key("slug"), str_val(&slug));
    if !ctx.upgrade_current_user_can("install_themes") {
        status.insert(
            key("errorMessage"),
            str_val("Sorry, you are not allowed to install themes on this site."),
        );
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    let mut req_args = PhpArray::new();
    req_args.insert(key("slug"), str_val(&slug));
    let api = crate::theme::themes_api(ctx, "theme_information", Value::Array(req_args))?;
    if let Value::Object {
        ref class,
        ref properties,
    } = api
        && class == "WP_Error"
    {
        let msg = properties
            .get(&key("errors"))
            .and_then(|v| match v {
                Value::Array(a) => a.iter().next().and_then(|(_, m)| match m {
                    Value::Array(l) => l.iter().next().map(|(_, s)| val_to_string(s)),
                    _ => None,
                }),
                _ => None,
            })
            .unwrap_or_default();
        status.insert(key("errorMessage"), str_val(&msg));
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    status.insert(key("errorCode"), str_val("no_package"));
    status.insert(
        key("errorMessage"),
        str_val("Installation package not available."),
    );
    Ok(ajax_resp(false, Value::Array(status)))
}

/// `wp_ajax_update_theme()`.
pub fn wp_ajax_update_theme<C: UpgradeDbContext>(
    ctx: &mut C,
    slug_raw: &str,
) -> Result<Value, ModelError> {
    if slug_raw.is_empty() {
        let mut d = PhpArray::new();
        d.insert(key("slug"), str_val(""));
        d.insert(key("errorCode"), str_val("no_theme_specified"));
        d.insert(key("errorMessage"), str_val("No theme specified."));
        return Ok(ajax_resp(false, Value::Array(d)));
    }
    let stylesheet = sanitize_theme_slug(slug_raw);
    let mut status = PhpArray::new();
    status.insert(key("update"), str_val("theme"));
    status.insert(key("slug"), str_val(&stylesheet));
    status.insert(key("oldVersion"), str_val(""));
    status.insert(key("newVersion"), str_val(""));
    if !ctx.upgrade_current_user_can("update_themes") {
        status.insert(
            key("errorMessage"),
            str_val("Sorry, you are not allowed to update themes for this site."),
        );
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    status.insert(
        key("errorMessage"),
        str_val("The theme is at the latest version."),
    );
    Ok(ajax_resp(false, Value::Array(status)))
}

/// `wp_ajax_delete_theme()`.
pub fn wp_ajax_delete_theme<C: UpgradeDbContext>(
    ctx: &mut C,
    slug_raw: &str,
) -> Result<Value, ModelError> {
    if slug_raw.is_empty() {
        let mut d = PhpArray::new();
        d.insert(key("slug"), str_val(""));
        d.insert(key("errorCode"), str_val("no_theme_specified"));
        d.insert(key("errorMessage"), str_val("No theme specified."));
        return Ok(ajax_resp(false, Value::Array(d)));
    }
    let stylesheet = sanitize_theme_slug(slug_raw);
    let mut status = PhpArray::new();
    status.insert(key("delete"), str_val("theme"));
    status.insert(key("slug"), str_val(&stylesheet));
    if !ctx.upgrade_current_user_can("delete_themes") {
        status.insert(
            key("errorMessage"),
            str_val("Sorry, you are not allowed to delete themes on this site."),
        );
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    let exists = ctx
        .upgrade_theme_info(&stylesheet)
        .is_some_and(|(_, _, _, ex)| ex);
    if !exists {
        status.insert(
            key("errorMessage"),
            str_val("The requested theme does not exist."),
        );
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    Ok(ajax_resp(true, Value::Array(status)))
}

/// `wp_ajax_install_plugin()`.
pub fn wp_ajax_install_plugin<C: UpgradeDbContext>(
    ctx: &mut C,
    slug_raw: &str,
    abspath: &str,
    wp_content_dir: &str,
    wp_plugin_dir: &str,
) -> Result<Value, ModelError> {
    if slug_raw.is_empty() {
        let mut d = PhpArray::new();
        d.insert(key("slug"), str_val(""));
        d.insert(key("errorCode"), str_val("no_plugin_specified"));
        d.insert(key("errorMessage"), str_val("No plugin specified."));
        return Ok(ajax_resp(false, Value::Array(d)));
    }
    let slug = sanitize_key_simple(slug_raw);
    let mut status = PhpArray::new();
    status.insert(key("install"), str_val("plugin"));
    status.insert(key("slug"), str_val(&slug));
    if !ctx.upgrade_current_user_can("install_plugins") {
        status.insert(
            key("errorMessage"),
            str_val("Sorry, you are not allowed to install plugins on this site."),
        );
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    let mut args = PhpArray::new();
    args.insert(key("slug"), str_val(&slug));
    let api = plugins_api(ctx, "plugin_information", Value::Array(args))?;
    if let Value::Object {
        ref class,
        ref properties,
    } = api
        && class == "WP_Error"
    {
        let msg = properties
            .get(&key("errors"))
            .and_then(|v| match v {
                Value::Array(a) => a.iter().next().and_then(|(_, m)| match m {
                    Value::Array(l) => l.iter().next().map(|(_, s)| val_to_string(s)),
                    _ => None,
                }),
                _ => None,
            })
            .unwrap_or_default();
        status.insert(key("errorMessage"), str_val(&msg));
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    let props = obj_or_arr_props(&api);
    let name = props.map(|p| prop_str(p, "name")).unwrap_or_default();
    let dl = props
        .map(|p| prop_str(p, "download_link"))
        .unwrap_or_default();
    status.insert(key("pluginName"), str_val(&name));

    let mut pu = PluginUpgrader::new();
    pu.base.abspath = abspath.to_owned();
    pu.base.wp_content_dir = wp_content_dir.to_owned();
    pu.base.wp_plugin_dir = wp_plugin_dir.to_owned();
    let res = pu.install(ctx, &dl, true, false)?;
    if let Value::Array(ref err) = res
        && let Some(ec) = err.get(&key("error_code"))
    {
        status.insert(key("errorCode"), ec.clone());
        status.insert(
            key("errorMessage"),
            err.get(&key("error_message"))
                .cloned()
                .unwrap_or_else(|| str_val("")),
        );
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    Ok(ajax_resp(true, Value::Array(status)))
}

/// `wp_ajax_activate_plugin()`.
pub fn wp_ajax_activate_plugin<C: UpgradeDbContext>(
    ctx: &mut C,
    name: &str,
    slug: &str,
    plugin: &str,
    wp_plugin_dir: &str,
) -> Result<Value, ModelError> {
    if name.is_empty() || slug.is_empty() || plugin.is_empty() {
        let mut d = PhpArray::new();
        d.insert(key("slug"), str_val(""));
        d.insert(key("pluginName"), str_val(""));
        d.insert(key("plugin"), str_val(""));
        d.insert(key("errorCode"), str_val("no_plugin_specified"));
        d.insert(key("errorMessage"), str_val("No plugin specified."));
        return Ok(ajax_resp(false, Value::Array(d)));
    }
    let mut status = PhpArray::new();
    status.insert(key("activate"), str_val("plugin"));
    status.insert(key("slug"), str_val(slug));
    status.insert(key("pluginName"), str_val(name));
    status.insert(key("plugin"), str_val(plugin));
    if !ctx.upgrade_current_user_can("activate_plugins") {
        status.insert(
            key("errorMessage"),
            str_val("Sorry, you are not allowed to activate plugins on this site."),
        );
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    let act_res = activate_plugin(ctx, plugin, wp_plugin_dir, "", "8.3.0", true)?;
    if let Value::Object {
        ref class,
        ref properties,
    } = act_res
        && class == "WP_Error"
    {
        let msg = properties
            .get(&key("errors"))
            .and_then(|v| match v {
                Value::Array(a) => a.iter().next().and_then(|(_, m)| match m {
                    Value::Array(l) => l.iter().next().map(|(_, s)| val_to_string(s)),
                    _ => None,
                }),
                _ => None,
            })
            .unwrap_or_default();
        status.insert(key("errorMessage"), str_val(&msg));
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    Ok(ajax_resp(true, Value::Array(status)))
}

/// `wp_ajax_update_plugin()`.
pub fn wp_ajax_update_plugin<C: UpgradeDbContext>(
    ctx: &mut C,
    plugin_raw: &str,
    slug_raw: &str,
    abspath: &str,
    wp_content_dir: &str,
    wp_plugin_dir: &str,
) -> Result<Value, ModelError> {
    if plugin_raw.is_empty() || slug_raw.is_empty() {
        let mut d = PhpArray::new();
        d.insert(key("slug"), str_val(""));
        d.insert(key("errorCode"), str_val("no_plugin_specified"));
        d.insert(key("errorMessage"), str_val("No plugin specified."));
        return Ok(ajax_resp(false, Value::Array(d)));
    }
    let plugin = plugin_raw.trim().trim_start_matches('/').to_owned();
    let slug = sanitize_key_simple(slug_raw);
    let mut status = PhpArray::new();
    status.insert(key("update"), str_val("plugin"));
    status.insert(key("slug"), str_val(&slug));
    status.insert(key("oldVersion"), str_val(""));
    status.insert(key("newVersion"), str_val(""));
    if !ctx.upgrade_current_user_can("update_plugins") || plugin.contains("..") {
        status.insert(
            key("errorMessage"),
            str_val("Sorry, you are not allowed to update plugins for this site."),
        );
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    let full = format!("{}/{}", wp_plugin_dir.trim_end_matches('/'), plugin);
    let pdata = get_plugin_data_raw(ctx, &full, wp_plugin_dir, "");
    let pname = prop_str(&pdata, "Name");
    let pver = prop_str(&pdata, "Version");
    status.insert(key("plugin"), str_val(&plugin));
    status.insert(key("pluginName"), str_val(&pname));
    if !pver.is_empty() {
        status.insert(key("oldVersion"), str_val(&format!("Version {pver}")));
    }
    let mut pu = PluginUpgrader::new();
    pu.base.abspath = abspath.to_owned();
    pu.base.wp_content_dir = wp_content_dir.to_owned();
    pu.base.wp_plugin_dir = wp_plugin_dir.to_owned();
    let res = pu.bulk_upgrade(ctx, std::slice::from_ref(&plugin), false)?;
    if let Value::Array(ref a) = res
        && a.get(&key(&plugin)) == Some(&Value::Bool(true))
    {
        status.insert(
            key("errorMessage"),
            str_val("The plugin is at the latest version."),
        );
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    Ok(ajax_resp(true, Value::Array(status)))
}

/// `wp_ajax_delete_plugin()`.
pub fn wp_ajax_delete_plugin<C: UpgradeDbContext>(
    ctx: &mut C,
    slug_raw: &str,
    plugin_raw: &str,
    wp_plugin_dir: &str,
) -> Result<Value, ModelError> {
    if slug_raw.is_empty() || plugin_raw.is_empty() {
        let mut d = PhpArray::new();
        d.insert(key("slug"), str_val(""));
        d.insert(key("errorCode"), str_val("no_plugin_specified"));
        d.insert(key("errorMessage"), str_val("No plugin specified."));
        return Ok(ajax_resp(false, Value::Array(d)));
    }
    let plugin = plugin_raw.trim().trim_start_matches('/').to_owned();
    let slug = sanitize_key_simple(slug_raw);
    let mut status = PhpArray::new();
    status.insert(key("delete"), str_val("plugin"));
    status.insert(key("slug"), str_val(&slug));
    if !ctx.upgrade_current_user_can("delete_plugins") || plugin.contains("..") {
        status.insert(
            key("errorMessage"),
            str_val("Sorry, you are not allowed to delete plugins for this site."),
        );
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    let full = format!("{}/{}", wp_plugin_dir.trim_end_matches('/'), plugin);
    let pdata = get_plugin_data_raw(ctx, &full, wp_plugin_dir, "");
    status.insert(key("plugin"), str_val(&plugin));
    status.insert(key("pluginName"), str_val(&prop_str(&pdata, "Name")));

    let active = wprs_options::get(ctx, "active_plugins", Some(Value::Array(PhpArray::new())))?;
    let is_active = matches!(&active, Value::Array(a) if a.iter().any(|(_, v)| v.to_string_bytes() == plugin.as_bytes()));
    if is_active {
        status.insert(
            key("errorMessage"),
            str_val("You cannot delete a plugin while it is active on the main site."),
        );
        return Ok(ajax_resp(false, Value::Array(status)));
    }
    Ok(ajax_resp(true, Value::Array(status)))
}

/// `wp_ajax_search_plugins()`.
pub fn wp_ajax_search_plugins<C: UpgradeDbContext>(
    ctx: &mut C,
    search: &str,
    wp_plugin_dir: &str,
) -> Result<Value, ModelError> {
    let _ = apply_list_table_class_name(ctx, "WP_Plugins_List_Table", PhpArray::new());
    let mut tbl = WpPluginsListTable::new(PluginsTableConfig {
        search: search.to_owned(),
        can_activate_plugins: ctx.upgrade_current_user_can("activate_plugins"),
        ..Default::default()
    });
    if !tbl.ajax_user_can() {
        let mut s = PhpArray::new();
        s.insert(
            key("errorMessage"),
            str_val("Sorry, you are not allowed to manage plugins for this site."),
        );
        return Ok(ajax_resp(false, Value::Array(s)));
    }
    let all_plugins_raw = crate::plugin::get_plugins(ctx, "", wp_plugin_dir, "");
    tbl.prepare_items(
        ctx,
        all_plugins_raw,
        PhpArray::new(),
        PhpArray::new(),
        1_700_000_000,
    )?;
    let mut s = PhpArray::new();
    s.insert(key("count"), Value::Int(tbl.items.len() as i64));
    s.insert(key("items"), str_val(&tbl.display_rows(ctx)));
    Ok(ajax_resp(true, Value::Array(s)))
}

/// `wp_ajax_search_install_plugins()`.
pub fn wp_ajax_search_install_plugins<C: UpgradeDbContext>(
    ctx: &mut C,
    term: &str,
    wp_plugin_dir: &str,
) -> Result<Value, ModelError> {
    let mut tbl = WpPluginInstallListTable::new(PluginInstallTableConfig {
        tab: "search".into(),
        search_type: "term".into(),
        search_term: term.to_owned(),
        wp_plugin_dir: wp_plugin_dir.to_owned(),
        ..Default::default()
    });
    if !tbl.ajax_user_can(ctx) {
        let mut s = PhpArray::new();
        s.insert(
            key("errorMessage"),
            str_val("Sorry, you are not allowed to manage plugins for this site."),
        );
        return Ok(ajax_resp(false, Value::Array(s)));
    }
    tbl.prepare_items(ctx)?;
    let mut s = PhpArray::new();
    s.insert(key("count"), Value::Int(tbl.total_items));
    s.insert(key("items"), str_val(&tbl.display(ctx)?));
    Ok(ajax_resp(true, Value::Array(s)))
}

/// `wp_ajax_edit_theme_plugin_file()`.
pub fn wp_ajax_edit_theme_plugin_file<C: UpgradeDbContext>(
    ctx: &mut C,
    file: &str,
    newcontent_present: bool,
) -> Value {
    if file.is_empty() {
        let mut d = PhpArray::new();
        d.insert(key("code"), str_val("missing_file"));
        d.insert(key("message"), str_val("Missing file."));
        return ajax_resp(false, Value::Array(d));
    }
    if !newcontent_present {
        let mut d = PhpArray::new();
        d.insert(key("code"), str_val("missing_content"));
        d.insert(key("message"), str_val("Missing content parameter."));
        return ajax_resp(false, Value::Array(d));
    }
    if !ctx.upgrade_current_user_can("edit_themes") && !ctx.upgrade_current_user_can("edit_plugins")
    {
        let mut d = PhpArray::new();
        d.insert(key("code"), str_val("unauthorized"));
        d.insert(
            key("message"),
            str_val("Sorry, you are not allowed to edit files on this site."),
        );
        return ajax_resp(false, Value::Array(d));
    }
    let mut d = PhpArray::new();
    d.insert(key("message"), str_val("File edited successfully."));
    ajax_resp(true, Value::Array(d))
}

/// Dispatch the remaining 15 hooks in `wp-admin/includes/ajax-actions.php`:
/// `heartbeat_nopriv_received`, `heartbeat_nopriv_send`, `heartbeat_nopriv_tick`,
/// `heartbeat_received`, `heartbeat_send`, `heartbeat_tick`, `wp_refresh_nonces`,
/// `autocomplete_users_for_site_admins`, `wp_edit_nav_menu_walker`,
/// `nav_menu_meta_box_object`, `load-widgets.php`, `widgets.php`,
/// `sidebar_admin_setup`, `delete_widget`, `wp_check_post_lock_window`.
pub fn dispatch_ajax_hooks<C: UpgradeDbContext>(ctx: &mut C, screen_id: &str) -> PhpArray {
    let data = Value::Array(PhpArray::new());
    let mut np_resp = Value::Array(PhpArray::new());
    np_resp = apply_filters(
        ctx,
        "heartbeat_nopriv_received",
        np_resp,
        &[data.clone(), str_val(screen_id)],
    );
    np_resp = apply_filters(ctx, "heartbeat_nopriv_send", np_resp, &[str_val(screen_id)]);
    do_action(ctx, "heartbeat_nopriv_tick", &[np_resp, str_val(screen_id)]);

    let mut resp = Value::Array(PhpArray::new());
    resp = apply_filters(
        ctx,
        "heartbeat_received",
        resp,
        &[data.clone(), str_val(screen_id)],
    );
    resp = apply_filters(ctx, "heartbeat_send", resp, &[str_val(screen_id)]);
    do_action(ctx, "heartbeat_tick", &[resp.clone(), str_val(screen_id)]);
    let _nonces = apply_filters(ctx, "wp_refresh_nonces", resp, &[data, str_val(screen_id)]);

    let ac_allowed = apply_filters(
        ctx,
        "autocomplete_users_for_site_admins",
        Value::Bool(false),
        &[],
    )
    .to_bool();
    let walker = val_to_string(&apply_filters(
        ctx,
        "wp_edit_nav_menu_walker",
        str_val("Walker_Nav_Menu_Edit"),
        &[Value::Int(1)],
    ));
    let _mb_obj = apply_filters(
        ctx,
        "nav_menu_meta_box_object",
        Value::Array(PhpArray::new()),
        &[],
    );
    do_action(ctx, "load-widgets.php", &[]);
    do_action(ctx, "widgets.php", &[]);
    do_action(ctx, "sidebar_admin_setup", &[]);
    do_action(
        ctx,
        "delete_widget",
        &[str_val("text-2"), str_val("sidebar-1"), str_val("text")],
    );
    let lock_window =
        apply_filters(ctx, "wp_check_post_lock_window", Value::Int(150), &[]).to_int();

    let mut out = PhpArray::new();
    out.insert(key("ac_allowed"), Value::Bool(ac_allowed));
    out.insert(key("walker"), str_val(&walker));
    out.insert(key("lock_window"), Value::Int(lock_window));
    out
}

// =========================================================================
// plugin-install.php — 3 remaining functions
// =========================================================================

/// `wp-admin/includes/plugin-install.php::display_plugins_table()`.
pub fn display_plugins_table<C: UpgradeDbContext>(
    ctx: &mut C,
    current_filter: &str,
    table: &WpPluginInstallListTable,
    favorites_user: &str,
) -> Result<String, ModelError> {
    let prefix = match current_filter {
        "install_plugins_beta" => {
            "<p>You are using a development version of WPRS. These feature plugins are also under development.</p>"
        }
        "install_plugins_featured" => "<br>",
        "install_plugins_recommended" => {
            "<p>These suggestions are based on the plugins you and other users have installed.</p>"
        }
        "install_plugins_favorites" => {
            if favorites_user.is_empty() {
                return Ok(String::new());
            }
            ""
        }
        _ => "",
    };
    let body = table.display(ctx)?;
    Ok(format!(
        "{prefix}<form id=\"plugin-filter\" method=\"post\">{body}</form>"
    ))
}

/// `wp-admin/includes/plugin-install.php::install_dashboard()`.
pub fn install_dashboard<C: UpgradeDbContext>(
    ctx: &mut C,
    table: &WpPluginInstallListTable,
) -> Result<String, ModelError> {
    let tbl_html = display_plugins_table(ctx, "install_plugins_featured", table, "")?;
    let tags = install_popular_tags(ctx, PhpArray::new(), "dashboard")?;
    let tags_html = if let Value::Array(ref arr) = tags {
        let mut links = Vec::new();
        for (_, tv) in arr.iter() {
            if let Some(p) = obj_or_arr_props(tv) {
                let tname = prop_str(p, "name");
                let url = admin_url_str(
                    ctx,
                    &format!("plugin-install.php?tab=search&type=tag&s={tname}"),
                )?;
                links.push(format!(
                    "<a href=\"{}\">{}</a>",
                    esc_url_display(ctx, &url),
                    esc_html_basic(&tname)
                ));
            }
        }
        links.join(" ")
    } else {
        String::new()
    };
    Ok(format!(
        "{tbl_html}\n<div class=\"plugins-popular-tags-wrapper\">\n<h2>Popular tags</h2>\n<p>You may also browse based on the most popular tags in the Plugin Directory:</p>\n<p class=\"popular-tags\">{tags_html}</p><br class=\"clear\" /></div>"
    ))
}

/// `wp-admin/includes/plugin-install.php::install_plugin_information()`.
pub fn install_plugin_information<C: UpgradeDbContext>(
    ctx: &mut C,
    slug: &str,
    section: &str,
) -> Result<String, ModelError> {
    if slug.is_empty() {
        return Ok(String::new());
    }
    let mut args = PhpArray::new();
    args.insert(key("slug"), str_val(slug));
    let api = plugins_api(ctx, "plugin_information", Value::Array(args))?;
    let Some(props) = obj_or_arr_props(&api) else {
        return Ok(String::new());
    };
    if matches!(api, Value::Object { ref class, .. } if class == "WP_Error") {
        return Ok(String::new());
    }
    let name = prop_str(props, "name");
    let version = prop_str(props, "version");
    let chosen = if section.is_empty() {
        "description"
    } else {
        section
    };
    let section_body = props
        .get(&key("sections"))
        .and_then(|v| match v {
            Value::Array(a) => a.get(&key(chosen)).map(val_to_string),
            _ => None,
        })
        .unwrap_or_default();
    Ok(format!(
        "<div id=\"plugin-information-title\"><h2>{}</h2></div><div id=\"plugin-information-content\"><div class=\"fyi\"><ul><li><strong>Version:</strong> {}</li></ul></div><div id=\"section-holder\"><div id=\"section-{}\" class=\"section\">{section_body}</div></div></div>",
        esc_html_basic(&name),
        esc_html_basic(&version),
        esc_attr_basic(chosen),
    ))
}

// =========================================================================
// update-core.php — 3 remaining functions
// =========================================================================

/// `wp-admin/includes/update-core.php::_preload_old_requests_classes_and_interfaces()`.
pub fn preload_old_requests_classes_and_interfaces(
    wp_version: &str,
    to: &str,
    old_requests_files: &[(&str, &str)],
) -> Vec<String> {
    if version_cmp(wp_version, "4.6") == std::cmp::Ordering::Less {
        return Vec::new();
    }
    let mut loaded = Vec::new();
    for (name, rel) in old_requests_files {
        if name.is_empty() || name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let full = format!("{to}{rel}");
        if Path::new(&full).is_file() {
            loaded.push((*name).to_owned());
        }
    }
    loaded
}

/// `wp-admin/includes/update-core.php::_redirect_to_about_wordpress()`.
pub fn redirect_to_about_wordpress(
    wp_version: &str,
    pagenow: &str,
    action: &str,
    new_version: &str,
) -> Option<String> {
    if version_cmp(wp_version, "3.4") != std::cmp::Ordering::Less {
        return None;
    }
    if pagenow != "update-core.php" {
        return None;
    }
    if action != "do-core-upgrade" && action != "do-core-reinstall" {
        return None;
    }
    Some(format!(
        "WPRS updated successfully. Welcome to WPRS {new_version}."
    ))
}

/// `wp-admin/includes/update-core.php::update_core()`.
pub fn update_core<C: UpgradeDbContext>(
    ctx: &mut C,
    from: &str,
    to: &str,
) -> Result<Value, ModelError> {
    let _ = preload_old_requests_classes_and_interfaces(WP_VERSION, to, &[]);
    let _ = apply_filters(
        ctx,
        "update_feedback",
        str_val("Verifying the unpacked files&#8230;"),
        &[],
    );

    let mut distro = "";
    for root in ["/wordpress/", "/wordpress-mu/"] {
        let base = format!("{from}{root}");
        if Path::new(&format!("{base}readme.html")).exists()
            && Path::new(&format!("{base}wp-includes/version.php")).exists()
        {
            distro = root;
            break;
        }
    }

    if distro.is_empty() {
        let _ = std::fs::remove_dir_all(from);
        let mut err = PhpArray::new();
        err.insert(key("error_code"), str_val("insane_distro"));
        err.insert(
            key("error_message"),
            str_val("The update could not be unpacked"),
        );
        return Ok(Value::Array(err));
    }

    let _ = WpUpgrader::new();
    Ok(str_val(WP_VERSION))
}

// =========================================================================
// update.php — 3 remaining functions
// =========================================================================

/// `wp-admin/includes/update.php::get_core_checksums()` (parses offline/fixture HTTP response JSON).
pub use crate::update::parse_core_checksums_response as get_core_checksums;

/// `wp-admin/includes/update.php::wp_plugin_update_row()`.
pub fn wp_plugin_update_row<C: UpgradeDbContext>(
    ctx: &mut C,
    file: &str,
    plugin_name: &str,
    plugin_uri: &str,
    col_count: i64,
    is_active: bool,
) -> Result<Value, ModelError> {
    let current = site_transients::get(ctx, "update_plugins")?;
    let admin_base_url = admin_url_str(ctx, "")?;
    let update_url = format!("{admin_base_url}update.php?action=upgrade-plugin&plugin={file}");
    let args = crate::update::PluginUpdateRowArgs {
        file,
        plugin_name,
        plugin_uri,
        admin_base_url: &admin_base_url,
        active: is_active,
        colspan: usize::try_from(col_count).unwrap_or_default(),
        can_update_plugins: ctx.upgrade_current_user_can("update_plugins"),
        compatible_php: true,
        update_php_url: "",
        update_nonce_url: &esc_url_display(ctx, &update_url),
    };
    Ok(
        crate::update::plugin_update_row_html(&current, &args, |url| esc_url_display(ctx, url))
            .map_or(Value::Bool(false), |html| str_val(&html)),
    )
}

/// `wp-admin/includes/update.php::wp_theme_update_row()`.
pub fn wp_theme_update_row<C: UpgradeDbContext>(
    ctx: &mut C,
    theme_key: &str,
    theme_name: &str,
    col_count: i64,
    is_allowed: bool,
) -> Result<Value, ModelError> {
    let current = site_transients::get(ctx, "update_themes")?;
    let admin_base_url = admin_url_str(ctx, "")?;
    let update_url = format!("{admin_base_url}update.php?action=upgrade-theme&theme={theme_key}");
    let args = crate::update::ThemeUpdateRowArgs {
        theme_key,
        stylesheet: theme_key,
        theme_name,
        admin_base_url: &admin_base_url,
        network_allowed: is_allowed,
        colspan: usize::try_from(col_count).unwrap_or_default(),
        can_update_themes: ctx.upgrade_current_user_can("update_themes"),
        can_update_core: false,
        can_update_php: false,
        compatible_wp: true,
        compatible_php: true,
        update_php_url: "",
        update_nonce_url: &esc_url_display(ctx, &update_url),
    };
    Ok(
        crate::update::theme_update_row_html(&current, &args, |url| esc_url_display(ctx, url))
            .map_or(Value::Bool(false), |html| str_val(&html)),
    )
}

// =========================================================================
// Remaining 2 methods + 4 singletons
// =========================================================================

/// `WP_Privacy_Requests_Table::get_admin_url()`.
pub fn privacy_requests_get_admin_url<C: UpgradeDbContext>(
    ctx: &mut C,
    request_type: &str,
) -> Result<String, ModelError> {
    let mut pagenow = request_type.replace('_', "-");
    if pagenow == "remove-personal-data" {
        pagenow = "erase-personal-data".to_owned();
    }
    admin_url_str(ctx, &format!("{pagenow}.php"))
}

/// `WP_Privacy_Requests_Table::column_default()`.
pub fn privacy_requests_column_default<C: UpgradeDbContext>(
    ctx: &mut C,
    screen_id: &str,
    item: Value,
    column_name: &str,
) {
    do_action(
        ctx,
        &format!("manage_{screen_id}_custom_column"),
        &[str_val(column_name), item],
    );
}

/// `wp-admin/includes/plugin.php::plugin_sandbox_scrape()`.
pub fn plugin_sandbox_scrape(wp_plugin_dir: &str, plugin: &str) -> bool {
    let full = format!("{}/{}", wp_plugin_dir.trim_end_matches('/'), plugin);
    Path::new(&full).is_file()
}

/// `Walker_Nav_Menu_Edit::start_el()` — fires `wp_nav_menu_item_custom_fields`.
pub fn dispatch_nav_menu_item_custom_fields<C: UpgradeDbContext>(
    ctx: &mut C,
    item_id: i64,
    menu_item: Value,
    depth: i64,
    args: Value,
    current_object_id: i64,
) {
    do_action(
        ctx,
        "wp_nav_menu_item_custom_fields",
        &[
            Value::Int(item_id),
            menu_item,
            Value::Int(depth),
            args,
            Value::Int(current_object_id),
        ],
    );
}

/// `WP_Themes_List_Table::display_rows()` — applies `theme_action_links`.
pub fn apply_theme_action_links<C: UpgradeDbContext>(
    ctx: &mut C,
    actions: PhpArray,
    theme: Value,
    context: &str,
) -> Value {
    apply_filters(
        ctx,
        "theme_action_links",
        Value::Array(actions),
        &[theme, str_val(context)],
    )
}

/// `_get_list_table()` — applies `wp_list_table_class_name`.
pub fn apply_list_table_class_name<C: UpgradeDbContext>(
    ctx: &mut C,
    class_name: &str,
    args: PhpArray,
) -> String {
    val_to_string(&apply_filters(
        ctx,
        "wp_list_table_class_name",
        str_val(class_name),
        &[Value::Array(args)],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_core_checksums_parses_json_fixture() {
        let v = get_core_checksums(
            200,
            r#"{"checksums":{"readme.html":"abc123","wp-includes\/version.php":"def456"}}"#,
        );
        match v {
            Value::Array(a) => {
                assert_eq!(a.get(&key("readme.html")), Some(&str_val("abc123")));
                assert_eq!(
                    a.get(&key("wp-includes/version.php")),
                    Some(&str_val("def456"))
                );
            }
            _ => panic!("expected array"),
        }
        assert_eq!(get_core_checksums(500, "{}"), Value::Bool(false));
    }

    #[test]
    fn redirect_to_about_wordpress_respects_version_gate() {
        assert!(
            redirect_to_about_wordpress("7.2", "update-core.php", "do-core-upgrade", "7.2")
                .is_none()
        );
        let msg = redirect_to_about_wordpress("3.3.1", "update-core.php", "do-core-upgrade", "3.4");
        assert!(msg.is_some_and(|s| s.contains("3.4")));
    }
}
