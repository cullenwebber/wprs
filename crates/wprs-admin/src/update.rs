//! `wp-admin/includes/update.php` local update API and hooks.
//!
//! Ported from pinned WordPress 7.2 (offline/local DB/transient/HTML logic;
//! external wordpress.org HTTP calls are not performed).

use crate::admin_extras::md5_hex;
use crate::upgrade_helpers::{__get_option, UpgradeDbContext};
use std::collections::{BTreeMap, BTreeSet};
use wprs_formatting::slug::sanitize_title_with_dashes;
use wprs_hooks::apply_filters;
use wprs_model::ModelError;
use wprs_options::site_transients;
use wprs_php::{Key, PhpArray, Value};

/// Pinned WordPress 7.2 `wp-includes/version.php::$wp_version`.
pub const WP_VERSION: &str = "7.2";

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn obj_props(val: &Value) -> Option<&PhpArray> {
    match val {
        Value::Object { properties, .. } => Some(properties),
        Value::Array(arr) => match arr.get(&key("__php_properties")) {
            Some(Value::Array(props)) => Some(props),
            _ => None,
        },
        _ => None,
    }
}

fn obj_prop<'a>(val: &'a Value, name: &str) -> Option<&'a Value> {
    obj_props(val).and_then(|props| props.get(&key(name)))
}

fn prop_str(val: &Value, name: &str) -> String {
    obj_prop(val, name)
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default()
}

fn version_compare_parts(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|p| {
                p.chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse::<u64>()
                    .unwrap_or(0)
            })
            .collect()
    };
    let va = parse(a);
    let vb = parse(b);
    let len = va.len().max(vb.len());
    for i in 0..len {
        let pa = va.get(i).copied().unwrap_or(0);
        let pb = vb.get(i).copied().unwrap_or(0);
        if pa != pb {
            return pa.cmp(&pb);
        }
    }
    std::cmp::Ordering::Equal
}

fn admin_url_path<C: UpgradeDbContext>(ctx: &mut C, path: &str) -> Result<String, ModelError> {
    let siteurl = __get_option(ctx, "siteurl")?;
    let base = String::from_utf8_lossy(&siteurl.to_string_bytes()).into_owned();
    let trimmed = base.trim_end_matches('/');
    Ok(format!("{trimmed}/wp-admin/{path}"))
}

fn wp_admin_notice_html(
    msg: &str,
    notice_type: &str,
    additional_classes: &[&str],
    paragraph_wrap: bool,
) -> String {
    let mut classes = String::from("notice");
    if !notice_type.is_empty() {
        classes.push_str(" notice-");
        classes.push_str(notice_type);
    }
    for cls in additional_classes {
        classes.push(' ');
        classes.push_str(cls);
    }
    if paragraph_wrap {
        format!("<div class=\"{classes}\"><p>{msg}</p></div>")
    } else {
        format!("<div class=\"{classes}\">{msg}</div>")
    }
}

/// `wp-admin/includes/update.php::get_core_updates()`.
pub fn get_core_updates<C: UpgradeDbContext>(
    ctx: &mut C,
    options: &PhpArray,
) -> Result<Value, ModelError> {
    let available = options
        .get(&key("available"))
        .map(Value::to_bool)
        .unwrap_or(true);
    let want_dismissed = options
        .get(&key("dismissed"))
        .map(Value::to_bool)
        .unwrap_or(false);

    let dismissed = match wprs_options::get(ctx, "dismissed_update_core", None)? {
        Value::Array(arr) => arr,
        _ => PhpArray::new(),
    };

    let from_api = site_transients::get(ctx, "update_core")?;
    let Some(Value::Array(updates)) = obj_prop(&from_api, "updates") else {
        return Ok(Value::Bool(false));
    };

    let mut result = PhpArray::new();
    let mut next_idx = 0i64;
    for (_, update) in updates.iter() {
        let Some(properties) = obj_props(update) else {
            continue;
        };
        let class = match update {
            Value::Object { class, .. } => class.clone(),
            _ => "stdClass".into(),
        };
        let response = prop_str(update, "response");
        if response == "autoupdate" {
            continue;
        }
        let current = prop_str(update, "current");
        let locale = prop_str(update, "locale");
        let dkey = key(&format!("{current}|{locale}"));
        let mut props = properties.clone();
        if dismissed.get(&dkey).is_some() {
            if want_dismissed {
                props.insert(key("dismissed"), Value::Bool(true));
                result.insert(
                    Key::Int(next_idx),
                    Value::Object {
                        class,
                        properties: props,
                    },
                );
                next_idx += 1;
            }
        } else if available {
            props.insert(key("dismissed"), Value::Bool(false));
            result.insert(
                Key::Int(next_idx),
                Value::Object {
                    class,
                    properties: props,
                },
            );
            next_idx += 1;
        }
    }
    Ok(Value::Array(result))
}

/// `wp-admin/includes/update.php::get_preferred_from_update_core()`.
pub fn get_preferred_from_update_core<C: UpgradeDbContext>(
    ctx: &mut C,
) -> Result<Value, ModelError> {
    let updates = get_core_updates(ctx, &PhpArray::new())?;
    let Value::Array(arr) = updates else {
        return Ok(Value::Bool(false));
    };
    if arr.is_empty() {
        let mut props = PhpArray::new();
        props.insert(key("response"), Value::String(b"latest".to_vec()));
        return Ok(Value::Object {
            class: "stdClass".into(),
            properties: props,
        });
    }
    Ok(arr.get(&Key::Int(0)).cloned().unwrap_or(Value::Null))
}

/// `wp-admin/includes/update.php::dismiss_core_update()`.
pub fn dismiss_core_update<C: UpgradeDbContext>(
    ctx: &mut C,
    update: &Value,
) -> Result<bool, ModelError> {
    let mut dismissed = match wprs_options::get(ctx, "dismissed_update_core", None)? {
        Value::Array(arr) => arr,
        _ => PhpArray::new(),
    };
    let current = prop_str(update, "current");
    let locale = prop_str(update, "locale");
    dismissed.insert(key(&format!("{current}|{locale}")), Value::Bool(true));
    Ok(wprs_options::update(
        ctx,
        "dismissed_update_core",
        Value::Array(dismissed),
        &Value::Null,
    )?)
}

/// `wp-admin/includes/update.php::undismiss_core_update()`.
pub fn undismiss_core_update<C: UpgradeDbContext>(
    ctx: &mut C,
    version: &str,
    locale: &str,
) -> Result<bool, ModelError> {
    let Value::Array(mut dismissed) = wprs_options::get(ctx, "dismissed_update_core", None)? else {
        return Ok(false);
    };
    let k = key(&format!("{version}|{locale}"));
    if dismissed.get(&k).is_none() {
        return Ok(false);
    }
    dismissed.remove(&k);
    Ok(wprs_options::update(
        ctx,
        "dismissed_update_core",
        Value::Array(dismissed),
        &Value::Null,
    )?)
}

/// `wp-admin/includes/update.php::find_core_update()`.
pub fn find_core_update<C: UpgradeDbContext>(
    ctx: &mut C,
    version: &str,
    locale: &str,
) -> Result<Value, ModelError> {
    let from_api = site_transients::get(ctx, "update_core")?;
    let Some(Value::Array(updates)) = obj_prop(&from_api, "updates") else {
        return Ok(Value::Bool(false));
    };
    for (_, update) in updates.iter() {
        if prop_str(update, "current") == version && prop_str(update, "locale") == locale {
            if let Some(props) = obj_props(update) {
                return Ok(Value::Object {
                    class: "stdClass".into(),
                    properties: props.clone(),
                });
            }
            return Ok(update.clone());
        }
    }
    Ok(Value::Bool(false))
}

/// `wp-admin/includes/update.php::core_update_footer()`.
pub fn core_update_footer<C: UpgradeDbContext>(ctx: &mut C) -> Result<String, ModelError> {
    if !ctx.upgrade_current_user_can("update_core") {
        return Ok(format!("Version {WP_VERSION}"));
    }
    let cur = get_preferred_from_update_core(ctx)?;
    let response = prop_str(&cur, "response");
    let current = prop_str(&cur, "current");
    if response == "upgrade" {
        let url = admin_url_path(ctx, "update-core.php")?;
        return Ok(format!(
            "<strong><a href=\"{url}\">Get Version {current}</a></strong>"
        ));
    }
    Ok(format!("Version {WP_VERSION}"))
}

/// `wp-admin/includes/update.php::update_nag()`.
/// Returns `Ok((ret_val, html_output))` matching PHP's return (`null`/`false`) and echoed HTML.
pub fn update_nag<C: UpgradeDbContext>(
    ctx: &mut C,
    pagenow: &str,
) -> Result<(Value, String), ModelError> {
    if pagenow == "update-core.php" {
        return Ok((Value::Null, String::new()));
    }
    let cur = get_preferred_from_update_core(ctx)?;
    if prop_str(&cur, "response") != "upgrade" {
        return Ok((Value::Bool(false), String::new()));
    }
    let current = prop_str(&cur, "current");
    let slug_bytes = sanitize_title_with_dashes::<()>(current.as_bytes(), true)
        .unwrap_or_else(|_| current.as_bytes().to_vec());
    let slug = String::from_utf8_lossy(&slug_bytes);
    let version_url =
        format!("https://wordpress.org/documentation/wordpress-version/version-{slug}/");
    let msg = if ctx.upgrade_current_user_can("update_core") {
        let update_url = admin_url_path(ctx, "update-core.php")?;
        format!(
            "<a href=\"{version_url}\">WPRS {current}</a> is available! <a href=\"{update_url}\" aria-label=\"Please update WPRS now\">Please update now</a>."
        )
    } else {
        format!(
            "<a href=\"{version_url}\">WPRS {current}</a> is available! Please notify the site administrator."
        )
    };
    let html = wp_admin_notice_html(&msg, "warning", &["update-nag", "inline"], false);
    Ok((Value::Null, html))
}

/// `wp-admin/includes/update.php::update_right_now_message()`.
pub fn update_right_now_message<C: UpgradeDbContext>(
    ctx: &mut C,
    theme_name: &str,
) -> Result<String, ModelError> {
    let theme_display = if ctx.upgrade_current_user_can("switch_themes") {
        format!("<a href=\"themes.php\">{theme_name}</a>")
    } else {
        theme_name.to_owned()
    };

    let default_tpl = Value::String(b"WPRS %1$s running %2$s theme.".to_vec());
    let filtered = apply_filters(ctx, "update_right_now_text", default_tpl, &[]);
    let tpl = String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned();
    let rendered_inner = tpl
        .replace("%1$s", WP_VERSION)
        .replace("%2$s", &theme_display);
    let mut msg = format!("<span id=\"wp-version\">{rendered_inner}</span>");

    if ctx.upgrade_current_user_can("update_core") {
        let cur = get_preferred_from_update_core(ctx)?;
        if prop_str(&cur, "response") == "upgrade" {
            let current = prop_str(&cur, "current");
            let label = if current.is_empty() {
                "Latest"
            } else {
                current.as_str()
            };
            let update_url = admin_url_path(ctx, "update-core.php")?;
            msg.push_str(&format!(
                "<a href=\"{update_url}\" class=\"button\" aria-describedby=\"wp-version\">Update to {label}</a>"
            ));
        }
    }

    Ok(format!("<p id='wp-version-message'>{msg}</p>"))
}

/// `wp-admin/includes/update.php::get_plugin_updates()`.
pub fn get_plugin_updates<C: UpgradeDbContext>(
    ctx: &mut C,
    all_plugins: &PhpArray,
) -> Result<PhpArray, ModelError> {
    let current = site_transients::get(ctx, "update_plugins")?;
    let mut upgrade_plugins = PhpArray::new();
    let Some(Value::Array(responses)) = obj_prop(&current, "response") else {
        return Ok(upgrade_plugins);
    };
    for (plugin_key, plugin_data) in all_plugins.iter() {
        if let Some(resp) = responses.get(plugin_key) {
            let mut props = match plugin_data {
                Value::Array(a) => a.clone(),
                Value::Object { properties, .. } => properties.clone(),
                _ => PhpArray::new(),
            };
            props.insert(key("update"), resp.clone());
            upgrade_plugins.insert(
                plugin_key.clone(),
                Value::Object {
                    class: "stdClass".into(),
                    properties: props,
                },
            );
        }
    }
    Ok(upgrade_plugins)
}

/// `wp-admin/includes/update.php::get_theme_updates()`.
/// Returns a map of `stylesheet => update_data` (the `->update` payload for each theme with an offer).
pub fn get_theme_updates<C: UpgradeDbContext>(ctx: &mut C) -> Result<PhpArray, ModelError> {
    let current = site_transients::get(ctx, "update_themes")?;
    let mut out = PhpArray::new();
    let Some(Value::Array(responses)) = obj_prop(&current, "response") else {
        return Ok(out);
    };
    for (stylesheet, data) in responses.iter() {
        out.insert(stylesheet.clone(), data.clone());
    }
    Ok(out)
}

/// `wp-admin/includes/update.php::wp_plugin_update_rows()`.
/// Returns the list of `after_plugin_row_{$file}` hook tags that would be registered.
pub fn wp_plugin_update_rows<C: UpgradeDbContext>(ctx: &mut C) -> Result<Vec<String>, ModelError> {
    if !ctx.upgrade_current_user_can("update_plugins") {
        return Ok(Vec::new());
    }
    let current = site_transients::get(ctx, "update_plugins")?;
    let Some(Value::Array(responses)) = obj_prop(&current, "response") else {
        return Ok(Vec::new());
    };
    let mut hooks = Vec::new();
    for (k, _) in responses.iter() {
        let file = match k {
            Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            Key::Int(n) => n.to_string(),
        };
        hooks.push(format!("after_plugin_row_{file}"));
    }
    Ok(hooks)
}

/// `wp-admin/includes/update.php::wp_theme_update_rows()`.
/// Returns the list of `after_theme_row_{$theme}` hook tags that would be registered.
pub fn wp_theme_update_rows<C: UpgradeDbContext>(ctx: &mut C) -> Result<Vec<String>, ModelError> {
    if !ctx.upgrade_current_user_can("update_themes") {
        return Ok(Vec::new());
    }
    let current = site_transients::get(ctx, "update_themes")?;
    let Some(Value::Array(responses)) = obj_prop(&current, "response") else {
        return Ok(Vec::new());
    };
    let mut hooks = Vec::new();
    for (k, _) in responses.iter() {
        let theme = match k {
            Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            Key::Int(n) => n.to_string(),
        };
        hooks.push(format!("after_theme_row_{theme}"));
    }
    Ok(hooks)
}

/// `wp-admin/includes/update.php::maintenance_nag()`.
pub fn maintenance_nag<C: UpgradeDbContext>(
    ctx: &mut C,
    upgrading_set: bool,
) -> Result<(Value, String), ModelError> {
    let mut nag = upgrading_set;
    if !nag
        && let Value::Array(failed) = wprs_options::get(ctx, "auto_core_update_failed", None)?
        && let Some(attempted_v) = failed.get(&key("attempted"))
    {
        let attempted = String::from_utf8_lossy(&attempted_v.to_string_bytes()).into_owned();
        let critical = failed.get(&key("critical")).is_some_and(Value::to_bool);
        let ord = version_compare_parts(&attempted, WP_VERSION);
        if (critical && ord != std::cmp::Ordering::Less)
            || (!critical && ord == std::cmp::Ordering::Greater)
        {
            nag = true;
        }
    }
    if !nag {
        return Ok((Value::Bool(false), String::new()));
    }
    let msg = if ctx.upgrade_current_user_can("update_core") {
        "An automated WPRS update has failed to complete - <a href=\"update-core.php\">please attempt the update again now</a>."
    } else {
        "An automated WPRS update has failed to complete! Please notify the site administrator."
    };
    let html = wp_admin_notice_html(msg, "warning", &["update-nag", "inline"], false);
    Ok((Value::Null, html))
}

/// `wp-admin/includes/update.php::wp_print_admin_notice_templates()`.
pub fn wp_print_admin_notice_templates() -> &'static str {
    concat!(
        "\t<script id=\"tmpl-wp-updates-admin-notice\" type=\"text/html\">\n",
        "\t\t<div <# if ( data.id ) { #>id=\"{{ data.id }}\"<# } #> class=\"notice {{ data.className }}\"><p>{{{ data.message }}}</p></div>\n",
        "\t</script>\n",
        "\t<script id=\"tmpl-wp-bulk-updates-admin-notice\" type=\"text/html\">\n",
        "\t\t<div id=\"{{ data.id }}\" class=\"{{ data.className }} notice <# if ( data.errorMessage ) { #>notice-error<# } else { #>notice-success<# } #>\">\n",
        "\t\t\t<p>\n",
        "\t\t\t\t<# if ( data.successMessage ) { #>\n",
        "\t\t\t\t\t{{{ data.successMessage }}}\n",
        "\t\t\t\t<# } #>\n",
        "\t\t\t\t<# if ( data.errorMessage ) { #>\n",
        "\t\t\t\t\t<button class=\"button-link bulk-action-errors-collapsed\" aria-expanded=\"false\">\n",
        "\t\t\t\t\t\t{{{ data.errorMessage }}}\n",
        "\t\t\t\t\t\t<span class=\"screen-reader-text\">\n",
        "\t\t\t\t\t\t\tShow more details\t\t\t\t\t\t</span>\n",
        "\t\t\t\t\t\t<span class=\"toggle-indicator\" aria-hidden=\"true\"></span>\n",
        "\t\t\t\t\t</button>\n",
        "\t\t\t\t<# } #>\n",
        "\t\t\t</p>\n",
        "\t\t\t<# if ( data.errorMessages ) { #>\n",
        "\t\t\t\t<ul class=\"bulk-action-errors hidden\">\n",
        "\t\t\t\t\t<# _.each( data.errorMessages, function( errorMessage ) { #>\n",
        "\t\t\t\t\t\t<li>{{ errorMessage }}</li>\n",
        "\t\t\t\t\t<# } ); #>\n",
        "\t\t\t\t</ul>\n",
        "\t\t\t<# } #>\n",
        "\t\t</div>\n",
        "\t</script>\n",
        "\t"
    )
}

/// `wp-admin/includes/update.php::wp_print_update_row_templates()`.
pub fn wp_print_update_row_templates() -> &'static str {
    concat!(
        "\t<script id=\"tmpl-item-update-row\" type=\"text/template\">\n",
        "\t\t<tr class=\"plugin-update-tr update\" id=\"{{ data.slug }}-update\" data-slug=\"{{ data.slug }}\" <# if ( data.plugin ) { #>data-plugin=\"{{ data.plugin }}\"<# } #>>\n",
        "\t\t\t<td colspan=\"{{ data.colspan }}\" class=\"plugin-update colspanchange\">\n",
        "\t\t\t\t{{{ data.content }}}\n",
        "\t\t\t</td>\n",
        "\t\t</tr>\n",
        "\t</script>\n",
        "\t<script id=\"tmpl-item-deleted-row\" type=\"text/template\">\n",
        "\t\t<tr class=\"plugin-deleted-tr inactive deleted\" id=\"{{ data.slug }}-deleted\" data-slug=\"{{ data.slug }}\" <# if ( data.plugin ) { #>data-plugin=\"{{ data.plugin }}\"<# } #>>\n",
        "\t\t\t<td colspan=\"{{ data.colspan }}\" class=\"plugin-update colspanchange\">\n",
        "\t\t\t\t<# if ( data.plugin ) { #>\n",
        "\t\t\t\t\t<strong>{{{ data.name }}}</strong> was successfully deleted.\t\t\t\t<# } else { #>\n",
        "\t\t\t\t\t<strong>{{{ data.name }}}</strong> was successfully deleted.\t\t\t\t<# } #>\n",
        "\t\t\t</td>\n",
        "\t\t</tr>\n",
        "\t</script>\n",
        "\t"
    )
}

/// `wp-admin/includes/update.php::wp_recovery_mode_nag()`.
pub fn wp_recovery_mode_nag(is_recovery_mode: bool, exit_url: Option<&str>) -> String {
    if !is_recovery_mode {
        return String::new();
    }
    let url = exit_url.unwrap_or("");
    let msg = format!(
        "You are in recovery mode. This means there may be an error with a theme or plugin. To exit recovery mode, log out or use the Exit button. <a href=\"{url}\">Exit Recovery Mode</a>"
    );
    wp_admin_notice_html(&msg, "info", &[], true)
}

/// `wp-includes/load.php::wp_is_file_mod_allowed()`.
pub fn wp_is_file_mod_allowed<C: UpgradeDbContext>(ctx: &mut C, context: &str) -> bool {
    let file_mod_allowed = !ctx.upgrade_constant_defined("DISALLOW_FILE_MODS");
    apply_filters(
        ctx,
        "file_mod_allowed",
        Value::Bool(file_mod_allowed),
        &[Value::String(context.as_bytes().to_vec())],
    )
    .to_bool()
}

/// `wp-admin/includes/class-wp-automatic-updater.php::WP_Automatic_Updater::is_disabled()`.
pub fn automatic_updater_is_disabled<C: UpgradeDbContext>(ctx: &mut C) -> bool {
    if !wp_is_file_mod_allowed(ctx, "automatic_updater") {
        return true;
    }
    if ctx.option_flags().installing {
        return true;
    }
    let disabled = ctx.upgrade_constant_defined("AUTOMATIC_UPDATER_DISABLED");
    apply_filters(
        ctx,
        "automatic_updater_disabled",
        Value::Bool(disabled),
        &[],
    )
    .to_bool()
}

/// `wp-admin/includes/update.php::wp_is_auto_update_enabled_for_type()`.
pub fn wp_is_auto_update_enabled_for_type<C: UpgradeDbContext>(ctx: &mut C, kind: &str) -> bool {
    let enabled = !automatic_updater_is_disabled(ctx);
    match kind {
        "plugin" => apply_filters(
            ctx,
            "plugins_auto_update_enabled",
            Value::Bool(enabled),
            &[],
        )
        .to_bool(),
        "theme" => {
            apply_filters(ctx, "themes_auto_update_enabled", Value::Bool(enabled), &[]).to_bool()
        }
        _ => false,
    }
}

/// `wp-admin/includes/update.php::wp_is_auto_update_forced_for_item()`.
pub fn wp_is_auto_update_forced_for_item<C: UpgradeDbContext>(
    ctx: &mut C,
    kind: &str,
    update: Value,
    item: Value,
) -> Value {
    apply_filters(ctx, &format!("auto_update_{kind}"), update, &[item])
}

/// `wp-includes/update.php::wp_clean_update_cache()`.
pub fn wp_clean_update_cache<C: UpgradeDbContext>(ctx: &mut C) -> Result<(), ModelError> {
    let _ = site_transients::delete(ctx, "update_plugins")?;
    let _ = site_transients::delete(ctx, "update_themes")?;
    let _ = site_transients::delete(ctx, "update_core")?;
    Ok(())
}

/// `wp-includes/update.php::wp_get_update_data()`.
pub fn wp_get_update_data<C: UpgradeDbContext>(ctx: &mut C) -> Result<Value, ModelError> {
    let mut plugins_count: i64 = 0;
    let mut themes_count: i64 = 0;
    let mut wordpress_count: i64 = 0;
    let mut translations_count: i64 = 0;

    let can_plugins = ctx.upgrade_current_user_can("update_plugins");
    if can_plugins {
        let up = site_transients::get(ctx, "update_plugins")?;
        if let Some(Value::Array(resp)) = obj_prop(&up, "response") {
            plugins_count = resp.iter().count() as i64;
        }
    }

    let can_themes = ctx.upgrade_current_user_can("update_themes");
    if can_themes {
        let ut = site_transients::get(ctx, "update_themes")?;
        if let Some(Value::Array(resp)) = obj_prop(&ut, "response") {
            themes_count = resp.iter().count() as i64;
        }
    }

    let can_core = ctx.upgrade_current_user_can("update_core");
    if can_core {
        let mut opts = PhpArray::new();
        opts.insert(key("dismissed"), Value::Bool(false));
        if let Value::Array(core_updates) = get_core_updates(ctx, &opts)?
            && let Some(first) = core_updates.get(&Key::Int(0))
        {
            let resp = prop_str(first, "response");
            if resp != "development" && resp != "latest" {
                wordpress_count = 1;
            }
        }
    }

    if (can_core || can_plugins || can_themes)
        && !crate::wp_upgrader::wp_get_translation_updates(ctx)?.is_empty()
    {
        translations_count = 1;
    }

    let total = plugins_count + themes_count + wordpress_count + translations_count;
    let mut counts = PhpArray::new();
    counts.insert(key("plugins"), Value::Int(plugins_count));
    counts.insert(key("themes"), Value::Int(themes_count));
    counts.insert(key("wordpress"), Value::Int(wordpress_count));
    counts.insert(key("translations"), Value::Int(translations_count));
    counts.insert(key("total"), Value::Int(total));

    let mut titles = PhpArray::new();
    let mut title_parts: Vec<String> = Vec::new();
    if wordpress_count > 0 {
        let s = format!("{wordpress_count} WPRS Update");
        titles.insert(key("wordpress"), Value::String(s.as_bytes().to_vec()));
        title_parts.push(s);
    }
    if plugins_count > 0 {
        let s = if plugins_count == 1 {
            "1 Plugin Update".to_owned()
        } else {
            format!("{plugins_count} Plugin Updates")
        };
        titles.insert(key("plugins"), Value::String(s.as_bytes().to_vec()));
        title_parts.push(s);
    }
    if themes_count > 0 {
        let s = if themes_count == 1 {
            "1 Theme Update".to_owned()
        } else {
            format!("{themes_count} Theme Updates")
        };
        titles.insert(key("themes"), Value::String(s.as_bytes().to_vec()));
        title_parts.push(s);
    }
    if translations_count > 0 {
        let s = "Translation Updates".to_owned();
        titles.insert(key("translations"), Value::String(s.as_bytes().to_vec()));
        title_parts.push(s);
    }

    let update_title = title_parts.join(", ");
    let mut update_data = PhpArray::new();
    update_data.insert(key("counts"), Value::Array(counts));
    update_data.insert(key("title"), Value::String(update_title.into_bytes()));

    Ok(apply_filters(
        ctx,
        "wp_get_update_data",
        Value::Array(update_data),
        &[Value::Array(titles)],
    ))
}

/// `wp-includes/update.php::wp_schedule_update_checks()`.
pub fn wp_schedule_update_checks<C: UpgradeDbContext>(ctx: &mut C) -> Result<(), ModelError> {
    if ctx.option_flags().installing {
        return Ok(());
    }
    let mut crons = match wprs_options::get(ctx, "cron", None)? {
        Value::Array(a) => a,
        _ => {
            let mut a = PhpArray::new();
            a.insert(key("version"), Value::Int(2));
            a
        }
    };
    let empty_sig = key("40cd750bba9870f18aada2478b24840a");
    let now = ctx.unix_time().unwrap_or(0);
    let mut changed = false;
    for hook_name in ["wp_version_check", "wp_update_plugins", "wp_update_themes"] {
        let hk = key(hook_name);
        let exists = crons.iter().any(|(_, v)| {
            if let Value::Array(hooks) = v
                && let Some(Value::Array(sigs)) = hooks.get(&hk)
            {
                sigs.get(&empty_sig).is_some()
            } else {
                false
            }
        });
        if !exists {
            let mut entry = PhpArray::new();
            entry.insert(key("schedule"), Value::String(b"twicedaily".to_vec()));
            entry.insert(key("args"), Value::Array(PhpArray::new()));
            entry.insert(key("interval"), Value::Int(43_200));
            let mut at_time = match crons.get(&Key::Int(now)) {
                Some(Value::Array(a)) => a.clone(),
                _ => PhpArray::new(),
            };
            let mut at_hook = match at_time.get(&hk) {
                Some(Value::Array(a)) => a.clone(),
                _ => PhpArray::new(),
            };
            at_hook.insert(empty_sig.clone(), Value::Array(entry));
            at_time.insert(hk, Value::Array(at_hook));
            crons.insert(Key::Int(now), Value::Array(at_time));
            changed = true;
        }
    }
    if changed {
        crons.insert(key("version"), Value::Int(2));
        wprs_options::update(ctx, "cron", Value::Array(crons), &Value::Bool(true))?;
    }
    Ok(())
}

/// `wp-includes/update.php::_maybe_update_themes()` (fresh-cache short-circuit).
pub fn maybe_update_themes<C: UpgradeDbContext>(ctx: &mut C) -> Result<bool, ModelError> {
    let current = site_transients::get(ctx, "update_themes")?;
    if let Some(last_checked) = obj_prop(&current, "last_checked") {
        let now = ctx.unix_time().unwrap_or(0);
        if 12 * 3600 > (now - last_checked.to_int()) {
            return Ok(false);
        }
    }
    Err(ModelError::Unsupported(
        "remote wp_update_themes is disabled offline",
    ))
}

/// `wp-admin/includes/update.php::find_core_auto_update()`.
pub fn find_core_auto_update<C: UpgradeDbContext + wprs_mail::MailContext>(
    ctx: &mut C,
    abspath: &str,
) -> Result<Value, ModelError> {
    let updates = site_transients::get(ctx, "update_core")?;
    let updater = crate::wp_automatic_updater::WpAutomaticUpdater::new(abspath);
    find_core_auto_update_from(&updates, |update| {
        updater.should_update(ctx, "core", update, abspath)
    })
}

/// `wp-includes/update.php::wp_maybe_auto_update()`.
pub fn wp_maybe_auto_update<C: UpgradeDbContext + wprs_mail::MailContext>(
    ctx: &mut C,
    abspath: &str,
) -> Result<bool, ModelError> {
    let mut updater = crate::wp_automatic_updater::WpAutomaticUpdater::new(abspath);
    updater.run(ctx)
}

/// Pure helper for `find_core_auto_update()` over an already-loaded `update_core`
/// transient and a `should_update` predicate.
pub fn find_core_auto_update_from(
    from_api: &Value,
    mut should_update: impl FnMut(&Value) -> Result<bool, ModelError>,
) -> Result<Value, ModelError> {
    let Some(Value::Array(updates)) = obj_prop(from_api, "updates") else {
        return Ok(Value::Bool(false));
    };

    let mut auto_update: Option<Value> = None;
    for (_, update) in updates.iter() {
        if prop_str(update, "response") != "autoupdate" {
            continue;
        }
        if !should_update(update)? {
            continue;
        }
        let take = match &auto_update {
            None => true,
            Some(best) => {
                version_compare_parts(&prop_str(update, "current"), &prop_str(best, "current"))
                    == std::cmp::Ordering::Greater
            }
        };
        if take {
            auto_update = Some(match obj_props(update) {
                Some(props) => Value::Object {
                    class: match update {
                        Value::Object { class, .. } => class.clone(),
                        _ => "stdClass".into(),
                    },
                    properties: props.clone(),
                },
                None => update.clone(),
            });
        }
    }

    Ok(auto_update.unwrap_or(Value::Bool(false)))
}

fn urlencode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(b as char),
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Build the WordPress.org checksums API URL used by `get_core_checksums()`.
pub fn get_core_checksums_url(version: &str, locale: &str, ssl: bool) -> String {
    let scheme = if ssl { "https" } else { "http" };
    format!(
        "{scheme}://api.wordpress.org/core/checksums/1.0/?version={}&locale={}",
        urlencode_component(version),
        urlencode_component(locale),
    )
}

/// Parse the HTTP body returned by the WordPress.org checksums API
/// (`get_core_checksums()`). Returns `Value::Bool(false)` on invalid/error responses.
pub fn parse_core_checksums_response(status_code: i64, body: &str) -> Value {
    if status_code != 200 {
        return Value::Bool(false);
    }
    let trimmed = body.trim();
    let Ok(Value::Array(parsed)) =
        wprs_php::functions_php::json_decode_bytes(trimmed.as_bytes(), true)
    else {
        return Value::Bool(false);
    };
    match parsed.get(&key("checksums")) {
        Some(Value::Array(checksums)) => Value::Array(checksums.clone()),
        _ => Value::Bool(false),
    }
}

/// `wp-admin/includes/update.php::get_core_checksums()`.
/// Offline implementation: WordPress.org external requests are blocked, so this
/// returns `false` (matching `WP_HTTP_BLOCK_EXTERNAL`).
pub fn get_core_checksums(_version: &str, _locale: &str) -> Value {
    Value::Bool(false)
}

fn esc_attr_simple(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            c => out.push(c),
        }
    }
    out
}

fn esc_url_simple(s: &str) -> String {
    s.replace('&', "&#038;")
}

fn append_query_args(base_url: &str, extra: &[(&str, &str)]) -> String {
    let sep = if base_url.contains('?') { '&' } else { '?' };
    let mut out = String::from(base_url);
    for (i, (k, v)) in extra.iter().enumerate() {
        out.push(if i == 0 { sep } else { '&' });
        out.push_str(k);
        out.push('=');
        out.push_str(v);
    }
    out
}

/// Parameters for rendering `wp_plugin_update_row()`.
pub struct PluginUpdateRowArgs<'a> {
    pub file: &'a str,
    pub plugin_name: &'a str,
    pub plugin_uri: &'a str,
    pub admin_base_url: &'a str,
    pub active: bool,
    pub colspan: usize,
    pub can_update_plugins: bool,
    pub compatible_php: bool,
    pub update_php_url: &'a str,
    pub update_nonce_url: &'a str,
}

/// `wp-admin/includes/update.php::wp_plugin_update_row()`.
/// Returns `None` (`false` in PHP) when `$current->response[$file]` is not set,
/// or `Some(html)` when an update row is rendered.
pub fn wp_plugin_update_row_html(
    update_plugins: &Value,
    args: &PluginUpdateRowArgs<'_>,
) -> Option<String> {
    plugin_update_row_html(update_plugins, args, esc_url_simple)
}

pub(crate) fn plugin_update_row_html(
    update_plugins: &Value,
    args: &PluginUpdateRowArgs<'_>,
    mut escape_url: impl FnMut(&str) -> String,
) -> Option<String> {
    let response_map = match obj_prop(update_plugins, "response") {
        Some(Value::Array(arr)) => arr,
        _ => return None,
    };
    let response = response_map.get(&key(args.file))?;
    let properties = obj_props(response).or(match response {
        Value::Array(properties) => Some(properties),
        _ => None,
    })?;
    let present = |name: &str| {
        properties
            .get(&key(name))
            .filter(|v| !matches!(v, Value::Null))
    };
    let has_slug = present("slug").is_some();
    let plugin_slug = arr_or_prop_str(response, if has_slug { "slug" } else { "id" });
    let details_base = if has_slug {
        format!(
            "{}plugin-install.php?tab=plugin-information&plugin={plugin_slug}&section=changelog",
            args.admin_base_url
        )
    } else if present("url").is_some() {
        arr_or_prop_str(response, "url")
    } else {
        args.plugin_uri.to_string()
    };
    let details_url = append_query_args(
        &details_base,
        &[("TB_iframe", "true"), ("width", "600"), ("height", "800")],
    );

    let active_class = if args.active { " active" } else { "" };
    let notice_type = if args.compatible_php {
        "notice-warning"
    } else {
        "notice-error"
    };
    let new_version = arr_or_prop_str(response, "new_version");
    let package = arr_or_prop_str(response, "package");
    let package_empty = package.is_empty() || package == "0";

    let mut html = format!(
        "<tr class=\"plugin-update-tr{active_class}\" id=\"{}\" data-slug=\"{}\" data-plugin=\"{}\"><td colspan=\"{}\" class=\"plugin-update colspanchange\"><div class=\"update-message notice inline {notice_type} notice-alt\"><p>",
        esc_attr_simple(&format!("{plugin_slug}-update")),
        esc_attr_simple(&plugin_slug),
        esc_attr_simple(args.file),
        args.colspan,
    );

    let details_link_attrs = format!(
        "class=\"thickbox open-plugin-details-modal\" aria-label=\"{}\"",
        esc_attr_simple(&format!(
            "View {} version {new_version} details",
            args.plugin_name
        ))
    );
    let details_href = escape_url(&details_url);
    let ver_attr = esc_attr_simple(&new_version);

    if !args.can_update_plugins {
        html.push_str(&format!(
            "There is a new version of {} available. <a href=\"{details_href}\" {details_link_attrs}>View version {ver_attr} details</a>.",
            args.plugin_name
        ));
    } else if package_empty {
        html.push_str(&format!(
            "There is a new version of {} available. <a href=\"{details_href}\" {details_link_attrs}>View version {ver_attr} details</a>. <em>Automatic update is unavailable for this plugin.</em>",
            args.plugin_name
        ));
    } else if args.compatible_php {
        let update_attrs = format!(
            "class=\"update-link\" aria-label=\"{}\"",
            esc_attr_simple(&format!("Update {} now", args.plugin_name))
        );
        html.push_str(&format!(
            "There is a new version of {} available. <a href=\"{details_href}\" {details_link_attrs}>View version {ver_attr} details</a> or <a href=\"{}\" {update_attrs}>update now</a>.",
            args.plugin_name, args.update_nonce_url
        ));
    } else {
        html.push_str(&format!(
            "There is a new version of {} available, but it does not work with your version of PHP. <a href=\"{details_href}\" {details_link_attrs}>View version {ver_attr} details</a> or <a href=\"{}\">learn more about updating PHP</a>.",
            args.plugin_name,
            escape_url(args.update_php_url)
        ));
    }

    html.push_str("</p></div></td></tr>");
    Some(html)
}

/// Parameters for rendering `wp_theme_update_row()`.
pub struct ThemeUpdateRowArgs<'a> {
    pub theme_key: &'a str,
    pub stylesheet: &'a str,
    pub theme_name: &'a str,
    pub admin_base_url: &'a str,
    pub network_allowed: bool,
    pub colspan: usize,
    pub can_update_themes: bool,
    pub can_update_core: bool,
    pub can_update_php: bool,
    pub compatible_wp: bool,
    pub compatible_php: bool,
    pub update_php_url: &'a str,
    pub update_nonce_url: &'a str,
}

fn arr_or_prop_str(val: &Value, name: &str) -> String {
    match val {
        Value::Array(arr) => obj_props(val)
            .unwrap_or(arr)
            .get(&key(name))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default(),
        _ => prop_str(val, name),
    }
}

/// `wp-admin/includes/update.php::wp_theme_update_row()`.
/// Returns `None` (`false` in PHP) when `$current->response[$theme_key]` is not set,
/// or `Some(html)` when an update row is rendered.
pub fn wp_theme_update_row_html(
    update_themes: &Value,
    args: &ThemeUpdateRowArgs<'_>,
) -> Option<String> {
    theme_update_row_html(update_themes, args, esc_url_simple)
}

pub(crate) fn theme_update_row_html(
    update_themes: &Value,
    args: &ThemeUpdateRowArgs<'_>,
    mut escape_url: impl FnMut(&str) -> String,
) -> Option<String> {
    let response_map = match obj_prop(update_themes, "response") {
        Some(Value::Array(arr)) => arr,
        _ => return None,
    };
    let response = response_map.get(&key(args.theme_key))?;
    let resp_url = arr_or_prop_str(response, "url");
    let new_version = arr_or_prop_str(response, "new_version");
    let package = arr_or_prop_str(response, "package");
    let package_empty = package.is_empty() || package == "0";

    let details_url = append_query_args(
        &resp_url,
        &[("TB_iframe", "true"), ("width", "1024"), ("height", "800")],
    );
    let active = if args.network_allowed { " active" } else { "" };

    let mut html = format!(
        "<tr class=\"plugin-update-tr{active}\" id=\"{}\" data-slug=\"{}\"><td colspan=\"{}\" class=\"plugin-update colspanchange\"><div class=\"update-message notice inline notice-warning notice-alt\"><p>",
        esc_attr_simple(&format!("{}-update", args.stylesheet)),
        esc_attr_simple(args.stylesheet),
        args.colspan,
    );

    let details_link_attrs = format!(
        "class=\"thickbox open-plugin-details-modal\" aria-label=\"{}\"",
        esc_attr_simple(&format!(
            "View {} version {new_version} details",
            args.theme_name
        ))
    );
    let details_href = escape_url(&details_url);
    let update_core_url = format!("{}update-core.php", args.admin_base_url);
    let php_url = escape_url(args.update_php_url);

    if args.compatible_wp && args.compatible_php {
        if !args.can_update_themes {
            html.push_str(&format!(
                "There is a new version of {} available. <a href=\"{details_href}\" {details_link_attrs}>View version {new_version} details</a>.",
                args.theme_name
            ));
        } else if package_empty {
            html.push_str(&format!(
                "There is a new version of {} available. <a href=\"{details_href}\" {details_link_attrs}>View version {new_version} details</a>. <em>Automatic update is unavailable for this theme.</em>",
                args.theme_name
            ));
        } else {
            let update_attrs = format!(
                "class=\"update-link\" aria-label=\"{}\"",
                esc_attr_simple(&format!("Update {} now", args.theme_name))
            );
            html.push_str(&format!(
                "There is a new version of {} available. <a href=\"{details_href}\" {details_link_attrs}>View version {new_version} details</a> or <a href=\"{}\" {update_attrs}>update now</a>.",
                args.theme_name, args.update_nonce_url
            ));
        }
    } else if !args.compatible_wp && !args.compatible_php {
        html.push_str(&format!(
            "There is a new version of {} available, but it does not work with your versions of WPRS and PHP.",
            args.theme_name
        ));
        if args.can_update_core && args.can_update_php {
            html.push_str(&format!(
                " <a href=\"{update_core_url}\">Please update WPRS</a>, and then <a href=\"{php_url}\">learn more about updating PHP</a>."
            ));
        } else if args.can_update_core {
            html.push_str(&format!(
                " <a href=\"{update_core_url}\">Please update WPRS</a>."
            ));
        } else if args.can_update_php {
            html.push_str(&format!(
                " <a href=\"{php_url}\">Learn more about updating PHP</a>."
            ));
        }
    } else if !args.compatible_wp {
        html.push_str(&format!(
            "There is a new version of {} available, but it does not work with your version of WPRS.",
            args.theme_name
        ));
        if args.can_update_core {
            html.push_str(&format!(
                " <a href=\"{update_core_url}\">Please update WPRS</a>."
            ));
        }
    } else if !args.compatible_php {
        html.push_str(&format!(
            "There is a new version of {} available, but it does not work with your version of PHP.",
            args.theme_name
        ));
        if args.can_update_php {
            html.push_str(&format!(
                " <a href=\"{php_url}\">Learn more about updating PHP</a>."
            ));
        }
    }

    html.push_str("</p></div></td></tr>");
    Some(html)
}

// ============================================================================
// WordPress 7.2 Granular Per-Package Translation Updates
// (wp-includes/update.php + wp-admin/includes/update.php + update-core.php)
// ============================================================================

/// Display data for one row in `update-core.php`'s granular Translations table (`@since 7.2.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationUpdateRow {
    pub checked: bool,
    pub deferred: bool,
    pub id: String,
    pub language: String,
    pub language_code: String,
    pub name: String,
    pub slug: String,
    pub update_type: String,
    pub version: String,
}

/// `wp-includes/update.php::wp_get_translation_update_id( $update )` (`@since 7.2.0`).
///
/// Computes `md5( wp_json_encode( [ 'type', 'slug', 'language', 'version' ] ) )`.
pub fn wp_get_translation_update_id(update: &Value) -> String {
    let update_type = arr_or_prop_str(update, "type");
    let slug = arr_or_prop_str(update, "slug");
    let language = arr_or_prop_str(update, "language");
    let version = arr_or_prop_str(update, "version");
    let json = serde_json::json!({
        "type": update_type,
        "slug": slug,
        "language": language,
        "version": version,
    })
    .to_string();
    md5_hex(json.as_bytes())
}

/// `wp-includes/update.php::wp_get_translation_updates_by_id( $updates = null )` (`@since 7.2.0`).
///
/// Returns `(id, update_value)` pairs preserving the order of available translation updates.
pub fn wp_get_translation_updates_by_id<C: UpgradeDbContext>(
    ctx: &mut C,
    updates: Option<&[Value]>,
) -> Result<Vec<(String, Value)>, ModelError> {
    let owned: Vec<Value>;
    let list: &[Value] = match updates {
        Some(slice) => slice,
        None => {
            owned = crate::wp_upgrader::wp_get_translation_updates(ctx)?;
            &owned
        }
    };
    let mut keyed = Vec::with_capacity(list.len());
    let mut seen = BTreeSet::new();
    for item in list {
        let id = wp_get_translation_update_id(item);
        if seen.insert(id.clone()) {
            keyed.push((id, item.clone()));
        } else if let Some(slot) = keyed.iter_mut().find(|(k, _)| k == &id) {
            slot.1 = item.clone();
        }
    }
    Ok(keyed)
}

/// Parses a stored `deferred_translation_updates` option value into a map keyed by update ID.
pub fn parse_deferred_translation_updates(
    stored: &Value,
    filter_to: Option<&[Value]>,
) -> BTreeMap<String, PhpArray> {
    let Value::Array(stored_arr) = stored else {
        return BTreeMap::new();
    };

    let mut deferred = BTreeMap::new();
    for (_, entry) in stored_arr.iter() {
        if !matches!(entry, Value::Array(_) | Value::Object { .. }) {
            continue;
        }
        let mut normalized = PhpArray::new();
        normalized.insert(
            key("type"),
            Value::String(arr_or_prop_str(entry, "type").into_bytes()),
        );
        normalized.insert(
            key("slug"),
            Value::String(arr_or_prop_str(entry, "slug").into_bytes()),
        );
        normalized.insert(
            key("language"),
            Value::String(arr_or_prop_str(entry, "language").into_bytes()),
        );
        normalized.insert(
            key("version"),
            Value::String(arr_or_prop_str(entry, "version").into_bytes()),
        );
        let id = wp_get_translation_update_id(&Value::Array(normalized.clone()));
        deferred.insert(id, normalized);
    }

    if let Some(available) = filter_to {
        let valid_ids: BTreeSet<String> =
            available.iter().map(wp_get_translation_update_id).collect();
        deferred.retain(|id, _| valid_ids.contains(id));
    }

    deferred
}

/// Encodes a list of deferred translation update values into the `deferred_translation_updates`
/// option format (`array<id, array{type, slug, language, version}>`).
pub fn encode_deferred_translation_updates(updates: &[Value]) -> PhpArray {
    let mut out = PhpArray::new();
    for update in updates {
        let mut entry = PhpArray::new();
        entry.insert(
            key("type"),
            Value::String(arr_or_prop_str(update, "type").into_bytes()),
        );
        entry.insert(
            key("slug"),
            Value::String(arr_or_prop_str(update, "slug").into_bytes()),
        );
        entry.insert(
            key("language"),
            Value::String(arr_or_prop_str(update, "language").into_bytes()),
        );
        entry.insert(
            key("version"),
            Value::String(arr_or_prop_str(update, "version").into_bytes()),
        );
        let id = wp_get_translation_update_id(&Value::Array(entry.clone()));
        out.insert(key(&id), Value::Array(entry));
    }
    out
}

/// `wp-includes/update.php::wp_get_deferred_translation_updates( $updates = null )` (`@since 7.2.0`).
pub fn wp_get_deferred_translation_updates<C: UpgradeDbContext>(
    ctx: &mut C,
    updates: Option<&[Value]>,
) -> Result<BTreeMap<String, PhpArray>, ModelError> {
    let stored = wprs_options::get(
        ctx,
        "deferred_translation_updates",
        Some(Value::Array(PhpArray::new())),
    )?;
    Ok(parse_deferred_translation_updates(&stored, updates))
}

/// `wp-includes/update.php::wp_is_translation_update_deferred( $update, $deferred_updates = null )` (`@since 7.2.0`).
pub fn wp_is_translation_update_deferred<C: UpgradeDbContext>(
    ctx: &mut C,
    update: &Value,
    deferred_updates: Option<&BTreeMap<String, PhpArray>>,
) -> Result<bool, ModelError> {
    let id = wp_get_translation_update_id(update);
    match deferred_updates {
        Some(map) => Ok(map.contains_key(&id)),
        None => Ok(wp_get_deferred_translation_updates(ctx, None)?.contains_key(&id)),
    }
}

/// `wp-includes/update.php::wp_set_deferred_translation_updates( $updates )` (`@since 7.2.0`).
pub fn wp_set_deferred_translation_updates<C: UpgradeDbContext>(
    ctx: &mut C,
    updates: &[Value],
) -> Result<(), ModelError> {
    let encoded = encode_deferred_translation_updates(updates);
    if encoded.is_empty() {
        let _ = wprs_options::delete(ctx, "deferred_translation_updates")?;
        return Ok(());
    }
    let _ = wprs_options::update(
        ctx,
        "deferred_translation_updates",
        Value::Array(encoded),
        &Value::Null,
    )?;
    Ok(())
}

/// `wp-admin/includes/update.php::wp_get_translation_update_plugin_names()` (`@since 7.2.0`).
///
/// Builds a lookup table mapping plugin file, basename (without `.php`), directory name,
/// and update transient slug to each plugin's human-readable `Name`.
pub fn wp_get_translation_update_plugin_names<C: UpgradeDbContext>(
    ctx: &mut C,
    plugin_dir: &str,
) -> Result<BTreeMap<String, String>, ModelError> {
    let mut plugin_names = BTreeMap::new();
    let all_plugins_php = if !plugin_dir.is_empty() {
        crate::plugin::get_plugins(ctx, "", plugin_dir, "")
    } else {
        PhpArray::new()
    };

    let mut all_plugins: BTreeMap<String, String> = BTreeMap::new();
    for (k, val) in all_plugins_php.iter() {
        let plugin_file = match k {
            Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            Key::Int(n) => n.to_string(),
        };
        let name = arr_or_prop_str(val, "Name");
        if !name.is_empty() {
            all_plugins.insert(plugin_file, name);
        }
    }

    // Pass 1: main file basename (least reliable).
    for (plugin_file, name) in &all_plugins {
        let file_only = plugin_file.rsplit('/').next().unwrap_or(plugin_file);
        let stem = file_only.strip_suffix(".php").unwrap_or(file_only);
        plugin_names.insert(stem.to_owned(), name.clone());
    }

    // Pass 2: full plugin file and directory name.
    for (plugin_file, name) in &all_plugins {
        plugin_names.insert(plugin_file.clone(), name.clone());
        if let Some((dir, _)) = plugin_file.rsplit_once('/')
            && !dir.is_empty()
            && dir != "."
        {
            plugin_names.insert(dir.to_owned(), name.clone());
        }
    }

    // Pass 3: slugs from update_plugins site transient (most reliable).
    let plugin_update = site_transients::get(ctx, "update_plugins")?;
    for section in ["response", "no_update"] {
        if let Some(Value::Array(entries)) = obj_prop(&plugin_update, section) {
            for (k, data) in entries.iter() {
                let plugin_file = match k {
                    Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    Key::Int(n) => n.to_string(),
                };
                let slug = arr_or_prop_str(data, "slug");
                if !slug.is_empty()
                    && let Some(name) = all_plugins.get(&plugin_file)
                {
                    plugin_names.insert(slug, name.clone());
                }
            }
        }
    }

    Ok(plugin_names)
}

/// `wp-admin/includes/update.php::wp_get_translation_update_name( $update, $plugin_names = null )` (`@since 7.2.0`).
pub fn wp_get_translation_update_name<C: UpgradeDbContext>(
    ctx: &mut C,
    update: &Value,
    plugin_names: Option<&BTreeMap<String, String>>,
    plugin_dir: &str,
) -> Result<String, ModelError> {
    let update_type = arr_or_prop_str(update, "type");
    let slug = arr_or_prop_str(update, "slug");
    match update_type.as_str() {
        "core" => Ok("WordPress".to_owned()),
        "theme" => {
            if let Some((name, _, _, exists)) = ctx.upgrade_theme_info(&slug)
                && exists
                && !name.is_empty()
            {
                return Ok(name);
            }
            Ok(slug)
        }
        "plugin" => {
            if let Some(names) = plugin_names {
                if let Some(name) = names.get(&slug).filter(|n| !n.is_empty()) {
                    return Ok(name.clone());
                }
                return Ok(slug);
            }
            let computed = wp_get_translation_update_plugin_names(ctx, plugin_dir)?;
            if let Some(name) = computed.get(&slug).filter(|n| !n.is_empty()) {
                return Ok(name.clone());
            }
            Ok(slug)
        }
        _ => Ok(slug),
    }
}

/// Formats a locale display label from an `available_translations` site transient value.
pub fn format_translation_update_language(available_translations: &Value, locale: &str) -> String {
    if let Value::Array(map) = available_translations
        && let Some(entry) = map.get(&key(locale))
    {
        let native = arr_or_prop_str(entry, "native_name");
        if !native.is_empty() {
            return format!("{native} ({locale})");
        }
    }
    locale.to_owned()
}

/// `wp-admin/includes/update.php::wp_get_translation_update_language( $locale )` (`@since 7.2.0`).
pub fn wp_get_translation_update_language<C: UpgradeDbContext>(
    ctx: &mut C,
    locale: &str,
) -> Result<String, ModelError> {
    let translations = site_transients::get(ctx, "available_translations")?;
    Ok(format_translation_update_language(&translations, locale))
}

/// `wp-admin/includes/update.php::wp_get_translation_update_data()` (`@since 7.2.0`).
pub fn wp_get_translation_update_data<C: UpgradeDbContext>(
    ctx: &mut C,
    plugin_dir: &str,
) -> Result<Vec<TranslationUpdateRow>, ModelError> {
    let available = crate::wp_upgrader::wp_get_translation_updates(ctx)?;
    let deferred_map = wp_get_deferred_translation_updates(ctx, Some(&available))?;
    let available_translations = site_transients::get(ctx, "available_translations")?;
    let mut plugin_names: Option<BTreeMap<String, String>> = None;
    let mut rows = Vec::with_capacity(available.len());

    for update in &available {
        let id = wp_get_translation_update_id(update);
        let language_code = arr_or_prop_str(update, "language");
        let update_type = arr_or_prop_str(update, "type");
        let slug = arr_or_prop_str(update, "slug");
        let version = arr_or_prop_str(update, "version");
        let deferred = deferred_map.contains_key(&id);

        if update_type == "plugin" && plugin_names.is_none() {
            plugin_names = Some(wp_get_translation_update_plugin_names(ctx, plugin_dir)?);
        }
        let name = wp_get_translation_update_name(ctx, update, plugin_names.as_ref(), plugin_dir)?;
        let language = format_translation_update_language(&available_translations, &language_code);

        rows.push(TranslationUpdateRow {
            checked: !deferred,
            deferred,
            id,
            language,
            language_code,
            name,
            slug,
            update_type,
            version,
        });
    }

    Ok(rows)
}

/// Keyed list of `(translation_update_id, update_value)` entries in order.
pub type KeyedTranslationUpdates = Vec<(String, Value)>;

/// Pure selection & deferral processor returning `None` (no valid IDs in form, deferrals
/// untouched) or `Some((selected_updates, next_deferred_updates))`.
pub fn compute_translation_update_selection(
    available_by_id: &[(String, Value)],
    current_deferred: &BTreeMap<String, PhpArray>,
    translation_update_ids: &[String],
    selected_translation_update_ids: &[String],
) -> Option<(KeyedTranslationUpdates, Vec<Value>)> {
    if translation_update_ids.is_empty() {
        return None;
    }

    let form_set: BTreeSet<&str> = translation_update_ids.iter().map(String::as_str).collect();
    let in_form: Vec<(String, Value)> = available_by_id
        .iter()
        .filter(|(id, _)| form_set.contains(id.as_str()))
        .cloned()
        .collect();

    if in_form.is_empty() {
        return None;
    }

    let selected_set: BTreeSet<&str> = selected_translation_update_ids
        .iter()
        .map(String::as_str)
        .collect();

    let mut selected = Vec::new();
    let mut next_deferred: Vec<Value> = Vec::new();
    let mut deferred_ids = BTreeSet::new();

    // Keep previously deferred updates that are still available and were NOT in this form.
    for (id, item) in available_by_id {
        if current_deferred.contains_key(id)
            && !form_set.contains(id.as_str())
            && deferred_ids.insert(id.clone())
        {
            next_deferred.push(item.clone());
        }
    }

    for (id, item) in in_form {
        if selected_set.contains(id.as_str()) {
            selected.push((id, item));
        } else if deferred_ids.insert(id) {
            next_deferred.push(item);
        }
    }

    Some((selected, next_deferred))
}

/// `wp-admin/includes/update.php::wp_process_translation_update_selection()` (`@since 7.2.0`).
///
/// Returns `Ok(None)` when the form contains no currently available updates (PHP `false`),
/// `Ok(Some(vec![]))` when all updates in the form were unchecked/deferred, or
/// `Ok(Some(selected))` with the selected updates keyed by ID.
pub fn wp_process_translation_update_selection<C: UpgradeDbContext>(
    ctx: &mut C,
    translation_update_ids: &[String],
    selected_translation_update_ids: &[String],
) -> Result<Option<Vec<(String, Value)>>, ModelError> {
    if translation_update_ids.is_empty() {
        return Ok(None);
    }

    let current_by_id = wp_get_translation_updates_by_id(ctx, None)?;
    let current_deferred = wp_get_deferred_translation_updates(ctx, None)?;

    let Some((selected, next_deferred)) = compute_translation_update_selection(
        &current_by_id,
        &current_deferred,
        translation_update_ids,
        selected_translation_update_ids,
    ) else {
        return Ok(None);
    };

    wp_set_deferred_translation_updates(ctx, &next_deferred)?;
    Ok(Some(selected))
}

/// Renders WordPress 7.2's granular `list_translation_updates()` section on `update-core.php`.
///
/// Lists every available translation package line-by-line with Select All header/footer
/// checkboxes, per-package checkboxes, package name, type attribute, language/locale,
/// version, and deferred status notice.
pub fn render_translation_updates_section(
    rows: &[TranslationUpdateRow],
    nonce_field_html: &str,
    locale: &str,
) -> String {
    if rows.is_empty() {
        if !locale.is_empty() && locale != "en_US" {
            return "<h2>Translations</h2><p>Your translations are all up to date.</p>".to_owned();
        }
        return String::new();
    }

    let count = rows.len();
    let all_checked = rows.iter().all(|r| r.checked);
    let all_checked_attr = if all_checked {
        " checked='checked'"
    } else {
        ""
    };

    let mut out = String::with_capacity(1024 + rows.len() * 400);
    out.push_str(&format!(
        "<h2>Translations <span class=\"count\">({count})</span></h2>\n\
         <form method=\"post\" action=\"update-core.php?action=do-translation-upgrade\" name=\"upgrade-translations\" class=\"upgrade\">\n\
         <p>The following translation updates are available. Leave any translation updates unchecked if you want to install them later, then click &#8220;Update Translations&#8221;.</p>\n\
         <p>Translation updates you leave unchecked will remain available until you select them.</p>\n\
         {nonce_field_html}\n\
         <p><input id=\"upgrade-translations\" class=\"button\" type=\"submit\" value=\"Update Translations\" name=\"upgrade\" /></p>\n\
         <table class=\"widefat updates-table\" id=\"update-translations-table\">\n\
         <thead>\n\
         <tr>\n\
         <td class=\"manage-column check-column\"><input type=\"checkbox\" id=\"translations-select-all\"{all_checked_attr} /></td>\n\
         <td class=\"manage-column\"><label for=\"translations-select-all\">Select All</label></td>\n\
         </tr>\n\
         </thead>\n\
         <tbody class=\"plugins\">\n"
    ));

    for row in rows {
        let checkbox_id = format!("checkbox_{}", md5_hex(row.id.as_bytes()));
        let checked_attr = if row.checked {
            " checked='checked'"
        } else {
            ""
        };
        let id_esc = esc_attr_simple(&row.id);
        let name_esc = esc_attr_simple(&row.name);
        let lang_esc = esc_attr_simple(&row.language);
        let ver_esc = esc_attr_simple(&row.version);
        let type_esc = esc_attr_simple(&row.update_type);
        let slug_esc = esc_attr_simple(&row.slug);
        let deferred_note = if row.deferred {
            " This translation update will remain available until you select it."
        } else {
            ""
        };
        out.push_str(&format!(
            "<tr data-type=\"{type_esc}\" data-slug=\"{slug_esc}\">\n\
             <td class=\"check-column\">\n\
             <input type=\"hidden\" name=\"translations[]\" value=\"{id_esc}\" />\n\
             <input type=\"checkbox\" name=\"checked[]\" id=\"{checkbox_id}\" value=\"{id_esc}\"{checked_attr} />\n\
             <label for=\"{checkbox_id}\"><span class=\"screen-reader-text\">Select the translation update for {name_esc} in {lang_esc}</span></label>\n\
             </td>\n\
             <td class=\"plugin-title\"><p><strong>{name_esc}</strong> {lang_esc} translation is available for version {ver_esc}.{deferred_note}</p></td>\n\
             </tr>\n"
        ));
    }

    out.push_str(&format!(
        "</tbody>\n\
         <tfoot>\n\
         <tr>\n\
         <td class=\"manage-column check-column\"><input type=\"checkbox\" id=\"translations-select-all-2\"{all_checked_attr} /></td>\n\
         <td class=\"manage-column\"><label for=\"translations-select-all-2\">Select All</label></td>\n\
         </tr>\n\
         </tfoot>\n\
         </table>\n\
         <p><input id=\"upgrade-translations-2\" class=\"button\" type=\"submit\" value=\"Update Translations\" name=\"upgrade\" /></p>\n\
         </form>"
    ));
    out
}

/// `wp-admin/includes/update.php::wp_get_auto_update_message( $type = '' )` (`@since 7.2.0`).
///
/// Returns an explanatory message when automatic updates cannot run for `update_type`
/// (`""`, `"plugin"`, or `"theme"`) because filesystem credentials are required or
/// the directory is under version control, or falls back to the scheduled next-run text.
pub fn wp_get_auto_update_message_for_type(
    _update_type: &str,
    needs_credentials: bool,
    is_vcs_checkout: bool,
    can_view_site_health: bool,
    site_health_url: &str,
    next_scheduled_human_diff: Option<&str>,
) -> String {
    let mut message = if needs_credentials {
        "Automatic update will not run because WordPress needs FTP credentials to update files."
            .to_owned()
    } else if is_vcs_checkout {
        "Automatic update will not run because this site appears to be under version control."
            .to_owned()
    } else {
        String::new()
    };

    if !message.is_empty() {
        if can_view_site_health {
            message.push_str(&format!(
                " <a href=\"{}\">Learn more in Site Health</a>.",
                esc_url_simple(site_health_url)
            ));
        }
        return message;
    }

    match next_scheduled_human_diff {
        Some(diff) if !diff.is_empty() => format!("Automatic update scheduled in {diff}."),
        _ => "Automatic update scheduled.".to_owned(),
    }
}

#[cfg(test)]
mod wp72_translation_tests {
    use super::*;

    fn make_tr(t: &str, slug: &str, lang: &str, ver: &str) -> Value {
        let mut props = PhpArray::new();
        props.insert(key("type"), Value::String(t.as_bytes().to_vec()));
        props.insert(key("slug"), Value::String(slug.as_bytes().to_vec()));
        props.insert(key("language"), Value::String(lang.as_bytes().to_vec()));
        props.insert(key("version"), Value::String(ver.as_bytes().to_vec()));
        Value::Object {
            class: "stdClass".into(),
            properties: props,
        }
    }

    #[test]
    fn translation_update_id_is_stable_md5() {
        let a = make_tr("core", "default", "fr_FR", "7.2");
        let b = make_tr("core", "default", "fr_FR", "7.2");
        let c = make_tr("plugin", "akismet", "fr_FR", "5.3.2");
        assert_eq!(
            wp_get_translation_update_id(&a),
            wp_get_translation_update_id(&b)
        );
        assert_eq!(wp_get_translation_update_id(&a).len(), 32);
        assert_ne!(
            wp_get_translation_update_id(&a),
            wp_get_translation_update_id(&c)
        );
    }

    #[test]
    fn selection_and_deferral_semantics_match_wp_7_2() {
        let core_fr = make_tr("core", "default", "fr_FR", "7.2");
        let plugin_de = make_tr("plugin", "akismet", "de_DE", "5.3.2");
        let theme_es = make_tr("theme", "twentytwentyfive", "es_ES", "1.1");
        let id_core = wp_get_translation_update_id(&core_fr);
        let id_plugin = wp_get_translation_update_id(&plugin_de);
        let id_theme = wp_get_translation_update_id(&theme_es);

        let available = vec![
            (id_core.clone(), core_fr.clone()),
            (id_plugin.clone(), plugin_de.clone()),
            (id_theme.clone(), theme_es.clone()),
        ];
        // theme_es was previously deferred and not submitted in this form.
        let deferred_val = Value::Array(encode_deferred_translation_updates(&[theme_es]));
        let deferred_map = parse_deferred_translation_updates(&deferred_val, None);

        let (selected, next_deferred) = compute_translation_update_selection(
            &available,
            &deferred_map,
            &[id_core.clone(), id_plugin.clone()],
            std::slice::from_ref(&id_core),
        )
        .expect("valid selection");

        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].0, id_core);

        let next_ids: BTreeSet<String> = next_deferred
            .iter()
            .map(wp_get_translation_update_id)
            .collect();
        assert!(next_ids.contains(&id_plugin));
        assert!(next_ids.contains(&id_theme));
        assert!(!next_ids.contains(&id_core));
    }

    #[test]
    fn render_translation_updates_lists_individual_packages_with_checkboxes() {
        let rows = vec![
            TranslationUpdateRow {
                checked: true,
                deferred: false,
                id: "id_core_fr".into(),
                language: "Français (fr_FR)".into(),
                language_code: "fr_FR".into(),
                name: "WordPress".into(),
                slug: "default".into(),
                update_type: "core".into(),
                version: "7.2".into(),
            },
            TranslationUpdateRow {
                checked: false,
                deferred: true,
                id: "id_plugin_de".into(),
                language: "Deutsch (de_DE)".into(),
                language_code: "de_DE".into(),
                name: "Akismet Anti-spam".into(),
                slug: "akismet".into(),
                update_type: "plugin".into(),
                version: "5.3.2".into(),
            },
        ];

        let html = render_translation_updates_section(
            &rows,
            "<input type=\"hidden\" id=\"_wpnonce\" name=\"_wpnonce\" value=\"abc\" />",
            "en_US",
        );
        assert!(html.contains("<h2>Translations <span class=\"count\">(2)</span></h2>"));
        assert!(html.contains("id=\"update-translations-table\""));
        assert!(html.contains("id=\"translations-select-all\""));
        assert!(html.contains("name=\"translations[]\" value=\"id_core_fr\""));
        assert!(html.contains("name=\"checked[]\""));
        assert!(html.contains(
            "<strong>WordPress</strong> Français (fr_FR) translation is available for version 7.2."
        ));
        assert!(html.contains("<strong>Akismet Anti-spam</strong> Deutsch (de_DE) translation is available for version 5.3.2. This translation update will remain available until you select it."));
        assert!(html.contains("data-type=\"core\""));
        assert!(html.contains("data-type=\"plugin\""));
        // Because second row is unchecked, select-all must NOT be checked
        assert!(!html.contains("id=\"translations-select-all\" checked='checked'"));
    }

    #[test]
    fn auto_update_message_reports_vcs_and_credentials_in_wp_7_2() {
        let vcs = wp_get_auto_update_message_for_type(
            "plugin",
            false,
            true,
            true,
            "https://example.com/wp-admin/site-health.php",
            Some("2 hours"),
        );
        assert!(vcs.contains("version control"));
        assert!(vcs.contains("Learn more in Site Health"));

        let ftp = wp_get_auto_update_message_for_type(
            "theme",
            true,
            false,
            false,
            "https://example.com/wp-admin/site-health.php",
            None,
        );
        assert!(ftp.contains("FTP credentials"));
        assert!(!ftp.contains("Site Health"));

        let sched =
            wp_get_auto_update_message_for_type("", false, false, true, "", Some("3 hours"));
        assert_eq!(sched, "Automatic update scheduled in 3 hours.");
    }
}
