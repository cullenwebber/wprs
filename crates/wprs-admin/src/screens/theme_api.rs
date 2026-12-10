//! Ports of `wp-admin/includes/theme.php`: theme administration API functions
//! and hooks (`delete_theme`, `get_page_templates`,
//! `_get_template_edit_filename`, `theme_update_available`,
//! `get_theme_update_available`, `get_theme_feature_list`, `themes_api`,
//! `wp_prepare_themes_for_js`, `customize_themes_print_templates`,
//! `is_theme_paused`, `wp_get_theme_error`, `resume_theme`,
//! `paused_themes_notice`).

use crate::Ctx;
use crate::admin::page::{esc_attr, esc_html, esc_url, lossy, nonce};
use crate::wp_theme::{WpTheme, wp_get_theme, wp_get_themes};
use std::collections::BTreeSet;
use std::path::Path;
use wprs_formatting::query_arg::{
    add_query_arg, urlencode, wp_admin_notice, wp_update_php_annotation,
};
use wprs_php::{Key, PhpArray, Value};

const WP_VERSION: &str = "7.2";
const PHP_VERSION: &str = "8.4.28";

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn sval(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn wp_error(code: &str, message: &str, data: Option<Value>) -> Value {
    let mut errors = PhpArray::new();
    let mut msgs = PhpArray::new();
    msgs.insert(Key::Int(0), sval(message));
    errors.insert(key(code), Value::Array(msgs));

    let mut error_data = PhpArray::new();
    if let Some(d) = data {
        error_data.insert(key(code), d);
    }

    let mut props = PhpArray::new();
    props.insert(key("errors"), Value::Array(errors));
    props.insert(key("error_data"), Value::Array(error_data));
    props.insert(key("additional_data"), Value::Array(PhpArray::new()));

    Value::Object {
        class: "WP_Error".to_string(),
        properties: props,
    }
}

fn is_wp_error(v: &Value) -> bool {
    matches!(v, Value::Object { class, .. } if class == "WP_Error")
}

/// Capabilities snapshot for admin theme functions.
#[derive(Debug, Default, Clone)]
pub(crate) struct ThemeAdminCaps {
    pub caps: BTreeSet<String>,
}

impl ThemeAdminCaps {
    pub(crate) fn from_list<'a>(iter: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            caps: iter.into_iter().map(str::to_owned).collect(),
        }
    }

    pub(crate) fn can(&self, cap: &str) -> bool {
        self.caps.contains(cap)
    }
}

/// `wp-admin/includes/theme.php::_get_template_edit_filename( $fullpath, $containingfolder )`.
///
/// Tidies a filename for URL display by the theme file editor:
/// `str_replace( dirname( $containingfolder, 2 ), '', $fullpath )`.
pub(crate) fn _get_template_edit_filename(fullpath: &str, containingfolder: &str) -> String {
    let dir2 = php_dirname(containingfolder, 2);
    if dir2.is_empty() {
        return fullpath.to_string();
    }
    fullpath.replace(&dir2, "")
}

/// PHP `dirname( $path, $levels )` for POSIX paths.
fn php_dirname(path: &str, levels: usize) -> String {
    if path.is_empty() {
        return String::new();
    }
    let mut cur = path.to_string();
    for _ in 0..levels {
        // Trim trailing slashes unless the entire string is slashes.
        let trimmed = cur.trim_end_matches('/');
        if trimmed.is_empty() {
            cur = "/".to_string();
            continue;
        }
        match trimmed.rfind('/') {
            None => cur = ".".to_string(),
            Some(0) => cur = "/".to_string(),
            Some(pos) => {
                let prefix = trimmed[..pos].trim_end_matches('/');
                if prefix.is_empty() {
                    cur = "/".to_string();
                } else {
                    cur = prefix.to_string();
                }
            }
        }
    }
    cur
}

/// `wp-admin/includes/theme.php::get_page_templates( $post = null, $post_type = 'page' )`.
///
/// Returns an associative array of `template_name => template_file` (the
/// `array_flip` of `wp_get_theme()->get_page_templates( $post, $post_type )`).
pub(crate) fn get_page_templates(
    ctx: &mut Ctx,
    post: Value,
    post_type: &str,
) -> Result<PhpArray, String> {
    let pt = if post_type.is_empty() {
        "page"
    } else {
        post_type
    };
    let theme = wp_get_theme(ctx, b"")?;
    let mut templates = PhpArray::new();

    if theme.is_block_theme() && matches!(pt, "post" | "page" | "attachment") {
        let block_templates = wprs_theme::block_templates::get_block_templates(
            ctx,
            &wprs_theme::block_templates::TemplateQuery::default(),
            "wp_template",
        )
        .map_err(|e| e.to_string())?;
        for t in block_templates {
            if !t.is_custom
                || t.post_types
                    .as_ref()
                    .is_some_and(|types| !types.iter().any(|x| x == pt))
            {
                continue;
            }
            templates.insert(key(&t.slug), sval(&t.title));
        }
    }

    // Apply `theme_{$post_type}_templates` and `theme_templates` filters just
    // like WP_Theme::get_page_templates().
    let theme_val = Value::Null;
    let filtered = wprs_hooks::apply_filters(
        ctx,
        &format!("theme_{pt}_templates"),
        Value::Array(templates),
        &[theme_val.clone(), post.clone(), sval(pt)],
    );
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "theme_templates",
        filtered,
        &[theme_val, post, sval(pt)],
    );

    // array_flip()
    let mut flipped = PhpArray::new();
    if let Value::Array(arr) = filtered {
        for (k, v) in arr.iter() {
            let new_key = match v {
                Value::Int(i) => Key::Int(*i),
                Value::String(b) => Key::from_bytes(b.clone()),
                _ => continue,
            };
            let new_val = match k {
                Key::Int(i) => Value::Int(*i),
                Key::String(b) => Value::String(b.clone()),
            };
            flipped.insert(new_key, new_val);
        }
    }
    Ok(flipped)
}

/// `wp-admin/includes/theme.php::get_theme_update_available( $theme )`.
///
/// Returns `Value::Bool(false)` if the user lacks `update_themes` or `$theme`
/// is `None`; otherwise returns `Value::String(...)` (empty string when no
/// update is available, or the HTML update notice string).
pub(crate) fn get_theme_update_available(
    ctx: &mut Ctx,
    theme: Option<&WpTheme>,
    can_update_themes: bool,
) -> Result<Value, String> {
    if !can_update_themes {
        return Ok(Value::Bool(false));
    }
    let Some(theme) = theme else {
        return Ok(Value::Bool(false));
    };

    let themes_update =
        wprs_options::site_transients::get(ctx, "update_themes").map_err(|e| e.to_string())?;
    let stylesheet = String::from_utf8_lossy(theme.get_stylesheet()).into_owned();

    let update_entry = crate::admin::themes::stored_object(&themes_update)
        .and_then(|(_, props)| props.get(&key("response")).cloned())
        .and_then(|resp| match resp {
            Value::Array(map) => map.get(&key(&stylesheet)).cloned(),
            _ => None,
        });

    let Some(Value::Array(update)) = update_entry else {
        return Ok(sval(""));
    };

    let theme_name = match theme.display(ctx, "Name", true)? {
        Value::String(b) => lossy(&b),
        _ => stylesheet.clone(),
    };
    let update_url_raw = update
        .get(&key("url"))
        .map(|v| lossy(&v.to_string_bytes()))
        .unwrap_or_default();
    let new_version = update
        .get(&key("new_version"))
        .map(|v| lossy(&v.to_string_bytes()))
        .unwrap_or_default();
    let package = update
        .get(&key("package"))
        .map(|v| lossy(&v.to_string_bytes()))
        .unwrap_or_default();

    let details_url = lossy(
        &add_query_arg(
            ctx,
            &[
                (b"TB_iframe".to_vec(), sval("true")),
                (b"width".to_vec(), Value::Int(1024)),
                (b"height".to_vec(), Value::Int(800)),
            ],
            update_url_raw.as_bytes(),
        )
        .map_err(|e| e.to_string())?,
    );
    let details_url_esc = esc_url(ctx, details_url.as_bytes())?;

    let encoded_slug = lossy(&urlencode(stylesheet.as_bytes()));
    let raw_update_admin = lossy(&crate::login::admin_url(
        ctx,
        &format!("update.php?action=upgrade-theme&amp;theme={encoded_slug}"),
        "admin",
    )?);
    let upgrade_nonce = nonce(ctx, &format!("upgrade-theme_{stylesheet}"))?;
    let update_url = format!("{raw_update_admin}&amp;_wpnonce={upgrade_nonce}");

    let view_label = esc_attr(
        ctx,
        format!("View {theme_name} version {new_version} details").as_bytes(),
    )?;
    let details_attrs =
        format!("class=\"thickbox open-plugin-details-modal\" aria-label=\"{view_label}\"");

    let html = if package.is_empty() {
        format!(
            "<p><strong>There is a new version of {theme_name} available. <a href=\"{details_url_esc}\" {details_attrs}>View version {new_version} details</a>. <em>Automatic update is unavailable for this theme.</em></strong></p>"
        )
    } else {
        let update_label = esc_attr(ctx, format!("Update {theme_name} now").as_bytes())?;
        let update_attrs =
            format!("aria-label=\"{update_label}\" id=\"update-theme\" data-slug=\"{stylesheet}\"");
        format!(
            "<p><strong>There is a new version of {theme_name} available. <a href=\"{details_url_esc}\" {details_attrs}>View version {new_version} details</a> or <a href=\"{update_url}\" {update_attrs}>update now</a>.</strong></p>"
        )
    };

    Ok(sval(&html))
}

/// `wp-admin/includes/theme.php::theme_update_available( $theme )`.
///
/// Echoes `get_theme_update_available( $theme )` (returns the printed string).
pub(crate) fn theme_update_available(
    ctx: &mut Ctx,
    theme: Option<&WpTheme>,
    can_update_themes: bool,
) -> Result<String, String> {
    let val = get_theme_update_available(ctx, theme, can_update_themes)?;
    Ok(match val {
        Value::String(b) => lossy(&b),
        _ => String::new(),
    })
}

/// Hard-coded fallback list for `get_theme_feature_list()`.
fn hardcoded_theme_feature_list() -> PhpArray {
    let mut subject = PhpArray::new();
    for (k, v) in [
        ("blog", "Blog"),
        ("e-commerce", "E-Commerce"),
        ("education", "Education"),
        ("entertainment", "Entertainment"),
        ("food-and-drink", "Food & Drink"),
        ("holiday", "Holiday"),
        ("news", "News"),
        ("photography", "Photography"),
        ("portfolio", "Portfolio"),
    ] {
        subject.insert(key(k), sval(v));
    }

    let mut features = PhpArray::new();
    for (k, v) in [
        ("accessibility-ready", "Accessibility Ready"),
        ("block-patterns", "Block Editor Patterns"),
        ("block-styles", "Block Editor Styles"),
        ("custom-background", "Custom Background"),
        ("custom-colors", "Custom Colors"),
        ("custom-header", "Custom Header"),
        ("custom-logo", "Custom Logo"),
        ("editor-style", "Editor Style"),
        ("featured-image-header", "Featured Image Header"),
        ("featured-images", "Featured Images"),
        ("footer-widgets", "Footer Widgets"),
        ("full-site-editing", "Site Editor"),
        ("full-width-template", "Full Width Template"),
        ("post-formats", "Post Formats"),
        ("sticky-post", "Sticky Post"),
        ("style-variations", "Style Variations"),
        ("template-editing", "Template Editing"),
        ("theme-options", "Theme Options"),
    ] {
        features.insert(key(k), sval(v));
    }

    let mut layout = PhpArray::new();
    for (k, v) in [
        ("grid-layout", "Grid Layout"),
        ("one-column", "One Column"),
        ("two-columns", "Two Columns"),
        ("three-columns", "Three Columns"),
        ("four-columns", "Four Columns"),
        ("left-sidebar", "Left Sidebar"),
        ("right-sidebar", "Right Sidebar"),
        ("wide-blocks", "Wide Blocks"),
    ] {
        layout.insert(key(k), sval(v));
    }

    let mut out = PhpArray::new();
    out.insert(key("Subject"), Value::Array(subject));
    out.insert(key("Features"), Value::Array(features));
    out.insert(key("Layout"), Value::Array(layout));
    out
}

/// `wp-admin/includes/theme.php::get_theme_feature_list( $api = true )`.
pub(crate) fn get_theme_feature_list(
    ctx: &mut Ctx,
    api: bool,
    can_install_themes: bool,
) -> Result<PhpArray, String> {
    let features = hardcoded_theme_feature_list();
    if !api || !can_install_themes {
        return Ok(features);
    }

    let mut feature_list = wprs_options::site_transients::get(ctx, "wporg_theme_feature_list")
        .map_err(|e| e.to_string())?;
    let empty_or_false = !feature_list.to_bool();
    if empty_or_false {
        wprs_options::site_transients::set(
            ctx,
            "wporg_theme_feature_list",
            Value::Array(PhpArray::new()),
            &Value::Int(3 * 3600),
        )
        .map_err(|e| e.to_string())?;

        feature_list = themes_api(ctx, "feature_list", Value::Array(PhpArray::new()))?;
        if is_wp_error(&feature_list) || !feature_list.to_bool() {
            return Ok(features);
        }
    }

    wprs_options::site_transients::set(
        ctx,
        "wporg_theme_feature_list",
        feature_list.clone(),
        &Value::Int(3 * 3600),
    )
    .map_err(|e| e.to_string())?;

    let list_arr = match feature_list {
        Value::Array(a) => a,
        Value::Object { properties, .. } => properties,
        _ => return Ok(features),
    };

    let mut wporg_features = PhpArray::new();
    for (cat_key, items_val) in list_arr.iter() {
        let cat_name = match cat_key {
            Key::String(b) => lossy(b),
            Key::Int(i) => i.to_string(),
        };
        let mut cat_map = PhpArray::new();
        if let Value::Array(items) = items_val {
            for (_, item_val) in items.iter() {
                let slug = lossy(&item_val.to_string_bytes());
                let label = features
                    .get(&key(&cat_name))
                    .and_then(|c| match c {
                        Value::Array(m) => m.get(&key(&slug)).cloned(),
                        _ => None,
                    })
                    .unwrap_or_else(|| sval(&slug));
                cat_map.insert(key(&slug), label);
            }
        }
        wporg_features.insert(key(&cat_name), Value::Array(cat_map));
    }

    Ok(wporg_features)
}

/// `wp-admin/includes/theme.php::themes_api( $action, $args = array() )`.
///
/// Dispatches `themes_api_args`, `themes_api`, and `themes_api_result`.
/// Never contacts `api.wordpress.org` (returns `WP_Error('themes_api_failed', ...)`
/// when not short-circuited by `themes_api`).
pub(crate) fn themes_api(ctx: &mut Ctx, action: &str, args: Value) -> Result<Value, String> {
    let mut props = match args {
        Value::Array(a) => a,
        Value::Object { properties, .. } => properties,
        _ => PhpArray::new(),
    };

    if action == "query_themes" && props.get(&key("per_page")).is_none() {
        props.insert(key("per_page"), Value::Int(24));
    }
    if props.get(&key("locale")).is_none() {
        props.insert(key("locale"), sval("en_US"));
    }
    if props.get(&key("wp_version")).is_none() {
        let short_ver = &WP_VERSION[..WP_VERSION.len().min(3)];
        props.insert(key("wp_version"), sval(short_ver));
    }

    let args_obj = Value::Object {
        class: "stdClass".to_string(),
        properties: props,
    };

    let args_filtered =
        wprs_hooks::apply_filters(ctx, "themes_api_args", args_obj, &[sval(action)]);

    let res = wprs_hooks::apply_filters(
        ctx,
        "themes_api",
        Value::Bool(false),
        &[sval(action), args_filtered.clone()],
    );

    let res = if !res.to_bool() {
        wp_error(
            "themes_api_failed",
            "An unexpected error occurred. Something may be wrong with the remote theme directory or this server&#8217;s configuration.",
            Some(sval(
                "Offline: external WordPress.org requests are disabled.",
            )),
        )
    } else {
        res
    };

    Ok(wprs_hooks::apply_filters(
        ctx,
        "themes_api_result",
        res,
        &[sval(action), args_filtered],
    ))
}

/// `wp-admin/includes/theme.php::delete_theme( $stylesheet, $redirect = '' )`.
///
/// Dispatches `delete_theme` and `deleted_theme`, deletes the theme directory
/// under `themes_dir` when a filesystem is provided, clears theme caches, and
/// deletes the `update_themes` site transient.
pub(crate) fn delete_theme(
    ctx: &mut Ctx,
    stylesheet: &str,
    _redirect: &str,
    themes_dir: Option<&Path>,
    fs_available: bool,
    fs_error: Option<&str>,
) -> Result<Value, String> {
    if stylesheet.is_empty() {
        return Ok(Value::Bool(false));
    }
    if !fs_available {
        return Ok(wp_error(
            "fs_unavailable",
            "Could not access filesystem.",
            None,
        ));
    }
    if let Some(err_msg) = fs_error {
        return Ok(wp_error(
            "fs_error",
            "Filesystem error.",
            Some(wp_error("fs_error", err_msg, None)),
        ));
    }
    let Some(themes_dir) = themes_dir else {
        return Ok(wp_error(
            "fs_no_themes_dir",
            "Unable to locate WPRS theme directory.",
            None,
        ));
    };
    if themes_dir.as_os_str().is_empty() {
        return Ok(wp_error(
            "fs_no_themes_dir",
            "Unable to locate WPRS theme directory.",
            None,
        ));
    }

    wprs_hooks::do_action(ctx, "delete_theme", &[sval(stylesheet)]);

    let mut theme = wp_get_theme(ctx, stylesheet.as_bytes())?;
    let theme_dir = themes_dir.join(stylesheet);
    let deleted = if !theme_dir.exists() {
        true
    } else if theme_dir.is_dir() {
        std::fs::remove_dir_all(&theme_dir).is_ok()
    } else {
        std::fs::remove_file(&theme_dir).is_ok()
    };

    wprs_hooks::do_action(
        ctx,
        "deleted_theme",
        &[sval(stylesheet), Value::Bool(deleted)],
    );

    if !deleted {
        return Ok(wp_error(
            "could_not_remove_theme",
            &format!("Could not fully remove the theme {stylesheet}."),
            None,
        ));
    }

    let _ = theme.cache_delete(ctx);
    let _ = wprs_options::site_transients::delete(ctx, "update_themes");

    Ok(Value::Bool(true))
}

/// `wp-admin/includes/theme.php::wp_prepare_themes_for_js( $themes = null )`.
///
/// Dispatches `pre_prepare_themes_for_js` and `wp_prepare_themes_for_js`.
pub(crate) fn wp_prepare_themes_for_js(
    ctx: &mut Ctx,
    themes: Option<Vec<WpTheme>>,
    caps: &ThemeAdminCaps,
    request_uri: &str,
) -> Result<PhpArray, String> {
    let current_theme = String::from_utf8_lossy(
        &wprs_options::get(ctx, "stylesheet", Some(Value::String(Vec::new())))
            .map_err(|e| e.to_string())?
            .to_string_bytes(),
    )
    .into_owned();

    let pre = wprs_hooks::apply_filters(
        ctx,
        "pre_prepare_themes_for_js",
        Value::Array(PhpArray::new()),
        &[Value::Null, sval(&current_theme)],
    );
    if let Value::Array(arr) = pre
        && arr.iter().next().is_some()
    {
        return Ok(arr);
    }

    let mut theme_list = match themes {
        Some(t) => t,
        None => {
            let mut list = wp_get_themes(ctx, Some(false))?;
            if !list
                .iter()
                .any(|t| t.get_stylesheet() == current_theme.as_bytes())
            {
                let active = wp_get_theme(ctx, b"")?;
                list.push(active);
            }
            list
        }
    };

    let (mut updates, mut no_updates) = (PhpArray::new(), PhpArray::new());
    if caps.can("update_themes") {
        let stored =
            wprs_options::site_transients::get(ctx, "update_themes").map_err(|e| e.to_string())?;
        if let Some((_, props)) = crate::admin::themes::stored_object(&stored) {
            if let Some(Value::Array(a)) = props.get(&key("response")) {
                updates = a.clone();
            }
            if let Some(Value::Array(a)) = props.get(&key("no_update")) {
                no_updates = a.clone();
            }
        }
    }

    crate::wp_theme::sort_by_name(&mut theme_list);

    let auto_updates =
        match wprs_options::site::get(ctx, "auto_update_themes", Value::Array(PhpArray::new()))
            .map_err(|e| e.to_string())?
        {
            Value::Array(a) => a,
            _ => PhpArray::new(),
        };

    let current_uri = if request_uri.contains('?') {
        let removable: Vec<(Vec<u8>, Value)> = crate::admin::page::REMOVABLE_QUERY_ARGS
            .iter()
            .map(|k| (k.as_bytes().to_vec(), Value::Bool(false)))
            .collect();
        lossy(&add_query_arg(ctx, &removable, request_uri.as_bytes()).map_err(|e| e.to_string())?)
    } else {
        request_uri.to_string()
    };
    let encoded_return = lossy(&urlencode(current_uri.as_bytes()));

    let mut prepared_themes = PhpArray::new();
    // Ensure active theme is listed first.
    prepared_themes.insert(key(&current_theme), Value::Array(PhpArray::new()));

    let can_edit_theme_options = caps.can("edit_theme_options");
    let can_customize = caps.can("customize");
    let can_switch = caps.can("switch_themes");
    let can_delete = caps.can("delete_themes");
    let can_update = caps.can("update_themes");

    let mut parents: Vec<(String, String)> = Vec::new();

    for theme in &theme_list {
        let slug = String::from_utf8_lossy(theme.get_stylesheet()).into_owned();
        let encoded_slug = lossy(&urlencode(slug.as_bytes()));

        let parent_val = if let Some(parent) = theme.parent() {
            let parent_slug = String::from_utf8_lossy(parent.get_stylesheet()).into_owned();
            parents.push((slug.clone(), parent_slug));
            parent.display(ctx, "Name", true)?
        } else {
            Value::Bool(false)
        };

        let is_block_theme = theme.is_block_theme();
        let customize_action = if is_block_theme && can_edit_theme_options {
            let mut url = lossy(&crate::login::admin_url(ctx, "site-editor.php", "admin")?);
            if current_theme != slug {
                url = lossy(
                    &add_query_arg(
                        ctx,
                        &[(b"wp_theme_preview".to_vec(), sval(&slug))],
                        url.as_bytes(),
                    )
                    .map_err(|e| e.to_string())?,
                );
            }
            let url = lossy(
                &add_query_arg(
                    ctx,
                    &[(b"return".to_vec(), sval(&encoded_return))],
                    url.as_bytes(),
                )
                .map_err(|e| e.to_string())?,
            );
            Some(esc_url(ctx, url.as_bytes())?)
        } else if !is_block_theme && can_customize && can_edit_theme_options {
            let mut url = lossy(&crate::login::admin_url(ctx, "customize.php", "admin")?);
            url = lossy(
                &add_query_arg(
                    ctx,
                    &[
                        (b"theme".to_vec(), sval(&slug)),
                        (b"return".to_vec(), sval(&encoded_return)),
                    ],
                    url.as_bytes(),
                )
                .map_err(|e| e.to_string())?,
            );
            Some(esc_url(ctx, url.as_bytes())?)
        } else {
            None
        };

        let update_entry = updates.get(&key(&slug));
        let has_update = update_entry.is_some();
        let (has_package, update_req_wp, update_req_php) = match update_entry {
            Some(Value::Array(u)) => (
                u.get(&key("package")).is_some_and(Value::to_bool),
                u.get(&key("requires")).cloned().unwrap_or(Value::Null),
                u.get(&key("requires_php")).cloned().unwrap_or(Value::Null),
            ),
            _ => (false, Value::Null, Value::Null),
        };

        let auto_update = auto_updates
            .iter()
            .any(|(_, v)| matches!(v, Value::String(b) if b == slug.as_bytes()));
        let auto_update_supported = has_update || no_updates.get(&key(&slug)).is_some();

        let nonce_url = |ctx: &mut Ctx, act: &str, nonce_act: &str| -> Result<String, String> {
            let url = lossy(&crate::login::admin_url(
                ctx,
                &format!("themes.php?action={act}&amp;stylesheet={encoded_slug}"),
                "admin",
            )?);
            let n = nonce(ctx, nonce_act)?;
            Ok(format!("{url}&amp;_wpnonce={n}"))
        };

        let activate_url = if can_switch {
            Some(nonce_url(ctx, "activate", &format!("switch-theme_{slug}"))?)
        } else {
            None
        };
        let delete_url = if can_delete {
            Some(nonce_url(ctx, "delete", &format!("delete-theme_{slug}"))?)
        } else {
            None
        };

        let req_wp = theme.get(ctx, "RequiresWP")?;
        let req_php = theme.get(ctx, "RequiresPHP")?;
        let req_wp_v = if req_wp.to_bool() { req_wp } else { sval("") };
        let req_php_v = if req_php.to_bool() { req_php } else { sval("") };
        let compatible_wp =
            wprs_php::functions_php::is_wp_version_compatible(&req_wp_v, WP_VERSION);
        let compatible_php =
            wprs_php::functions_php::is_php_version_compatible(&req_php_v, PHP_VERSION);
        let upd_compat_wp =
            wprs_php::functions_php::is_wp_version_compatible(&update_req_wp, WP_VERSION);
        let upd_compat_php =
            wprs_php::functions_php::is_php_version_compatible(&update_req_php, PHP_VERSION);

        let screenshot = match theme.get_screenshot(ctx, false)? {
            Some(b) => Value::String(b),
            None => Value::Bool(false),
        };
        let mut screenshots = PhpArray::new();
        screenshots.insert(Key::Int(0), screenshot);

        let mut update_response = PhpArray::new();
        update_response.insert(key("compatibleWP"), Value::Bool(upd_compat_wp));
        update_response.insert(key("compatiblePHP"), Value::Bool(upd_compat_php));

        let mut autoupdate = PhpArray::new();
        autoupdate.insert(key("enabled"), Value::Bool(auto_update));
        autoupdate.insert(key("supported"), Value::Bool(auto_update_supported));
        autoupdate.insert(key("forced"), Value::Null);

        let mut actions = PhpArray::new();
        actions.insert(
            key("activate"),
            activate_url.map_or(Value::Null, |s| sval(&s)),
        );
        actions.insert(
            key("customize"),
            customize_action.map_or(Value::Null, |s| sval(&s)),
        );
        actions.insert(key("delete"), delete_url.map_or(Value::Null, |s| sval(&s)));
        actions.insert(key("autoupdate"), Value::Null);

        let update_html = get_theme_update_available(ctx, Some(theme), can_update)?;

        let mut entry = PhpArray::new();
        entry.insert(key("id"), sval(&slug));
        entry.insert(key("name"), theme.display(ctx, "Name", true)?);
        entry.insert(key("screenshot"), Value::Array(screenshots));
        entry.insert(key("description"), theme.display(ctx, "Description", true)?);
        entry.insert(key("author"), theme.display(ctx, "Author", false)?);
        entry.insert(key("authorAndUri"), theme.display(ctx, "Author", true)?);
        entry.insert(key("tags"), theme.display(ctx, "Tags", true)?);
        entry.insert(key("version"), theme.get(ctx, "Version")?);
        entry.insert(key("compatibleWP"), Value::Bool(compatible_wp));
        entry.insert(key("compatiblePHP"), Value::Bool(compatible_php));
        entry.insert(key("updateResponse"), Value::Array(update_response));
        entry.insert(key("parent"), parent_val);
        entry.insert(key("active"), Value::Bool(slug == current_theme));
        entry.insert(key("hasUpdate"), Value::Bool(has_update));
        entry.insert(key("hasPackage"), Value::Bool(has_package));
        entry.insert(key("update"), update_html);
        entry.insert(key("autoupdate"), Value::Array(autoupdate));
        entry.insert(key("actions"), Value::Array(actions));
        entry.insert(key("blockTheme"), Value::Bool(is_block_theme));

        prepared_themes.insert(key(&slug), Value::Array(entry));
    }

    // Remove 'delete' action if theme has an active child.
    if let Some((_, parent_slug)) = parents.iter().find(|(child, _)| *child == current_theme)
        && let Some(Value::Array(parent_entry)) = prepared_themes.get_mut(&key(parent_slug))
        && let Some(Value::Array(actions)) = parent_entry.get_mut(&key("actions"))
    {
        actions.remove(&key("delete"));
    }

    let filtered = wprs_hooks::apply_filters(
        ctx,
        "wp_prepare_themes_for_js",
        Value::Array(prepared_themes),
        &[],
    );

    // array_filter( array_values( $prepared_themes ) )
    let mut result = PhpArray::new();
    let mut idx = 0i64;
    if let Value::Array(arr) = filtered {
        for (_, v) in arr.iter() {
            if v.to_bool() {
                result.insert(Key::Int(idx), v.clone());
                idx += 1;
            }
        }
    }
    Ok(result)
}

/// `wp-admin/includes/theme.php::customize_themes_print_templates()`.
pub(crate) fn customize_themes_print_templates(
    ctx: &mut Ctx,
    caps: &ThemeAdminCaps,
) -> Result<String, String> {
    let can_update_core = caps.can("update_core");
    let can_update_php = caps.can("update_php");
    let can_delete_themes = caps.can("delete_themes");

    let update_core_url = lossy(&crate::login::admin_url(ctx, "update-core.php", "admin")?);
    let update_php_url = match wprs_hooks::wp_get_update_php_url(ctx, None) {
        Value::String(b) => esc_url(ctx, &b)?,
        _ => String::new(),
    };
    let (_, php_annotation) = wp_update_php_annotation(ctx, b"</p><p><em>", b"</em>", true, None)
        .map_err(|e| e.to_string())?;
    let php_annotation = lossy(&php_annotation);

    let mut both_incompat_action = String::new();
    if can_update_core && can_update_php {
        both_incompat_action.push_str(&format!(
            " <a href=\"{update_core_url}\">Please update WPRS</a>, and then <a href=\"{update_php_url}\">learn more about updating PHP</a>."
        ));
        both_incompat_action.push_str(&php_annotation);
    } else if can_update_core {
        both_incompat_action.push_str(&format!(
            " <a href=\"{update_core_url}\">Please update WPRS</a>."
        ));
    } else if can_update_php {
        both_incompat_action.push_str(&format!(
            " <a href=\"{update_php_url}\">Learn more about updating PHP</a>."
        ));
        both_incompat_action.push_str(&php_annotation);
    }

    let wp_incompat_action = if can_update_core {
        format!(" <a href=\"{update_core_url}\">Please update WPRS</a>.")
    } else {
        String::new()
    };

    let mut php_incompat_action = String::new();
    if can_update_php {
        php_incompat_action.push_str(&format!(
            " <a href=\"{update_php_url}\">Learn more about updating PHP</a>."
        ));
        php_incompat_action.push_str(&php_annotation);
    }

    let delete_block = if can_delete_themes {
        "\t\t\t\t\t\t<# if ( data.actions && data.actions['delete'] ) { #>\n\t\t\t\t\t\t\t<a href=\"{{{ data.actions['delete'] }}}\" data-slug=\"{{ data.id }}\" class=\"button button-secondary delete-theme\">Delete</a>\n\t\t\t\t\t\t<# } #>\n\t\t\t\t\t"
    } else {
        ""
    };

    let html = format!(
        "\t<script type=\"text/html\" id=\"tmpl-customize-themes-details-view\">\n\
\t\t<div class=\"theme-backdrop\"></div>\n\
\t\t<div class=\"theme-wrap wp-clearfix\" role=\"document\">\n\
\t\t\t<div class=\"theme-header\">\n\
\t\t\t\t<button type=\"button\" class=\"left dashicons dashicons-no\"><span class=\"screen-reader-text\">\n\
\t\t\t\t\tShow previous theme\t\t\t\t</span></button>\n\
\t\t\t\t<button type=\"button\" class=\"right dashicons dashicons-no\"><span class=\"screen-reader-text\">\n\
\t\t\t\t\tShow next theme\t\t\t\t</span></button>\n\
\t\t\t\t<button type=\"button\" class=\"close dashicons dashicons-no\"><span class=\"screen-reader-text\">\n\
\t\t\t\t\tClose details dialog\t\t\t\t</span></button>\n\
\t\t\t</div>\n\
\t\t\t<div class=\"theme-about wp-clearfix\">\n\
\t\t\t\t<div class=\"theme-screenshots\">\n\
\t\t\t\t<# if ( data.screenshot && data.screenshot[0] ) {{ #>\n\
\t\t\t\t\t<div class=\"screenshot\"><img src=\"{{{{ data.screenshot[0] }}}}?ver={{{{ data.version }}}}\" alt=\"\" /></div>\n\
\t\t\t\t<# }} else {{ #>\n\
\t\t\t\t\t<div class=\"screenshot blank\"></div>\n\
\t\t\t\t<# }} #>\n\
\t\t\t\t</div>\n\n\
\t\t\t\t<div class=\"theme-info\">\n\
\t\t\t\t\t<# if ( data.active ) {{ #>\n\
\t\t\t\t\t\t<span class=\"current-label\">Active Theme</span>\n\
\t\t\t\t\t<# }} #>\n\
\t\t\t\t\t<h2 class=\"theme-name\">{{{{{{ data.name }}}}}}<span class=\"theme-version\">\n\
\t\t\t\t\t\tVersion: {{{{ data.version }}}}\t\t\t\t\t</span></h2>\n\
\t\t\t\t\t<h3 class=\"theme-author\">\n\
\t\t\t\t\t\tBy {{{{{{ data.authorAndUri }}}}}}\t\t\t\t\t</h3>\n\n\
\t\t\t\t\t<# if ( data.stars && 0 != data.num_ratings ) {{ #>\n\
\t\t\t\t\t\t<div class=\"theme-rating\">\n\
\t\t\t\t\t\t\t{{{{{{ data.stars }}}}}}\n\
\t\t\t\t\t\t\t<a class=\"num-ratings\" target=\"_blank\" href=\"{{{{ data.reviews_url }}}}\">\n\
\t\t\t\t\t\t\t\t({{{{ data.num_ratings }}}} ratings) <span class=\"screen-reader-text\">(opens in a new tab)</span>\t\t\t\t\t\t\t</a>\n\
\t\t\t\t\t\t</div>\n\
\t\t\t\t\t<# }} #>\n\n\
\t\t\t\t\t<# if ( data.hasUpdate ) {{ #>\n\
\t\t\t\t\t\t<# if ( data.updateResponse.compatibleWP && data.updateResponse.compatiblePHP ) {{ #>\n\
\t\t\t\t\t\t\t<div class=\"notice notice-warning notice-alt notice-large\" data-slug=\"{{{{ data.id }}}}\">\n\
\t\t\t\t\t\t\t\t<h3 class=\"notice-title\">Update Available</h3>\n\
\t\t\t\t\t\t\t\t{{{{{{ data.update }}}}}}\n\
\t\t\t\t\t\t\t</div>\n\
\t\t\t\t\t\t<# }} else {{ #>\n\
\t\t\t\t\t\t\t<div class=\"notice notice-error notice-alt notice-large\" data-slug=\"{{{{ data.id }}}}\">\n\
\t\t\t\t\t\t\t\t<h3 class=\"notice-title\">Update Incompatible</h3>\n\
\t\t\t\t\t\t\t\t<p>\n\
\t\t\t\t\t\t\t\t\t<# if ( ! data.updateResponse.compatibleWP && ! data.updateResponse.compatiblePHP ) {{ #>\n\
\t\t\t\t\t\t\t\t\t\tThere is a new version of {{{{{{ data.name }}}}}} available, but it does not work with your versions of WPRS and PHP.{both_incompat_action}\t\t\t\t\t\t\t\t\t<# }} else if ( ! data.updateResponse.compatibleWP ) {{ #>\n\
\t\t\t\t\t\t\t\t\t\tThere is a new version of {{{{{{ data.name }}}}}} available, but it does not work with your version of WPRS.{wp_incompat_action}\t\t\t\t\t\t\t\t\t<# }} else if ( ! data.updateResponse.compatiblePHP ) {{ #>\n\
\t\t\t\t\t\t\t\t\t\tThere is a new version of {{{{{{ data.name }}}}}} available, but it does not work with your version of PHP.{php_incompat_action}\t\t\t\t\t\t\t\t\t<# }} #>\n\
\t\t\t\t\t\t\t\t</p>\n\
\t\t\t\t\t\t\t</div>\n\
\t\t\t\t\t\t<# }} #>\n\
\t\t\t\t\t<# }} #>\n\n\
\t\t\t\t\t<# if ( data.parent ) {{ #>\n\
\t\t\t\t\t\t<p class=\"parent-theme\">\n\
\t\t\t\t\t\t\tThis is a child theme of <strong>{{{{{{ data.parent }}}}}}</strong>.\t\t\t\t\t\t</p>\n\
\t\t\t\t\t<# }} #>\n\n\
\t\t\t\t\t<# if ( ! data.compatibleWP || ! data.compatiblePHP ) {{ #>\n\
\t\t\t\t\t\t<div class=\"notice notice-error notice-alt notice-large\"><p>\n\
\t\t\t\t\t\t\t<# if ( ! data.compatibleWP && ! data.compatiblePHP ) {{ #>\n\
\t\t\t\t\t\t\t\tThis theme does not work with your versions of WPRS and PHP.{both_incompat_action}\t\t\t\t\t\t\t<# }} else if ( ! data.compatibleWP ) {{ #>\n\
\t\t\t\t\t\t\t\tThis theme does not work with your version of WPRS.{wp_incompat_action}\t\t\t\t\t\t\t<# }} else if ( ! data.compatiblePHP ) {{ #>\n\
\t\t\t\t\t\t\t\tThis theme does not work with your version of PHP.{php_incompat_action}\t\t\t\t\t\t\t<# }} #>\n\
\t\t\t\t\t\t</p></div>\n\
\t\t\t\t\t<# }} else if ( ! data.active && data.blockTheme ) {{ #>\n\
\t\t\t\t\t\t<div class=\"notice notice-error notice-alt notice-large\"><p>\n\
\t\t\t\t\t\tThis theme doesn't support Customizer.\t\t\t\t\t\t<# if ( data.actions.activate ) {{ #>\n\
\t\t\t\t\t\t\t However, you can still <a href=\"{{{{{{ data.actions.activate }}}}}}\">activate this theme</a>, and use the Site Editor to customize it.\t\t\t\t\t\t<# }} #>\n\
\t\t\t\t\t\t</p></div>\n\
\t\t\t\t\t<# }} #>\n\n\
\t\t\t\t\t<p class=\"theme-description\">{{{{{{ data.description }}}}}}</p>\n\n\
\t\t\t\t\t<# if ( data.tags ) {{ #>\n\
\t\t\t\t\t\t<p class=\"theme-tags\"><span>Tags:</span> {{{{{{ data.tags }}}}}}</p>\n\
\t\t\t\t\t<# }} #>\n\
\t\t\t\t</div>\n\
\t\t\t</div>\n\n\
\t\t\t<div class=\"theme-actions\">\n\
\t\t\t\t<# if ( data.active ) {{ #>\n\
\t\t\t\t\t<button type=\"button\" class=\"button button-primary customize-theme\">Customize</button>\n\
\t\t\t\t<# }} else if ( 'installed' === data.type ) {{ #>\n\
\t\t\t\t\t<div class=\"theme-inactive-actions\">\n\
\t\t\t\t\t<# if ( data.blockTheme ) {{ #>\n\
\t\t\t\t\t\t\t\t\t\t\t\t<# if ( data.compatibleWP && data.compatiblePHP && data.actions.activate ) {{ #>\n\
\t\t\t\t\t\t\t<a href=\"{{{{{{ data.actions.activate }}}}}}\" class=\"button button-primary activate\" aria-label=\"Activate {{{{ data.name }}}}\">Activate</a>\n\
\t\t\t\t\t\t<# }} #>\n\
\t\t\t\t\t<# }} else {{ #>\n\
\t\t\t\t\t\t<# if ( data.compatibleWP && data.compatiblePHP ) {{ #>\n\
\t\t\t\t\t\t\t<button type=\"button\" class=\"button button-primary preview-theme\" data-slug=\"{{{{ data.id }}}}\">Live Preview</button>\n\
\t\t\t\t\t\t<# }} else {{ #>\n\
\t\t\t\t\t\t\t<button class=\"button button-primary disabled\">Live Preview</button>\n\
\t\t\t\t\t\t<# }} #>\n\
\t\t\t\t\t<# }} #>\n\
\t\t\t\t\t</div>\n\
\t\t\t\t\t{delete_block}\t\t\t\t<# }} else {{ #>\n\
\t\t\t\t\t<# if ( data.compatibleWP && data.compatiblePHP ) {{ #>\n\
\t\t\t\t\t\t<button type=\"button\" class=\"button theme-install\" data-slug=\"{{{{ data.id }}}}\">Install</button>\n\
\t\t\t\t\t\t<button type=\"button\" class=\"button button-primary theme-install preview\" data-slug=\"{{{{ data.id }}}}\">Install &amp; Preview</button>\n\
\t\t\t\t\t<# }} else {{ #>\n\
\t\t\t\t\t\t<button type=\"button\" class=\"button disabled\">Cannot Install</button>\n\
\t\t\t\t\t\t<button type=\"button\" class=\"button button-primary disabled\">Install &amp; Preview</button>\n\
\t\t\t\t\t<# }} #>\n\
\t\t\t\t<# }} #>\n\
\t\t\t</div>\n\
\t\t</div>\n\
\t</script>\n\t"
    );
    Ok(html)
}

/// `wp-admin/includes/theme.php::is_theme_paused( $theme )`.
pub(crate) fn is_theme_paused(
    ctx: &mut Ctx,
    theme: &str,
    paused_themes: Option<&PhpArray>,
) -> Result<bool, String> {
    let Some(paused) = paused_themes else {
        return Ok(false);
    };
    let stylesheet = lossy(
        &wprs_options::get(ctx, "stylesheet", Some(Value::String(Vec::new())))
            .map_err(|e| e.to_string())?
            .to_string_bytes(),
    );
    let template = lossy(
        &wprs_options::get(ctx, "template", Some(Value::String(Vec::new())))
            .map_err(|e| e.to_string())?
            .to_string_bytes(),
    );
    if stylesheet != theme && template != theme {
        return Ok(false);
    }
    Ok(paused.get(&key(theme)).is_some())
}

/// `wp-admin/includes/theme.php::wp_get_theme_error( $theme )`.
pub(crate) fn wp_get_theme_error(theme: &str, paused_themes: Option<&PhpArray>) -> Value {
    let Some(paused) = paused_themes else {
        return Value::Bool(false);
    };
    paused
        .get(&key(theme))
        .cloned()
        .unwrap_or(Value::Bool(false))
}

/// `wp-admin/includes/theme.php::resume_theme( $theme, $redirect = '' )`.
///
/// Deletes the theme extension from `wp_paused_themes()` (stored under
/// `{$recovery_session_id}_paused_extensions` option when recovery mode is
/// active). Returns `Value::Bool(true)` on success, or
/// `WP_Error('could_not_resume_theme', ...)` on failure.
pub(crate) fn resume_theme(
    ctx: &mut Ctx,
    theme: &str,
    _redirect: &str,
    recovery_session_id: Option<&str>,
) -> Result<Value, String> {
    let extension = theme.split('/').next().unwrap_or("");
    let deleted = if let Some(session_id) = recovery_session_id
        && !session_id.is_empty()
    {
        let option_name = format!("{session_id}_paused_extensions");
        let mut paused =
            match wprs_options::get(ctx, &option_name, Some(Value::Array(PhpArray::new())))
                .map_err(|e| e.to_string())?
            {
                Value::Array(a) => a,
                _ => PhpArray::new(),
            };
        let has_entry = paused
            .get(&key("themes"))
            .and_then(|v| match v {
                Value::Array(m) => m.get(&key(extension)),
                _ => None,
            })
            .is_some();
        if !has_entry {
            true
        } else {
            if let Some(Value::Array(themes_map)) = paused.get_mut(&key("themes")) {
                themes_map.remove(&key(extension));
                if themes_map.iter().next().is_none() {
                    paused.remove(&key("themes"));
                }
            }
            if paused.iter().next().is_none() {
                wprs_options::delete(ctx, &option_name).map_err(|e| e.to_string())?
            } else {
                wprs_options::update(ctx, &option_name, Value::Array(paused), &Value::Bool(false))
                    .map_err(|e| e.to_string())?
            }
        }
    } else {
        false
    };

    if !deleted {
        return Ok(wp_error(
            "could_not_resume_theme",
            "Could not resume the theme.",
            None,
        ));
    }
    Ok(Value::Bool(true))
}

/// `wp-admin/includes/theme.php::paused_themes_notice()`.
pub(crate) fn paused_themes_notice(
    ctx: &mut Ctx,
    pagenow: &str,
    can_resume_themes: bool,
    paused_themes: Option<&PhpArray>,
) -> Result<String, String> {
    if pagenow == "themes.php" || !can_resume_themes {
        return Ok(String::new());
    }
    let Some(paused) = paused_themes else {
        return Ok(String::new());
    };
    if paused.iter().next().is_none() {
        return Ok(String::new());
    }

    let themes_admin_url = crate::login::admin_url(ctx, "themes.php", "admin")?;
    let themes_url = esc_url(ctx, &themes_admin_url)?;
    let message = format!(
        "<p><strong>One or more themes failed to load properly.</strong><br>You can find more details and make changes on the Themes screen.</p><p><a href=\"{themes_url}\">Go to the Themes screen</a></p>"
    );
    let mut args = PhpArray::new();
    args.insert(key("type"), sval("error"));
    args.insert(key("paragraph_wrap"), Value::Bool(false));
    let html = wp_admin_notice(ctx, message.as_bytes(), &Value::Array(args), false)
        .map_err(|e| e.to_string())?;
    Ok(lossy(&html))
}

// ---------------------------------------------------------------------------
// wp-admin/includes/theme-install.php
// ---------------------------------------------------------------------------

/// `wp-admin/includes/theme-install.php::install_themes_feature_list()`.
pub(crate) fn install_themes_feature_list(ctx: &mut Ctx) -> Result<Value, String> {
    let cached = wprs_options::transients::get(ctx, "wporg_theme_feature_list")
        .map_err(|e| e.to_string())?;
    if cached.to_bool() {
        return Ok(cached);
    }
    let ttl = Value::Int(3 * 3600);
    let _ = wprs_options::transients::set(
        ctx,
        "wporg_theme_feature_list",
        Value::Array(PhpArray::new()),
        &ttl,
    );
    let feature_list = themes_api(ctx, "feature_list", Value::Array(PhpArray::new()))?;
    if matches!(&feature_list, Value::Object { class, .. } if class == "WP_Error") {
        return Ok(Value::Array(PhpArray::new()));
    }
    let _ =
        wprs_options::transients::set(ctx, "wporg_theme_feature_list", feature_list.clone(), &ttl);
    Ok(feature_list)
}

/// `wp-admin/includes/theme-install.php::install_theme_search_form( $type_selector = true )`.
pub(crate) fn install_theme_search_form(
    ctx: &mut Ctx,
    type_selector: bool,
    req_type: Option<&str>,
    req_s: Option<&str>,
) -> Result<String, String> {
    let stype = req_type.unwrap_or("term");
    let term = req_s.unwrap_or("");
    let esc_term = esc_attr(ctx, term.as_bytes())?;
    let mut out = String::new();
    if !type_selector {
        out.push_str("<p class=\"install-help\">Search for themes by keyword.</p>");
    }
    out.push_str("<form id=\"search-themes\" method=\"get\">\n\t<input type=\"hidden\" name=\"tab\" value=\"search\" />\n\t\t");
    if type_selector {
        out.push_str("<label class=\"screen-reader-text\" for=\"typeselector\">\n\t\tType of search\t</label>\n\t<select\tname=\"type\" id=\"typeselector\">\n\t");
        for (val, label) in [("term", "Keyword"), ("author", "Author"), ("tag", "Tag")] {
            let sel = if stype == val {
                "  selected='selected'"
            } else {
                " "
            };
            out.push_str(&format!(
                "<option value=\"{val}\"{sel}>{label}</option>\n\t"
            ));
        }
        out.push_str("</select>\n\t<label class=\"screen-reader-text\" for=\"s\">\n\t\t");
        match stype {
            "term" => out.push_str("Search by keyword"),
            "author" => out.push_str("Search by author"),
            "tag" => out.push_str("Search by tag"),
            _ => {}
        }
        out.push_str("\t</label>\n\t\t");
    } else {
        out.push_str(
            "<label class=\"screen-reader-text\" for=\"s\">\n\t\tSearch by keyword\t</label>\n\t\t",
        );
    }
    out.push_str(&format!(
        "<input type=\"search\" name=\"s\" id=\"s\" size=\"30\" value=\"{esc_term}\" autofocus=\"autofocus\" />\n\t<input type=\"submit\" name=\"search\" id=\"search\" class=\"button\" value=\"Search\"  /></form>\n\t"
    ));
    Ok(out)
}

/// `wp-admin/includes/theme-install.php::install_themes_dashboard()`.
pub(crate) fn install_themes_dashboard(
    ctx: &mut Ctx,
    req_type: Option<&str>,
    req_s: Option<&str>,
) -> Result<String, String> {
    let mut out = install_theme_search_form(ctx, false, req_type, req_s)?;
    out.push_str("<h4>Feature Filter</h4>\n<p class=\"install-help\">Find a theme based on specific features.</p>\n\n<form method=\"get\">\n\t<input type=\"hidden\" name=\"tab\" value=\"search\" />\n\t");
    let groups = get_theme_feature_list(ctx, true, false)?;
    out.push_str("<div class=\"feature-filter\">");
    for (gk, gval) in groups.iter() {
        let group_name = match gk {
            Key::String(b) => lossy(b),
            Key::Int(n) => n.to_string(),
        };
        let esc_group = esc_html(ctx, group_name.as_bytes())?;
        out.push_str(&format!("<div class=\"feature-name\">{esc_group}</div>"));
        out.push_str("<ol class=\"feature-group\">");
        if let Value::Array(feats) = gval {
            for (fk, fv) in feats.iter() {
                let fk_str = match fk {
                    Key::String(b) => lossy(b),
                    Key::Int(n) => n.to_string(),
                };
                let fv_str = lossy(&fv.to_string_bytes());
                let esc_fk = esc_attr(ctx, fk_str.as_bytes())?;
                let esc_fv = esc_html(ctx, fv_str.as_bytes())?;
                out.push_str(&format!(
                    "\n<li>\n\t<input type=\"checkbox\" name=\"features[]\" id=\"feature-id-{esc_fk}\" value=\"{esc_fk}\" />\n\t<label for=\"feature-id-{esc_fk}\">{esc_fv}</label>\n</li>\n\n"
                ));
            }
        }
        out.push_str("</ol>\n<br class=\"clear\" />\n\t\t");
    }
    out.push_str("</div>\n<br class=\"clear\" />\n\t<p class=\"submit\"><input type=\"submit\" name=\"search\" id=\"search\" class=\"button\" value=\"Find Themes\"  /></p></form>\n\t");
    Ok(out)
}

/// `wp-admin/includes/theme-install.php::install_themes_upload()`.
pub(crate) fn install_themes_upload(ctx: &mut Ctx, nonce_val: &str) -> Result<String, String> {
    let action_url = crate::login::admin_url(ctx, "update.php?action=upload-theme", "admin")?;
    let esc_action = esc_url(ctx, &action_url)?;
    let esc_nonce = esc_attr(ctx, nonce_val.as_bytes())?;
    Ok(format!(
        "<p class=\"install-help\">If you have a theme in a .zip format, you may install or update it by uploading it here.</p>\n<form method=\"post\" enctype=\"multipart/form-data\" class=\"wp-upload-form\" action=\"{esc_action}\">\n\t<input type=\"hidden\" id=\"_wpnonce\" name=\"_wpnonce\" value=\"{esc_nonce}\" /><label class=\"screen-reader-text\" for=\"themezip\">\n\t\tTheme zip file\t</label>\n\t<input type=\"file\" id=\"themezip\" name=\"themezip\" accept=\".zip\" />\n\t<input type=\"submit\" name=\"install-theme-submit\" id=\"install-theme-submit\" class=\"button\" value=\"Install Now\"  /></form>\n\t"
    ))
}

/// `wp-admin/includes/theme-install.php::display_theme( $theme )`.
pub(crate) fn display_theme(ctx: &mut Ctx, theme: &Value) -> Result<String, String> {
    let name = match theme {
        Value::Object { properties, .. } | Value::Array(properties) => properties
            .get(&key("name"))
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default(),
        _ => String::new(),
    };
    let slug = match theme {
        Value::Object { properties, .. } | Value::Array(properties) => properties
            .get(&key("slug"))
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default(),
        _ => String::new(),
    };
    if slug.is_empty() && name.is_empty() {
        return Ok(String::new());
    }
    let esc_name = esc_html(ctx, name.as_bytes())?;
    let esc_slug = esc_attr(ctx, slug.as_bytes())?;
    Ok(format!(
        "<div class=\"available-theme installable-theme\" data-slug=\"{esc_slug}\"><h3>{esc_name}</h3></div>"
    ))
}

/// `wp-admin/includes/theme-install.php::display_themes()`.
pub(crate) fn display_themes(ctx: &mut Ctx, themes: &[Value]) -> Result<String, String> {
    let mut out = String::from("<div id=\"availablethemes\">");
    if themes.is_empty() {
        out.push_str("<p class=\"no-themes\">No themes match your request.</p>");
    } else {
        for t in themes {
            out.push_str(&display_theme(ctx, t)?);
        }
    }
    out.push_str("</div>");
    Ok(out)
}

/// `wp-admin/includes/theme-install.php::install_theme_information()`.
pub(crate) fn install_theme_information(ctx: &mut Ctx, slug: &str) -> Result<Value, String> {
    let mut args = PhpArray::new();
    args.insert(key("slug"), sval(slug));
    themes_api(ctx, "theme_information", Value::Array(args))
}

// ---------------------------------------------------------------------------
// wp-admin/includes/class-theme-upgrader.php
// ---------------------------------------------------------------------------

/// Port of `wp-admin/includes/class-theme-upgrader.php::Theme_Upgrader`.
#[derive(Debug)]
pub(crate) struct ThemeUpgrader {
    pub strings: std::collections::BTreeMap<String, String>,
    pub result: Value,
    pub bulk: bool,
    pub new_theme_data: PhpArray,
    pub maintenance_mode: bool,
    pub skin_overwrite: String,
    pub skin_feedback: Vec<String>,
    pub skin_errors: Vec<String>,
}

impl ThemeUpgrader {
    pub(crate) fn new() -> Self {
        let mut strings = std::collections::BTreeMap::new();
        strings.insert(
            "incompatible_archive".to_string(),
            "The package could not be installed.".to_string(),
        );
        Self {
            strings,
            result: Value::Null,
            bulk: false,
            new_theme_data: PhpArray::new(),
            maintenance_mode: false,
            skin_overwrite: String::new(),
            skin_feedback: Vec::new(),
            skin_errors: Vec::new(),
        }
    }

    /// `Theme_Upgrader::upgrade_strings()`.
    pub(crate) fn upgrade_strings(&mut self) {
        for (k, v) in [
            ("up_to_date", "The theme is at the latest version."),
            ("no_package", "Update package not available."),
            (
                "downloading_package",
                "Downloading update from <span class=\"code pre\">%s</span>&#8230;",
            ),
            ("unpack_package", "Unpacking the update&#8230;"),
            ("remove_old", "Removing the old version of the theme&#8230;"),
            ("remove_old_failed", "Could not remove the old theme."),
            ("process_failed", "Theme update failed."),
            ("process_success", "Theme updated successfully."),
        ] {
            self.strings.insert(k.to_string(), v.to_string());
        }
    }

    /// `Theme_Upgrader::install_strings()`.
    pub(crate) fn install_strings(&mut self) {
        for (k, v) in [
            ("no_package", "Installation package not available."),
            (
                "downloading_package",
                "Downloading installation package from <span class=\"code pre\">%s</span>&#8230;",
            ),
            ("unpack_package", "Unpacking the package&#8230;"),
            ("installing_package", "Installing the theme&#8230;"),
            ("remove_old", "Removing the old version of the theme&#8230;"),
            ("remove_old_failed", "Could not remove the old theme."),
            ("no_files", "The theme contains no files."),
            ("process_failed", "Theme installation failed."),
            ("process_success", "Theme installed successfully."),
            (
                "process_success_specific",
                "Successfully installed the theme <strong>%1$s %2$s</strong>.",
            ),
            (
                "parent_theme_search",
                "This theme requires a parent theme. Checking if it is installed&#8230;",
            ),
            (
                "parent_theme_prepare_install",
                "Preparing to install <strong>%1$s %2$s</strong>&#8230;",
            ),
            (
                "parent_theme_currently_installed",
                "The parent theme, <strong>%1$s %2$s</strong>, is currently installed.",
            ),
            (
                "parent_theme_install_success",
                "Successfully installed the parent theme, <strong>%1$s %2$s</strong>.",
            ),
            (
                "parent_theme_not_found",
                "<strong>The parent theme could not be found.</strong> You will need to install the parent theme, <strong>%s</strong>, before you can use this child theme.",
            ),
            (
                "current_theme_has_errors",
                "The active theme has the following error: \"%s\".",
            ),
        ] {
            self.strings.insert(k.to_string(), v.to_string());
        }
        if self.skin_overwrite == "update-theme" {
            self.strings.insert(
                "installing_package".to_string(),
                "Updating the theme&#8230;".to_string(),
            );
            self.strings.insert(
                "process_failed".to_string(),
                "Theme update failed.".to_string(),
            );
            self.strings.insert(
                "process_success".to_string(),
                "Theme updated successfully.".to_string(),
            );
        } else if self.skin_overwrite == "downgrade-theme" {
            self.strings.insert(
                "installing_package".to_string(),
                "Downgrading the theme&#8230;".to_string(),
            );
            self.strings.insert(
                "process_failed".to_string(),
                "Theme downgrade failed.".to_string(),
            );
            self.strings.insert(
                "process_success".to_string(),
                "Theme downgraded successfully.".to_string(),
            );
        }
    }

    /// `Theme_Upgrader::hide_activate_preview_actions( $actions )`.
    pub(crate) fn hide_activate_preview_actions(mut actions: PhpArray) -> PhpArray {
        actions.remove(&key("activate"));
        actions.remove(&key("preview"));
        actions
    }

    /// `Theme_Upgrader::theme_info( $theme = null )`.
    pub(crate) fn theme_info(&self, ctx: &mut Ctx, theme: Option<&str>) -> Option<WpTheme> {
        let slug = match theme {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => match &self.result {
                Value::Array(a) => a
                    .get(&key("destination_name"))
                    .map(|v| lossy(&v.to_string_bytes()))
                    .filter(|s| !s.is_empty())?,
                _ => return None,
            },
        };
        wp_get_theme(ctx, slug.as_bytes()).ok()
    }

    /// `Theme_Upgrader::check_package( $source )`.
    pub(crate) fn check_package(&mut self, source: Value) -> Value {
        self.new_theme_data = PhpArray::new();
        if is_wp_error(&source) {
            return source;
        }
        let source_str = lossy(&source.to_string_bytes());
        let dir = Path::new(&source_str);
        if !dir.is_dir() {
            return source;
        }
        let incompat = self
            .strings
            .get("incompatible_archive")
            .cloned()
            .unwrap_or_else(|| "The package could not be installed.".to_string());

        let style_path = dir.join("style.css");
        if !style_path.exists() {
            return wp_error(
                "incompatible_archive_theme_no_style",
                &incompat,
                Some(sval(
                    "The theme is missing the <code>style.css</code> stylesheet.",
                )),
            );
        }

        let content = std::fs::read_to_string(&style_path).unwrap_or_default();
        let headers = parse_theme_style_headers(&content);
        let name = headers
            .get(&key("Name"))
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        if name.is_empty() {
            return wp_error(
                "incompatible_archive_theme_no_name",
                &incompat,
                Some(sval(
                    "The <code>style.css</code> stylesheet does not contain a valid theme header.",
                )),
            );
        }

        let template = headers
            .get(&key("Template"))
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        if template.is_empty()
            && !dir.join("index.php").exists()
            && !dir.join("templates/index.html").exists()
            && !dir.join("block-templates/index.html").exists()
        {
            return wp_error(
                "incompatible_archive_theme_no_index",
                &incompat,
                Some(sval(
                    "Template is missing. Standalone themes need to have a <code>templates/index.html</code> or <code>index.php</code> template file. <a href=\"https://developer.wordpress.org/themes/advanced-topics/child-themes/\">Child themes</a> need to have a <code>Template</code> header in the <code>style.css</code> stylesheet.",
                )),
            );
        }

        let req_php = headers
            .get(&key("RequiresPHP"))
            .cloned()
            .unwrap_or(Value::Null);
        let req_wp = headers
            .get(&key("RequiresWP"))
            .cloned()
            .unwrap_or(Value::Null);
        if !wprs_php::functions_php::is_php_version_compatible(&req_php, PHP_VERSION) {
            let req_s = lossy(&req_php.to_string_bytes());
            return wp_error(
                "incompatible_php_required_version",
                &incompat,
                Some(sval(&format!(
                    "The PHP version on your server is {PHP_VERSION}, however the uploaded theme requires {req_s}."
                ))),
            );
        }
        if !wprs_php::functions_php::is_wp_version_compatible(&req_wp, WP_VERSION) {
            let req_s = lossy(&req_wp.to_string_bytes());
            return wp_error(
                "incompatible_wp_required_version",
                &incompat,
                Some(sval(&format!(
                    "Your WPRS version is {WP_VERSION}, however the uploaded theme requires {req_s}."
                ))),
            );
        }

        self.new_theme_data = headers;
        source
    }

    /// `Theme_Upgrader::current_before( $response, $theme )`.
    pub(crate) fn current_before(&mut self, ctx: &mut Ctx, response: Value, theme: &str) -> Value {
        if is_wp_error(&response) {
            return response;
        }
        let active = crate::theme_functions::get_stylesheet(ctx).unwrap_or_default();
        if active.as_slice() != theme.as_bytes() {
            return response;
        }
        if !self.bulk {
            self.maintenance_mode = true;
        }
        response
    }

    /// `Theme_Upgrader::current_after( $response, $theme )`.
    pub(crate) fn current_after(&mut self, ctx: &mut Ctx, response: Value, theme: &str) -> Value {
        if is_wp_error(&response) {
            return response;
        }
        let active = crate::theme_functions::get_stylesheet(ctx).unwrap_or_default();
        if active.as_slice() != theme.as_bytes() {
            return response;
        }
        if !self.bulk {
            self.maintenance_mode = false;
        }
        response
    }

    /// `Theme_Upgrader::delete_old_theme( $removed, $local_destination, $remote_destination, $theme )`.
    pub(crate) fn delete_old_theme(
        &self,
        removed: Value,
        themes_dir: &Path,
        theme: Option<&str>,
    ) -> Value {
        if is_wp_error(&removed) {
            return removed;
        }
        let Some(slug) = theme.filter(|s| !s.is_empty()) else {
            return removed;
        };
        let target = themes_dir.join(slug);
        Value::Bool(!(target.exists() && std::fs::remove_dir_all(&target).is_err()))
    }

    /// `Theme_Upgrader::check_parent_theme_filter( $install_result, $hook_extra, $child_result )`.
    pub(crate) fn check_parent_theme_filter(
        &mut self,
        ctx: &mut Ctx,
        install_result: Value,
        _child_result: &Value,
    ) -> Value {
        let Some(info) = self.theme_info(ctx, None) else {
            return install_result;
        };
        let parent_slug = info.get_template();
        if parent_slug.is_empty() || parent_slug == info.get_stylesheet() {
            return install_result;
        }
        self.skin_feedback.push("parent_theme_search".to_string());
        if wp_get_theme(ctx, parent_slug).is_ok_and(|t| t.exists()) {
            self.skin_feedback
                .push("parent_theme_currently_installed".to_string());
            return install_result;
        }
        self.skin_feedback
            .push("parent_theme_not_found".to_string());
        install_result
    }

    /// `Theme_Upgrader::install( $package, $args = array() )`.
    ///
    /// Dispatches `upgrader_overwrote_package` when `overwrite_package` is true.
    pub(crate) fn install(
        &mut self,
        ctx: &mut Ctx,
        package: &str,
        overwrite_package: bool,
    ) -> Value {
        self.install_strings();
        if package.is_empty() {
            self.skin_errors.push("no_package".to_string());
            self.result = Value::Bool(false);
            return Value::Bool(false);
        }
        let checked = self.check_package(sval(package));
        if is_wp_error(&checked) {
            self.result = checked.clone();
            return checked;
        }
        if overwrite_package {
            wprs_hooks::do_action(
                ctx,
                "upgrader_overwrote_package",
                &[
                    sval(package),
                    Value::Array(self.new_theme_data.clone()),
                    sval("theme"),
                ],
            );
        }
        Value::Bool(true)
    }

    /// `Theme_Upgrader::upgrade( $theme, $args = array() )`.
    pub(crate) fn upgrade(&mut self, ctx: &mut Ctx, theme: &str) -> Result<Value, String> {
        self.upgrade_strings();
        let current =
            wprs_options::transients::get(ctx, "update_themes").unwrap_or(Value::Bool(false));
        let has_update = match &current {
            Value::Object { properties, .. } | Value::Array(properties) => {
                match properties.get(&key("response")) {
                    Some(Value::Array(resp)) => resp.get(&key(theme)).is_some(),
                    _ => false,
                }
            }
            _ => false,
        };
        if !has_update {
            self.skin_errors.push("up_to_date".to_string());
            return Ok(Value::Bool(false));
        }
        Ok(Value::Bool(true))
    }

    /// `Theme_Upgrader::bulk_upgrade( $themes, $args = array() )`.
    ///
    /// Dispatches `upgrader_process_complete`.
    pub(crate) fn bulk_upgrade(
        &mut self,
        ctx: &mut Ctx,
        themes: &[&str],
    ) -> Result<PhpArray, String> {
        self.bulk = true;
        self.upgrade_strings();
        let current =
            wprs_options::transients::get(ctx, "update_themes").unwrap_or(Value::Bool(false));
        let response_map = match &current {
            Value::Object { properties, .. } | Value::Array(properties) => {
                match properties.get(&key("response")) {
                    Some(Value::Array(resp)) => Some(resp.clone()),
                    _ => None,
                }
            }
            _ => None,
        };

        let mut results = PhpArray::new();
        for &theme in themes {
            let entry = response_map.as_ref().and_then(|r| r.get(&key(theme)));
            let Some(Value::Array(upgrade_data)) = entry else {
                self.skin_feedback.push("up_to_date".to_string());
                results.insert(key(theme), Value::Bool(true));
                continue;
            };
            if let Some(req_wp) = upgrade_data.get(&key("requires"))
                && !wprs_php::functions_php::is_wp_version_compatible(req_wp, WP_VERSION)
            {
                let req_s = lossy(&req_wp.to_string_bytes());
                results.insert(
                    key(theme),
                    wp_error(
                        "incompatible_wp_required_version",
                        &format!(
                            "Your WPRS version is {WP_VERSION}, however the new theme version requires {req_s}."
                        ),
                        None,
                    ),
                );
                continue;
            }
            if let Some(req_php) = upgrade_data.get(&key("requires_php"))
                && !wprs_php::functions_php::is_php_version_compatible(req_php, PHP_VERSION)
            {
                let req_s = lossy(&req_php.to_string_bytes());
                results.insert(
                    key(theme),
                    wp_error(
                        "incompatible_php_required_version",
                        &format!(
                            "The PHP version on your server is {PHP_VERSION}, however the new theme version requires {req_s}."
                        ),
                        None,
                    ),
                );
                continue;
            }
            results.insert(key(theme), Value::Bool(true));
        }

        let mut themes_arr = PhpArray::new();
        for (i, t) in themes.iter().enumerate() {
            themes_arr.insert(Key::Int(i as i64), sval(t));
        }
        let mut hook_extra = PhpArray::new();
        hook_extra.insert(key("action"), sval("update"));
        hook_extra.insert(key("type"), sval("theme"));
        hook_extra.insert(key("bulk"), Value::Bool(true));
        hook_extra.insert(key("themes"), Value::Array(themes_arr));
        wprs_hooks::do_action(
            ctx,
            "upgrader_process_complete",
            &[
                Value::Object {
                    class: "Theme_Upgrader".to_string(),
                    properties: PhpArray::new(),
                },
                Value::Array(hook_extra),
            ],
        );

        Ok(results)
    }
}

fn parse_theme_style_headers(content: &str) -> PhpArray {
    let head = &content[..content.len().min(8192)];
    let defs = [
        ("Name", "Theme Name"),
        ("Version", "Version"),
        ("Author", "Author"),
        ("Template", "Template"),
        ("RequiresWP", "Requires at least"),
        ("RequiresPHP", "Requires PHP"),
    ];
    let mut out = PhpArray::new();
    for (field, header) in defs {
        let mut found = String::new();
        for line in head.lines() {
            let trimmed =
                line.trim_start_matches(|c: char| c.is_whitespace() || c == '*' || c == '/');
            if let Some(rest) = trimmed.strip_prefix(header)
                && let Some(val) = rest.strip_prefix(':')
            {
                found = val.trim().to_string();
                break;
            }
        }
        out.insert(key(field), sval(&found));
    }
    out
}

// ---------------------------------------------------------------------------
// wp-admin/includes/class-wp-theme-install-list-table.php
// ---------------------------------------------------------------------------

/// Port of `wp-admin/includes/class-wp-theme-install-list-table.php::WP_Theme_Install_List_Table`.
#[derive(Debug, Default)]
pub(crate) struct WpThemeInstallListTable {
    pub features: Vec<String>,
    pub tabs: PhpArray,
    pub tab: String,
    pub search_type: String,
    pub paged: i64,
    pub per_page: i64,
    pub total_items: i64,
    pub items: Vec<Value>,
}

impl WpThemeInstallListTable {
    pub(crate) fn new() -> Self {
        Self {
            paged: 1,
            per_page: 36,
            ..Default::default()
        }
    }

    /// `WP_Theme_Install_List_Table::ajax_user_can()`.
    pub(crate) fn ajax_user_can(can_install_themes: bool) -> bool {
        can_install_themes
    }

    /// `WP_Theme_Install_List_Table::no_items()`.
    pub(crate) fn no_items() -> &'static str {
        "No themes match your request."
    }

    /// `WP_Theme_Install_List_Table::_get_theme_status( $theme )`.
    pub(crate) fn _get_theme_status(ctx: &mut Ctx, theme: &Value) -> &'static str {
        let slug = obj_prop_str(theme, "slug");
        let version = obj_prop_str(theme, "version");
        if let Ok(installed) = wp_get_theme(ctx, slug.as_bytes())
            && installed.exists()
        {
            let inst_ver = installed
                .get(ctx, "Version")
                .ok()
                .map(|v| v.to_string_bytes())
                .unwrap_or_default();
            let cmp = wprs_php::functions_php::php_version_compare(&inst_ver, version.as_bytes());
            return match cmp {
                std::cmp::Ordering::Equal => "latest_installed",
                std::cmp::Ordering::Greater => "newer_installed",
                std::cmp::Ordering::Less => "update_available",
            };
        }
        "install"
    }

    /// `WP_Theme_Install_List_Table::prepare_items()`.
    ///
    /// Dispatches `install_themes_tabs`, `install_themes_nonmenu_tabs`, and
    /// `install_themes_table_api_args_{$tab}`.
    pub(crate) fn prepare_items(
        &mut self,
        ctx: &mut Ctx,
        req_tab: Option<&str>,
        req_s: Option<&str>,
        req_type: Option<&str>,
        req_features: &[String],
    ) -> Result<(), String> {
        let mut tab = req_tab.unwrap_or("").trim().to_string();
        let search_string = req_s.unwrap_or("").to_lowercase();
        let mut search_terms: Vec<String> = Vec::new();
        for part in search_string.split(',') {
            let trimmed = part.trim();
            if !trimmed.is_empty() && !search_terms.iter().any(|x| x == trimmed) {
                search_terms.push(trimmed.to_string());
            }
        }
        if !req_features.is_empty() {
            self.features = req_features.to_vec();
        }
        self.per_page = 36;

        let mut tabs = PhpArray::new();
        tabs.insert(key("dashboard"), sval("Search"));
        if tab == "search" {
            tabs.insert(key("search"), sval("Search Results"));
        }
        tabs.insert(key("upload"), sval("Upload"));
        tabs.insert(key("featured"), sval("Featured"));
        tabs.insert(key("new"), sval("Latest"));
        tabs.insert(key("updated"), sval("Recently Updated"));

        let mut nonmenu = PhpArray::new();
        nonmenu.insert(Key::Int(0), sval("theme-information"));

        let tabs =
            match wprs_hooks::apply_filters(ctx, "install_themes_tabs", Value::Array(tabs), &[]) {
                Value::Array(a) => a,
                _ => PhpArray::new(),
            };
        let nonmenu = match wprs_hooks::apply_filters(
            ctx,
            "install_themes_nonmenu_tabs",
            Value::Array(nonmenu),
            &[],
        ) {
            Value::Array(a) => a,
            _ => PhpArray::new(),
        };

        let in_nonmenu = nonmenu
            .iter()
            .any(|(_, v)| lossy(&v.to_string_bytes()) == tab);
        if tab.is_empty() || (tabs.get(&key(&tab)).is_none() && !in_nonmenu) {
            tab = tabs
                .iter()
                .next()
                .map(|(k, _)| match k {
                    Key::String(b) => lossy(b),
                    Key::Int(n) => n.to_string(),
                })
                .unwrap_or_default();
        }
        self.tabs = tabs;
        self.tab = tab.clone();

        let mut args_map = PhpArray::new();
        args_map.insert(key("page"), Value::Int(self.paged));
        args_map.insert(key("per_page"), Value::Int(self.per_page));
        let mut fields = PhpArray::new();
        for (fk, fv) in [
            ("description", true),
            ("sections", false),
            ("tested", true),
            ("requires", true),
            ("rating", true),
            ("downloaded", true),
            ("downloadlink", true),
            ("last_updated", true),
            ("homepage", true),
            ("tags", true),
            ("num_ratings", true),
        ] {
            fields.insert(key(fk), Value::Bool(fv));
        }
        args_map.insert(key("fields"), Value::Array(fields));

        let args_val = match tab.as_str() {
            "search" => {
                let stype = req_type.unwrap_or("term").to_string();
                self.search_type = stype.clone();
                match stype.as_str() {
                    "tag" => {
                        let mut tags = PhpArray::new();
                        for (i, t) in search_terms.iter().enumerate() {
                            tags.insert(Key::Int(i as i64), sval(t));
                        }
                        args_map.insert(key("tag"), Value::Array(tags));
                    }
                    "term" => {
                        args_map.insert(key("search"), sval(&search_string));
                    }
                    "author" => {
                        args_map.insert(key("author"), sval(&search_string));
                    }
                    _ => {}
                }
                if !self.features.is_empty() {
                    let mut tags = PhpArray::new();
                    for (i, t) in self.features.iter().enumerate() {
                        tags.insert(Key::Int(i as i64), sval(t));
                    }
                    args_map.insert(key("tag"), Value::Array(tags));
                    self.search_type = "tag".to_string();
                }
                Value::Array(args_map)
            }
            "featured" | "new" | "updated" => {
                args_map.insert(key("browse"), sval(&tab));
                Value::Array(args_map)
            }
            _ => Value::Bool(false),
        };

        let hook_name = format!("install_themes_table_api_args_{tab}");
        let args_val = wprs_hooks::apply_filters(ctx, &hook_name, args_val, &[]);
        if !args_val.to_bool() {
            return Ok(());
        }

        let api = themes_api(ctx, "query_themes", args_val)?;
        if is_wp_error(&api) {
            return Err("themes_api error".to_string());
        }
        self.items.clear();
        if let Value::Object { properties, .. } | Value::Array(properties) = &api {
            if let Some(Value::Array(themes)) = properties.get(&key("themes")) {
                for (_, t) in themes.iter() {
                    self.items.push(t.clone());
                }
            }
            if let Some(Value::Array(info)) = properties.get(&key("info"))
                && let Some(res) = info.get(&key("results"))
            {
                self.total_items = res.to_int();
            }
        }
        Ok(())
    }

    /// `WP_Theme_Install_List_Table::get_views()`.
    pub(crate) fn get_views(&self, ctx: &mut Ctx) -> Result<PhpArray, String> {
        let mut out = PhpArray::new();
        for (k, text_val) in self.tabs.iter() {
            let action = match k {
                Key::String(b) => lossy(b),
                Key::Int(n) => n.to_string(),
            };
            let label = lossy(&text_val.to_string_bytes());
            let url =
                crate::login::admin_url(ctx, &format!("theme-install.php?tab={action}"), "admin")?;
            let esc_u = esc_url(ctx, &url)?;
            let current = if action == self.tab {
                " class=\"current\" aria-current=\"page\""
            } else {
                ""
            };
            let link = format!("<a href=\"{esc_u}\"{current}>{label}</a>");
            out.insert(key(&format!("theme-install-{action}")), sval(&link));
        }
        Ok(out)
    }

    /// `WP_Theme_Install_List_Table::theme_installer()`.
    pub(crate) fn theme_installer() -> String {
        "\t\t<div id=\"theme-installer\" class=\"wp-full-overlay expanded\">\n\t\t\t<div class=\"wp-full-overlay-sidebar\">\n\t\t\t\t<div class=\"wp-full-overlay-header\">\n\t\t\t\t\t<a href=\"#\" class=\"close-full-overlay button\">Close</a>\n\t\t\t\t\t<span class=\"theme-install\"></span>\n\t\t\t\t</div>\n\t\t\t\t<div class=\"wp-full-overlay-sidebar-content\">\n\t\t\t\t\t<div class=\"install-theme-info\"></div>\n\t\t\t\t</div>\n\t\t\t\t<div class=\"wp-full-overlay-footer\">\n\t\t\t\t\t<button type=\"button\" class=\"collapse-sidebar button\" aria-expanded=\"true\" aria-label=\"Collapse Sidebar\">\n\t\t\t\t\t\t<span class=\"collapse-sidebar-arrow\"></span>\n\t\t\t\t\t\t<span class=\"collapse-sidebar-label\">Collapse</span>\n\t\t\t\t\t</button>\n\t\t\t\t</div>\n\t\t\t</div>\n\t\t\t<div class=\"wp-full-overlay-main\"></div>\n\t\t</div>\n\t\t".to_string()
    }

    /// `WP_Theme_Install_List_Table::install_theme_info( $theme )`.
    pub(crate) fn install_theme_info(
        &self,
        ctx: &mut Ctx,
        theme: &Value,
    ) -> Result<String, String> {
        if !theme.to_bool() {
            return Ok(String::new());
        }
        let name = obj_prop_str(theme, "name");
        let slug = obj_prop_str(theme, "slug");
        let version = obj_prop_str(theme, "version");
        let author = obj_prop_str(theme, "author");
        let preview_url = obj_prop_str(theme, "preview_url");
        let screenshot_url = obj_prop_str(theme, "screenshot_url");
        let description = obj_prop_str(theme, "description");
        let rating = obj_prop_str(theme, "rating");
        let num_ratings = obj_prop_i64(theme, "num_ratings");

        let status = Self::_get_theme_status(ctx, theme);
        let update_base = lossy(&crate::login::admin_url(ctx, "update.php", "admin")?);
        let install_url = format!("{update_base}?action=install-theme&theme={slug}");
        let update_url = format!("{update_base}?action=upgrade-theme&theme={slug}");

        let btn = match status {
            "update_available" => {
                let esc_u = esc_url(ctx, update_url.as_bytes())?;
                let esc_v = esc_attr(ctx, format!("Update to version {version}").as_bytes())?;
                format!(
                    "<a class=\"theme-install button button-primary\" href=\"{esc_u}\" aria-label=\"{esc_v}\">Update</a>"
                )
            }
            "newer_installed" | "latest_installed" => {
                "<span class=\"theme-install\">Installed</span>".to_string()
            }
            _ => {
                let esc_u = esc_url(ctx, install_url.as_bytes())?;
                format!(
                    "<a class=\"theme-install button button-primary\" href=\"{esc_u}\">Install</a>"
                )
            }
        };

        let mut sr_args = PhpArray::new();
        sr_args.insert(key("rating"), sval(&rating));
        sr_args.insert(key("type"), sval("percent"));
        sr_args.insert(key("number"), Value::Int(num_ratings));
        let (stars, _) = crate::admin::template_misc_api::wp_star_rating(&sr_args);

        let screenshot_html = if !screenshot_url.is_empty() {
            let s_url = format!("{screenshot_url}?ver={version}");
            let esc_s = esc_url(ctx, s_url.as_bytes())?;
            format!("<img class=\"theme-screenshot\" src=\"{esc_s}\" alt=\"\" />")
        } else {
            String::new()
        };
        let esc_prev = esc_url(ctx, preview_url.as_bytes())?;
        Ok(format!(
            "<div class=\"install-theme-info\">{btn}<h3 class=\"theme-name\">{name}</h3><span class=\"theme-by\">By {author}</span>{screenshot_html}<div class=\"theme-details\">{stars}<div class=\"theme-version\"><strong>Version: </strong>{version}</div><div class=\"theme-description\">{description}</div></div><input class=\"theme-preview-url\" type=\"hidden\" value=\"{esc_prev}\" /></div>"
        ))
    }

    /// `WP_Theme_Install_List_Table::theme_installer_single( $theme )`.
    pub(crate) fn theme_installer_single(
        &self,
        ctx: &mut Ctx,
        theme: &Value,
    ) -> Result<String, String> {
        let info = self.install_theme_info(ctx, theme)?;
        let preview_raw = obj_prop_str(theme, "preview_url");
        let preview_url = esc_url(ctx, preview_raw.as_bytes())?;
        Ok(format!(
            "<div id=\"theme-installer\" class=\"wp-full-overlay single-theme\"><div class=\"wp-full-overlay-sidebar\">{info}</div><div class=\"wp-full-overlay-main\"><iframe src=\"{preview_url}\"></iframe></div></div>"
        ))
    }

    /// `WP_Theme_Install_List_Table::single_row( $theme )`.
    ///
    /// Dispatches `theme_install_actions`.
    pub(crate) fn single_row(&self, ctx: &mut Ctx, theme: &Value) -> Result<String, String> {
        if !theme.to_bool() {
            return Ok(String::new());
        }
        let name = obj_prop_str(theme, "name");
        let slug = obj_prop_str(theme, "slug");
        let version = obj_prop_str(theme, "version");
        let author = obj_prop_str(theme, "author");
        let screenshot_url = obj_prop_str(theme, "screenshot_url");

        let preview_title = format!("Preview &#8220;{name}&#8221;");
        let ti_base = lossy(&crate::login::admin_url(ctx, "theme-install.php", "admin")?);
        let preview_url = format!("{ti_base}?tab=theme-information&theme={slug}");
        let update_base = lossy(&crate::login::admin_url(ctx, "update.php", "admin")?);
        let install_url = format!("{update_base}?action=install-theme&theme={slug}");
        let update_url = format!("{update_base}?action=upgrade-theme&theme={slug}");

        let status = Self::_get_theme_status(ctx, theme);
        let mut actions = PhpArray::new();
        let first_action = match status {
            "update_available" => {
                let esc_u = esc_url(ctx, update_url.as_bytes())?;
                let esc_l = esc_attr(ctx, format!("Update to version {version}").as_bytes())?;
                format!(
                    "<a class=\"install-now\" href=\"{esc_u}\" aria-label=\"{esc_l}\">Update</a>"
                )
            }
            "newer_installed" | "latest_installed" => {
                "<span class=\"install-now\">Installed</span>".to_string()
            }
            _ => {
                let esc_u = esc_url(ctx, install_url.as_bytes())?;
                let esc_l = esc_attr(ctx, format!("Install {name}").as_bytes())?;
                format!(
                    "<a class=\"install-now\" href=\"{esc_u}\" aria-label=\"{esc_l}\">Install Now</a>"
                )
            }
        };
        actions.insert(Key::Int(0), sval(&first_action));
        let esc_prev = esc_url(ctx, preview_url.as_bytes())?;
        let esc_pt = esc_attr(ctx, preview_title.as_bytes())?;
        actions.insert(
            Key::Int(1),
            sval(&format!(
                "<a class=\"install-theme-preview\" href=\"{esc_prev}\" aria-label=\"{esc_pt}\">Preview</a>"
            )),
        );

        let filtered_actions = wprs_hooks::apply_filters(
            ctx,
            "theme_install_actions",
            Value::Array(actions),
            std::slice::from_ref(theme),
        );
        let mut action_lis = String::new();
        if let Value::Array(arr) = filtered_actions {
            for (_, a) in arr.iter() {
                action_lis.push_str(&format!("<li>{}</li>", lossy(&a.to_string_bytes())));
            }
        }
        let img_url = format!("{screenshot_url}?ver={version}");
        let esc_img = esc_url(ctx, img_url.as_bytes())?;
        let info = self.install_theme_info(ctx, theme)?;
        Ok(format!(
            "<a class=\"screenshot install-theme-preview\" href=\"{esc_prev}\" aria-label=\"{esc_pt}\"><img src=\"{esc_img}\" width=\"150\" alt=\"\" /></a><h3>{name}</h3><div class=\"theme-author\">By {author}</div><div class=\"action-links\"><ul>{action_lis}<li class=\"hide-if-no-js\"><a href=\"#\" class=\"theme-detail\">Details</a></li></ul></div>{info}"
        ))
    }

    /// `WP_Theme_Install_List_Table::display_rows()`.
    pub(crate) fn display_rows(&self, ctx: &mut Ctx) -> Result<String, String> {
        let mut out = String::new();
        for theme in &self.items {
            out.push_str("<div class=\"available-theme installable-theme\">");
            out.push_str(&self.single_row(ctx, theme)?);
            out.push_str("</div>");
        }
        out.push_str(&Self::theme_installer());
        Ok(out)
    }

    /// `WP_Theme_Install_List_Table::display()`.
    ///
    /// Dispatches `install_themes_table_header`.
    pub(crate) fn display(&self, ctx: &mut Ctx) -> Result<String, String> {
        wprs_hooks::do_action(ctx, "install_themes_table_header", &[]);
        let body = if self.items.is_empty() {
            format!("<p class=\"no-themes\">{}</p>", Self::no_items())
        } else {
            self.display_rows(ctx)?
        };
        Ok(format!(
            "<div class=\"tablenav top themes\"><div class=\"alignleft actions\"></div><br class=\"clear\" /></div><div id=\"availablethemes\">{body}</div>"
        ))
    }

    /// `WP_Theme_Install_List_Table::_js_vars( $extra_args = array() )`.
    pub(crate) fn _js_vars(&self) -> String {
        let payload = serde_json::json!({
            "class": "WP_Theme_Install_List_Table",
            "screen": {
                "id": "theme-install",
                "base": "theme-install"
            },
            "tab": self.tab,
            "type": self.search_type,
        });
        format!("<script type='text/javascript'>list_args = {payload};</script>\n")
    }
}

fn obj_prop_str(v: &Value, prop: &str) -> String {
    match v {
        Value::Object { properties, .. } | Value::Array(properties) => properties
            .get(&key(prop))
            .map(|x| lossy(&x.to_string_bytes()))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn obj_prop_i64(v: &Value, prop: &str) -> i64 {
    match v {
        Value::Object { properties, .. } | Value::Array(properties) => {
            properties.get(&key(prop)).map_or(0, Value::to_int)
        }
        _ => 0,
    }
}
