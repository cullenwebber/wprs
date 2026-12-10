//! Widgets, nav-menus, themes, and list-table Ajax actions of
//! wp-admin/includes/ajax-actions.php:
//! `widgets-order`, `save-widget`, `menu-locations-save`, `add-menu-item`,
//! `menu-get-metabox`, `menu-quick-search`, `query-themes`, `fetch-list`.
use super::edit::esc_textarea;
use super::options::Request;
use super::page::{esc_attr, lossy, option, option_bytes, wp_json_encode};
use super::terms::{ajax_die, ajax_nonce_ok, ajax_prelude, ajax_response};
use super::{Result, require_unhooked, unsupported};
use crate::{Ctx, login};
use chrono::DateTime;
use serde_json::{Map, Value as Json};
use wprs_auth::cookie::AuthContext as _;
use wprs_feeds::Response;
use wprs_model::meta::{self, MetaType};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::cache::{MetaGroup, clean_meta_cache};
use wprs_query::{QueryContext as _, Row};

const POST_ACTIONS: [&str; 9] = [
    "widgets-order",
    "save-widget",
    "update-widget",
    "delete-inactive-widgets",
    "menu-locations-save",
    "add-menu-item",
    "menu-get-metabox",
    "menu-quick-search",
    "query-themes",
];

fn matched_action(ctx: &Ctx, query: &str) -> Option<&'static str> {
    if ctx.method == "POST" {
        let post = wprs_php::functions::parse_str_arrays(&ctx.rest_body.0);
        if let Some(Value::String(a)) = post.get(&Key::String(b"action".to_vec())) {
            return POST_ACTIONS.iter().copied().find(|n| n.as_bytes() == a);
        }
        return None;
    }
    if ctx.method == "GET" {
        let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
        if let Some(Value::String(a)) = get.get(&Key::String(b"action".to_vec()))
            && a == b"fetch-list"
        {
            return Some("fetch-list");
        }
    }
    None
}

/// admin-ajax.php for widgets, nav-menus, query-themes, and fetch-list;
/// `None` leaves the request to the other handlers.
pub(crate) fn serve(ctx: &mut Ctx, query: &str) -> Result<Option<Response>> {
    let Some(action) = matched_action(ctx, query) else {
        return Ok(None);
    };
    if ctx.method == "POST"
        && !ctx.rest_body.1.as_ref().is_some_and(|v| {
            v.split(|b| *b == b';').next().is_some_and(|v| {
                v.trim_ascii()
                    .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
            })
        })
    {
        return unsupported("admin-ajax.php bodies outside form encoding");
    }
    let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
    let post = if ctx.method == "POST" {
        wprs_php::functions::parse_str_arrays(&ctx.rest_body.0)
    } else {
        PhpArray::new()
    };
    let request = Request { get, post };
    ajax_prelude(ctx, action)?;
    match action {
        "widgets-order" => widgets_order(ctx, &request).map(Some),
        "save-widget" => save_widget(ctx, &request).map(Some),
        "update-widget" => update_widget(ctx, &request).map(Some),
        "delete-inactive-widgets" => delete_inactive_widgets(ctx, &request).map(Some),
        "menu-locations-save" => menu_locations_save(ctx, &request).map(Some),
        "add-menu-item" => add_menu_item(ctx, &request).map(Some),
        "menu-get-metabox" => menu_get_metabox(ctx, &request).map(Some),
        "menu-quick-search" => menu_quick_search(ctx, &request).map(Some),
        "query-themes" => query_themes(ctx, &request).map(Some),
        "fetch-list" => fetch_list(ctx, &request).map(Some),
        _ => unreachable!(),
    }
}

fn can(ctx: &mut Ctx, cap: &str, args: &[Value]) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), args).map_err(|e| e.to_string())
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn posted<'a>(request: &'a Request, name: &str) -> Option<&'a Value> {
    request.post.get(&key(name))
}

fn posted_bytes(request: &Request, name: &str) -> Vec<u8> {
    match posted(request, name) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Int(n)) => n.to_string().into_bytes(),
        _ => Vec::new(),
    }
}

fn posted_str(request: &Request, name: &str) -> String {
    lossy(&posted_bytes(request, name))
}

fn value_bytes(v: &Value) -> Vec<u8> {
    match v {
        Value::String(s) => s.clone(),
        Value::Int(n) => n.to_string().into_bytes(),
        Value::Float(f) => f.to_string().into_bytes(),
        Value::Bool(true) => b"1".to_vec(),
        _ => Vec::new(),
    }
}

fn field(row: &Row, name: &str) -> Vec<u8> {
    row.iter()
        .find(|(column, _)| column == name)
        .and_then(|(_, value)| value.clone())
        .unwrap_or_default()
}

fn int(bytes: &[u8]) -> i64 {
    Value::String(bytes.to_vec()).to_int()
}

fn local_now(ctx: &mut Ctx) -> Result<chrono::NaiveDateTime> {
    let now = ctx.now();
    let utc = DateTime::from_timestamp(now, 0)
        .ok_or_else(|| "timestamp out of range".to_string())?
        .naive_utc();
    let tz = lossy(&option_bytes(ctx, "timezone_string")?);
    if !tz.is_empty()
        && let Ok(zone) = tz.parse::<chrono_tz::Tz>()
    {
        return Ok(
            DateTime::<chrono::Utc>::from_naive_utc_and_offset(utc, chrono::Utc)
                .with_timezone(&zone)
                .naive_local(),
        );
    }
    let offset = match option(ctx, "gmt_offset")? {
        Value::Int(n) => n as f64,
        Value::Float(n) => n,
        Value::String(s) => String::from_utf8_lossy(&s).parse().unwrap_or(0.0),
        _ => 0.0,
    };
    Ok(utc + chrono::Duration::seconds((offset * 3600.0).round() as i64))
}

fn sanitize_key_str(s: &[u8]) -> String {
    let mut out = String::new();
    for &b in s {
        let low = b.to_ascii_lowercase();
        if low.is_ascii_lowercase() || low.is_ascii_digit() || low == b'_' || low == b'-' {
            out.push(low as char);
        }
    }
    out
}

fn sanitize_html_class_str(s: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'%'
            && i + 2 < s.len()
            && s[i + 1].is_ascii_hexdigit()
            && s[i + 2].is_ascii_hexdigit()
        {
            i += 3;
            continue;
        }
        let b = s[i];
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
            out.push(b as char);
        }
        i += 1;
    }
    out
}

fn sanitize_text(ctx: &mut Ctx, s: &[u8]) -> Result<Vec<u8>> {
    match wprs_formatting::text::sanitize_text_field(ctx, Value::String(s.to_vec()))
        .map_err(|e| e.to_string())?
    {
        Value::String(out) => Ok(out),
        _ => unsupported("non-string sanitize_text_field result"),
    }
}

fn send_json(ctx: &mut Ctx, status: u16, value: &Json) -> Result<Response> {
    let body = wp_json_encode(value);
    ajax_response(ctx, status, "application/json", body.into_bytes())
}

// =========================================================================
// 1. widgets-order
// =========================================================================

fn widgets_order(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "save-sidebar-widgets", "savewidgets")? {
        return ajax_die(ctx, 403, "-1");
    }
    if !can(ctx, "edit_theme_options", &[])? {
        return ajax_die(ctx, 200, "-1");
    }
    let Some(Value::Array(raw_sidebars)) = posted(request, "sidebars") else {
        return ajax_die(ctx, 200, "-1");
    };
    let mut sidebars = PhpArray::new();
    for (k, val) in raw_sidebars.iter() {
        let mut sidebar = PhpArray::new();
        if val.to_bool() {
            let bytes = value_bytes(val);
            for (idx, part) in bytes.split(|&b| b == b',').enumerate() {
                if !part.windows(7).any(|w| w == b"widget-") {
                    continue;
                }
                let start = part.iter().position(|&b| b == b'_').map_or(1, |p| p + 1);
                let widget_id = if start <= part.len() {
                    part[start..].to_vec()
                } else {
                    Vec::new()
                };
                sidebar.insert(Key::Int(idx as i64), Value::String(widget_id));
            }
        }
        sidebars.insert(k.clone(), Value::Array(sidebar));
    }
    wp_set_sidebars_widgets(ctx, sidebars)?;
    ajax_die(ctx, 200, "1")
}

/// wp_ajax_delete_inactive_widgets().
fn delete_inactive_widgets(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(
        ctx,
        request,
        "remove-inactive-widgets",
        "removeinactivewidgets",
    )? {
        return ajax_die(ctx, 403, "-1");
    }
    if !can(ctx, "edit_theme_options", &[])? {
        return ajax_die(ctx, 200, "-1");
    }
    for hook in ["load-widgets.php", "widgets.php", "sidebar_admin_setup"] {
        require_unhooked(ctx, hook)?;
    }
    let mut sidebars = wp_get_sidebars_widgets(ctx)?;
    let inactive_ids: Vec<(Key, Vec<u8>)> = match sidebars.get(&key("wp_inactive_widgets")) {
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|(k, v)| (k.clone(), value_bytes(v)))
            .collect(),
        _ => Vec::new(),
    };
    for (item_key, widget_id) in inactive_ids {
        let id_str = lossy(&widget_id);
        if let Some((id_base, multi_number)) = id_str.rsplit_once('-') {
            let opt_name = format!("widget_{id_base}");
            if let Value::Array(mut widget) = option(ctx, &opt_name)? {
                let k = multi_number
                    .parse::<i64>()
                    .map_or_else(|_| key(multi_number), Key::Int);
                widget.remove(&k);
                wprs_options::update(ctx, &opt_name, Value::Array(widget), &Value::Null)
                    .map_err(|e| e.to_string())?;
            }
        }
        if let Some(Value::Array(inactive)) = sidebars.get_mut(&key("wp_inactive_widgets")) {
            inactive.remove(&item_key);
        }
    }
    wp_set_sidebars_widgets(ctx, sidebars)?;
    ajax_die(ctx, 200, "")
}

fn wp_get_sidebars_widgets(ctx: &mut Ctx) -> Result<PhpArray> {
    require_unhooked(ctx, "sidebars_widgets")?;
    let mut sidebars = match option(ctx, "sidebars_widgets")? {
        Value::Array(arr) => arr,
        _ => PhpArray::new(),
    };
    sidebars.remove(&key("array_version"));
    Ok(sidebars)
}

fn wp_set_sidebars_widgets(ctx: &mut Ctx, mut sidebars: PhpArray) -> Result<()> {
    if sidebars.get(&key("array_version")).is_none() {
        sidebars.insert(key("array_version"), Value::Int(3));
    }
    wprs_options::update(
        ctx,
        "sidebars_widgets",
        Value::Array(sidebars),
        &Value::Null,
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// =========================================================================
// 2. save-widget
// =========================================================================

const CORE_WIDGETS: &[(&str, &str, Option<&str>)] = &[
    ("pages", "widget_pages", None),
    ("calendar", "widget_calendar", None),
    ("archives", "widget_archives", None),
    ("media_audio", "widget_media_audio", None),
    ("media_image", "widget_media_image", None),
    ("media_gallery", "widget_media_gallery", None),
    ("media_video", "widget_media_video", None),
    ("meta", "widget_meta", None),
    ("search", "widget_search", None),
    ("text", "widget_text", None),
    ("categories", "widget_categories", None),
    (
        "recent-posts",
        "widget_recent-posts",
        Some("widget_recent_entries"),
    ),
    (
        "recent-comments",
        "widget_recent-comments",
        Some("widget_recent_comments"),
    ),
    ("rss", "widget_rss", None),
    ("tag_cloud", "widget_tag_cloud", None),
    ("nav_menu", "widget_nav_menu", None),
    ("custom_html", "widget_custom_html", None),
    ("block", "widget_block", None),
];

fn widget_option_name(id_base: &str) -> Option<(&'static str, Option<&'static str>)> {
    CORE_WIDGETS
        .iter()
        .find(|(base, _, _)| *base == id_base)
        .map(|(_, opt, alt)| (*opt, *alt))
}

fn get_widget_settings(ctx: &mut Ctx, id_base: &str) -> Result<Option<PhpArray>> {
    let Some((opt_name, alt_name)) = widget_option_name(id_base) else {
        return Ok(None);
    };
    let val = option(ctx, opt_name)?;
    let mut settings = if val == Value::Bool(false) {
        let mut s = PhpArray::new();
        if let Some(alt) = alt_name {
            if let Value::Array(arr) = option(ctx, alt)? {
                s = arr;
            }
            wprs_options::delete(ctx, alt).map_err(|e| e.to_string())?;
        }
        save_widget_settings(ctx, opt_name, &s)?;
        s
    } else if let Value::Array(arr) = val {
        arr
    } else {
        PhpArray::new()
    };
    settings.remove(&key("_multiwidget"));
    settings.remove(&key("__i__"));
    Ok(Some(settings))
}

fn save_widget_settings(ctx: &mut Ctx, opt_name: &str, settings: &PhpArray) -> Result<()> {
    let mut out = settings.clone();
    out.insert(key("_multiwidget"), Value::Int(1));
    wprs_options::update(ctx, opt_name, Value::Array(out), &Value::Null)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Checks if `$widget_id` is registered in `$wp_registered_widgets` before
/// update_callback runs, and returns its instance number (`-1` for the empty
/// placeholder).
fn registered_widget_number(settings: &PhpArray, id_base: &str, widget_id: &str) -> Option<i64> {
    let mut has_numeric = false;
    for (k, _) in settings.iter() {
        let num = match k {
            Key::Int(n) => Some(*n),
            Key::String(s) if Value::String(s.clone()).numeric_value().is_some() => {
                Some(Value::String(s.clone()).to_int())
            }
            _ => None,
        };
        if let Some(n) = num {
            has_numeric = true;
            if format!("{id_base}-{n}") == widget_id {
                return Some(n);
            }
        }
    }
    if !has_numeric && format!("{id_base}-1") == widget_id {
        return Some(-1);
    }
    None
}

fn save_widget(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "save-sidebar-widgets", "savewidgets")? {
        return ajax_die(ctx, 403, "-1");
    }
    if !can(ctx, "edit_theme_options", &[])? || posted(request, "id_base").is_none() {
        return ajax_die(ctx, 200, "-1");
    }
    for hook in [
        "load-widgets.php",
        "widgets.php",
        "sidebar_admin_setup",
        "widget_update_callback",
        "widget_form_callback",
        "in_widget_form",
        "delete_widget",
    ] {
        require_unhooked(ctx, hook)?;
    }

    let id_base = posted_str(request, "id_base");
    let mut widget_id = posted_str(request, "widget-id");
    let sidebar_id = posted_str(request, "sidebar");
    let multi_number = posted(request, "multi_number")
        .filter(|v| v.to_bool())
        .map_or(0, Value::to_int);
    let widget_number = posted(request, "widget_number").map_or(0, Value::to_int);
    let widget_field = format!("widget-{id_base}");
    let mut settings_post = match posted(request, &widget_field) {
        Some(Value::Array(arr)) => Some(arr.clone()),
        _ => None,
    };
    let error = "<p>An error has occurred. Please reload the page and try again.</p>";

    let mut sidebars = wp_get_sidebars_widgets(ctx)?;
    let mut sidebar = match sidebars.get(&key(&sidebar_id)) {
        Some(Value::Array(arr)) => arr.clone(),
        _ => PhpArray::new(),
    };

    let all_instances = get_widget_settings(ctx, &id_base)?;
    let registered_before = all_instances
        .as_ref()
        .and_then(|s| registered_widget_number(s, &id_base, &widget_id));

    let is_delete = posted(request, "delete_widget").is_some_and(Value::to_bool);
    if is_delete {
        let Some(reg_num) = registered_before else {
            return ajax_die(ctx, 200, error);
        };
        // array_diff( $sidebar, array( $widget_id ) ) preserves keys.
        let mut kept = PhpArray::new();
        for (k, v) in sidebar.iter() {
            if value_bytes(v) != widget_id.as_bytes() {
                kept.insert(k.clone(), v.clone());
            }
        }
        sidebar = kept;
        if let Some((opt_name, _)) = widget_option_name(&id_base)
            && let Some(mut instances) = all_instances
        {
            if format!("{id_base}-{reg_num}") == widget_id {
                instances.remove(&Key::Int(reg_num));
            }
            save_widget_settings(ctx, opt_name, &instances)?;
        }
        sidebars.insert(key(&sidebar_id), Value::Array(sidebar));
        wp_set_sidebars_widgets(ctx, sidebars)?;
        return ajax_die(ctx, 200, &format!("deleted:{widget_id}"));
    }

    let first_entry = settings_post
        .as_ref()
        .and_then(|arr| arr.iter().next())
        .map(|(k, v)| (k.clone(), v.clone()));
    if let Some((first_key, first_val)) = first_entry {
        let key_str = match &first_key {
            Key::String(s) => lossy(s),
            Key::Int(n) => n.to_string(),
        };
        if key_str.contains("__i__") || key_str.contains("%i%") {
            if multi_number == 0 {
                return ajax_die(ctx, 200, error);
            }
            let mut replaced = PhpArray::new();
            replaced.insert(Key::Int(multi_number), first_val);
            settings_post = Some(replaced);
            widget_id = format!("{id_base}-{multi_number}");
            let next_idx = sidebar
                .iter()
                .filter_map(|(k, _)| match k {
                    Key::Int(n) => Some(*n + 1),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            sidebar.insert(
                Key::Int(next_idx),
                Value::String(widget_id.as_bytes().to_vec()),
            );
        }
    }

    // Run WP_Widget::update_callback() if id_base is a registered core widget.
    if let Some((opt_name, _)) = widget_option_name(&id_base)
        && let Some(mut instances) = all_instances
    {
        let target: Option<(i64, PhpArray)> = if let Some(arr) = &settings_post {
            arr.iter().next().map(|(k, v)| {
                let n = match k {
                    Key::Int(n) => *n,
                    Key::String(s) => Value::String(s.clone()).to_int(),
                };
                let inst = match v {
                    Value::Array(a) => a.clone(),
                    _ => PhpArray::new(),
                };
                (n, inst)
            })
        } else {
            let num = if multi_number != 0 {
                multi_number
            } else {
                widget_number
            };
            Some((num, PhpArray::new()))
        };
        if let Some((num, new_instance)) = target {
            let old_instance = match instances.get(&Key::Int(num)) {
                Some(Value::Array(a)) => a.clone(),
                _ => PhpArray::new(),
            };
            let updated = update_core_widget(ctx, &id_base, &new_instance, &old_instance)?;
            instances.insert(Key::Int(num), Value::Array(updated));
        }
        save_widget_settings(ctx, opt_name, &instances)?;

        if posted(request, "add_new").is_some_and(Value::to_bool) {
            return ajax_die(ctx, 200, "");
        }
        if let Some(reg_num) = registered_before {
            let form_html = render_core_widget_form(ctx, &id_base, reg_num, &instances)?;
            return ajax_die(ctx, 200, &form_html);
        }
        return ajax_die(ctx, 200, "");
    }

    if posted(request, "add_new").is_some_and(Value::to_bool) {
        return ajax_die(ctx, 200, "");
    }
    ajax_die(ctx, 200, "")
}

/// `wp_ajax_update_widget()` -> `WP_Customize_Widgets::wp_ajax_update_widget()`.
/// Updates a widget instance in memory via its update callback, renders its
/// updated form, and returns `{success: true, data: {form, instance}}` without
/// writing to the options table.
fn update_widget(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "update-widget", "nonce")? {
        return ajax_die(ctx, 403, "-1");
    }
    if !can(ctx, "edit_theme_options", &[])? {
        return ajax_die(ctx, 200, "-1");
    }
    let widget_id = posted_str(request, "widget-id");
    if widget_id.is_empty() {
        return send_json(
            ctx,
            200,
            &serde_json::json!({"success": false, "data": "missing_widget-id"}),
        );
    }
    for hook in ["load-widgets.php", "widgets.php", "sidebar_admin_setup"] {
        require_unhooked(ctx, hook)?;
    }

    let (id_base, number) = parse_customize_widget_id(&widget_id);
    let field_name = format!("widget-{id_base}");
    if let Some(Value::Array(arr)) = request.post.get(&key(&field_name))
        && let Some((first_key, _)) = arr.iter().next()
    {
        let kstr = match first_key {
            Key::Int(n) => n.to_string(),
            Key::String(s) => String::from_utf8_lossy(s).into_owned(),
        };
        if kstr.contains("__i__") || kstr.contains("%i%") {
            return send_json(
                ctx,
                200,
                &serde_json::json!({"success": false, "data": "template_widget_not_updatable"}),
            );
        }
    }

    let Some((opt_name, _)) = widget_option_name(id_base) else {
        return unsupported(&format!("update-widget for unknown widget {id_base}"));
    };
    let Some(num) = number else {
        return unsupported(&format!("update-widget for single widget {widget_id}"));
    };

    // Load existing instances without mutating the database.
    let mut instances = match option(ctx, opt_name)? {
        Value::Array(mut arr) => {
            arr.remove(&key("_multiwidget"));
            arr.remove(&key("__i__"));
            arr
        }
        _ => PhpArray::new(),
    };

    // Determine incoming new_instance: either from `sanitized_widget_setting`
    // or from `$_POST['widget-' . $id_base][$number]`.
    let new_instance = if let Some(raw_sanitized) =
        request.post.get(&key("sanitized_widget_setting"))
        && raw_sanitized.to_bool()
    {
        let raw_str = lossy(&value_bytes(raw_sanitized));
        let Ok(parsed) = serde_json::from_str::<Json>(&raw_str) else {
            return send_json(
                ctx,
                200,
                &serde_json::json!({"success": false, "data": "widget_setting_malformed"}),
            );
        };
        let Some(sanitized) = sanitize_customize_widget_instance(ctx, &parsed, id_base)? else {
            return send_json(
                ctx,
                200,
                &serde_json::json!({"success": false, "data": "widget_setting_unsanitized"}),
            );
        };
        sanitized
    } else if let Some(Value::Array(arr)) = request.post.get(&key(&field_name))
        && let Some(Value::Array(inst)) = arr.get(&Key::Int(num))
    {
        inst.clone()
    } else {
        PhpArray::new()
    };

    let old_instance = match instances.get(&Key::Int(num)) {
        Some(Value::Array(a)) => a.clone(),
        _ => PhpArray::new(),
    };
    let updated = update_core_widget(ctx, id_base, &new_instance, &old_instance)?;
    instances.insert(Key::Int(num), Value::Array(updated.clone()));

    let form_html = render_core_widget_form(ctx, id_base, num, &instances)?;
    let js_instance = sanitize_customize_widget_js_instance(ctx, &updated)?;

    send_json(
        ctx,
        200,
        &serde_json::json!({
            "success": true,
            "data": {
                "form": form_html,
                "instance": js_instance,
            }
        }),
    )
}

fn parse_customize_widget_id(widget_id: &str) -> (&str, Option<i64>) {
    if let Some((base, num_str)) = widget_id.rsplit_once('-')
        && !base.is_empty()
        && !num_str.is_empty()
        && num_str.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = num_str.parse::<i64>()
    {
        return (base, Some(n));
    }
    (widget_id, None)
}

fn sanitize_customize_widget_instance(
    ctx: &mut Ctx,
    value: &Json,
    id_base: &str,
) -> Result<Option<PhpArray>> {
    let Some(obj) = value.as_object() else {
        if value.as_array().is_some_and(Vec::is_empty) {
            return Ok(Some(PhpArray::new()));
        }
        return Ok(None);
    };
    if obj.is_empty() {
        return Ok(Some(PhpArray::new()));
    }
    if let Some(raw) = obj.get("raw_instance").and_then(Json::as_object) {
        if id_base == "block" && !can(ctx, "unfiltered_html", &[])? {
            return unsupported("update-widget block raw_instance without unfiltered_html");
        }
        let mut arr = PhpArray::new();
        for (k, v) in raw {
            arr.insert(key(k), json_to_php(v));
        }
        return Ok(Some(arr));
    }
    let is_js = obj
        .get("is_widget_customizer_js_value")
        .and_then(Json::as_bool)
        .unwrap_or(false);
    let Some(hash_key) = obj.get("instance_hash_key").and_then(Json::as_str) else {
        return Ok(None);
    };
    let Some(encoded) = obj
        .get("encoded_serialized_instance")
        .and_then(Json::as_str)
    else {
        return Ok(None);
    };
    if !is_js || hash_key.is_empty() || encoded.is_empty() {
        return Ok(None);
    }
    let Some(decoded) = base64_decode_strict(encoded) else {
        return Ok(None);
    };
    let expected = wprs_auth::cookie::wp_hash(ctx, &decoded, "auth").map_err(|e| e.to_string())?;
    if !wprs_auth::cookie::constant_time_eq(expected.as_bytes(), hash_key.as_bytes()) {
        return Ok(None);
    }
    match wprs_php::storage::php_unserialize(&decoded) {
        Ok(Value::Array(arr)) => Ok(Some(arr)),
        _ => Ok(None),
    }
}

fn sanitize_customize_widget_js_instance(ctx: &mut Ctx, instance: &PhpArray) -> Result<Json> {
    let serialized = wprs_php::storage::php_serialize(&Value::Array(instance.clone()))
        .map_err(|e| e.to_string())?;
    let encoded = base64_encode_std(&serialized);
    let hash_key =
        wprs_auth::cookie::wp_hash(ctx, &serialized, "auth").map_err(|e| e.to_string())?;
    let title = match instance.get(&key("title")) {
        Some(Value::String(s)) if !s.is_empty() => lossy(s),
        _ => String::new(),
    };
    let mut raw = Map::new();
    for (k, v) in instance.iter() {
        let ks = match k {
            Key::Int(n) => n.to_string(),
            Key::String(s) => lossy(s),
        };
        raw.insert(ks, php_to_json(v));
    }
    let mut js = Map::new();
    js.insert("encoded_serialized_instance".into(), Json::String(encoded));
    js.insert("title".into(), Json::String(title));
    js.insert("is_widget_customizer_js_value".into(), Json::Bool(true));
    js.insert("instance_hash_key".into(), Json::String(hash_key));
    js.insert("raw_instance".into(), Json::Object(raw));
    Ok(Json::Object(js))
}

fn json_to_php(v: &Json) -> Value {
    match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(f) = n.as_f64() {
                Value::Float(f)
            } else {
                Value::String(n.to_string().into_bytes())
            }
        }
        Json::String(s) => Value::String(s.as_bytes().to_vec()),
        Json::Array(items) => {
            let mut arr = PhpArray::new();
            for (i, item) in items.iter().enumerate() {
                arr.insert(Key::Int(i as i64), json_to_php(item));
            }
            Value::Array(arr)
        }
        Json::Object(map) => {
            let mut arr = PhpArray::new();
            for (k, item) in map {
                arr.insert(key(k), json_to_php(item));
            }
            Value::Array(arr)
        }
    }
}

fn php_to_json(v: &Value) -> Json {
    match v {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Int(n) => Json::Number((*n).into()),
        Value::Float(f) => serde_json::Number::from_f64(*f).map_or(Json::Null, Json::Number),
        Value::String(s) => Json::String(lossy(s)),
        Value::Array(arr) => {
            let mut map = Map::new();
            for (k, item) in arr.iter() {
                let ks = match k {
                    Key::Int(n) => n.to_string(),
                    Key::String(s) => lossy(s),
                };
                map.insert(ks, php_to_json(item));
            }
            Json::Object(map)
        }
        _ => Json::Null,
    }
}

fn base64_encode_std(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn base64_decode_strict(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        } else if chunk[3] != b'=' {
            return None;
        }
    }
    Some(out)
}

fn instance_str(arr: &PhpArray, field: &str) -> Vec<u8> {
    arr.get(&key(field)).map_or_else(Vec::new, value_bytes)
}

fn update_core_widget(
    ctx: &mut Ctx,
    id_base: &str,
    new_inst: &PhpArray,
    old_inst: &PhpArray,
) -> Result<PhpArray> {
    let mut inst = old_inst.clone();
    match id_base {
        "search" | "calendar" | "meta" => {
            let title = sanitize_text(ctx, &instance_str(new_inst, "title"))?;
            inst.insert(key("title"), Value::String(title));
        }
        "block" => {
            if !can(ctx, "unfiltered_html", &[])? {
                return unsupported("save-widget block without unfiltered_html");
            }
            let content = instance_str(new_inst, "content");
            inst.insert(key("content"), Value::String(content));
        }
        "custom_html" => {
            if !can(ctx, "unfiltered_html", &[])? {
                return unsupported("save-widget custom_html without unfiltered_html");
            }
            let title = sanitize_text(ctx, &instance_str(new_inst, "title"))?;
            let content = instance_str(new_inst, "content");
            inst.insert(key("title"), Value::String(title));
            inst.insert(key("content"), Value::String(content));
        }
        "text" => {
            if !can(ctx, "unfiltered_html", &[])? {
                return unsupported("save-widget text without unfiltered_html");
            }
            let title = sanitize_text(ctx, &instance_str(new_inst, "title"))?;
            let text = instance_str(new_inst, "text");
            let mut filter = new_inst.get(&key("filter")).is_some_and(Value::to_bool);
            let mut visual: Option<bool> = None;
            if matches!(old_inst.get(&key("filter")), Some(Value::String(s)) if s == b"content") {
                visual = Some(true);
            }
            if matches!(new_inst.get(&key("filter")), Some(Value::String(s)) if s == b"content") {
                visual = Some(true);
            }
            if let Some(v) = new_inst.get(&key("visual"))
                && !matches!(v, Value::Null)
            {
                visual = Some(v.to_bool());
            }
            if visual == Some(true) {
                filter = true;
            }
            inst.insert(key("title"), Value::String(title));
            inst.insert(key("text"), Value::String(text));
            inst.insert(key("filter"), Value::Bool(filter));
            if let Some(v) = visual {
                inst.insert(key("visual"), Value::Bool(v));
            }
        }
        "archives" => {
            let title = sanitize_text(ctx, &instance_str(new_inst, "title"))?;
            let count = i64::from(new_inst.get(&key("count")).is_some_and(Value::to_bool));
            let dropdown = i64::from(new_inst.get(&key("dropdown")).is_some_and(Value::to_bool));
            inst.insert(key("title"), Value::String(title));
            inst.insert(key("count"), Value::Int(count));
            inst.insert(key("dropdown"), Value::Int(dropdown));
        }
        "categories" => {
            let title = sanitize_text(ctx, &instance_str(new_inst, "title"))?;
            let count = i64::from(new_inst.get(&key("count")).is_some_and(Value::to_bool));
            let hierarchical = i64::from(
                new_inst
                    .get(&key("hierarchical"))
                    .is_some_and(Value::to_bool),
            );
            let dropdown = i64::from(new_inst.get(&key("dropdown")).is_some_and(Value::to_bool));
            inst.insert(key("title"), Value::String(title));
            inst.insert(key("count"), Value::Int(count));
            inst.insert(key("hierarchical"), Value::Int(hierarchical));
            inst.insert(key("dropdown"), Value::Int(dropdown));
        }
        "recent-posts" => {
            let title = sanitize_text(ctx, &instance_str(new_inst, "title"))?;
            let number = new_inst.get(&key("number")).map_or(0, Value::to_int);
            let show_date = new_inst.get(&key("show_date")).is_some_and(Value::to_bool);
            inst.insert(key("title"), Value::String(title));
            inst.insert(key("number"), Value::Int(number));
            inst.insert(key("show_date"), Value::Bool(show_date));
        }
        "recent-comments" => {
            let title = sanitize_text(ctx, &instance_str(new_inst, "title"))?;
            let number = new_inst
                .get(&key("number"))
                .map_or(0, |v| v.to_int().saturating_abs());
            inst.insert(key("title"), Value::String(title));
            inst.insert(key("number"), Value::Int(number));
        }
        "pages" => {
            let title = sanitize_text(ctx, &instance_str(new_inst, "title"))?;
            let sortby = instance_str(new_inst, "sortby");
            let sortby = if matches!(sortby.as_slice(), b"post_title" | b"menu_order" | b"ID") {
                sortby
            } else {
                b"menu_order".to_vec()
            };
            let exclude = sanitize_text(ctx, &instance_str(new_inst, "exclude"))?;
            inst.insert(key("title"), Value::String(title));
            inst.insert(key("sortby"), Value::String(sortby));
            inst.insert(key("exclude"), Value::String(exclude));
        }
        other => return unsupported(&format!("save-widget update for {other}")),
    }
    Ok(inst)
}

fn render_core_widget_form(
    ctx: &mut Ctx,
    id_base: &str,
    number: i64,
    instances: &PhpArray,
) -> Result<String> {
    let num_str = if number == -1 {
        "__i__".to_string()
    } else {
        number.to_string()
    };
    let inst = if number == -1 {
        PhpArray::new()
    } else {
        match instances.get(&Key::Int(number)) {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        }
    };
    let fid = |f: &str| format!("widget-{id_base}-{num_str}-{f}");
    let fname = |f: &str| format!("widget-{id_base}[{num_str}][{f}]");
    let checked = |b: bool| if b { " checked='checked'" } else { "" };
    let selected = |a: &[u8], b: &[u8]| if a == b { " selected='selected'" } else { "" };

    match id_base {
        "search" | "calendar" | "meta" => {
            let title = esc_attr(ctx, &instance_str(&inst, "title"))?;
            Ok(format!(
                "\t\t<p>\n\t\t\t<label for=\"{}\">Title:</label>\n\t\t\t<input class=\"widefat\" id=\"{}\" name=\"{}\" type=\"text\" value=\"{title}\" />\n\t\t</p>\n\t\t",
                fid("title"),
                fid("title"),
                fname("title"),
            ))
        }
        "block" => {
            let content = lossy(&esc_textarea(&instance_str(&inst, "content"))?);
            Ok(format!(
                "\t\t<p>\n\t\t\t<label for=\"{}\">\n\t\t\t\tBlock HTML:\t\t\t</label>\n\t\t\t<textarea id=\"{}\" name=\"{}\" rows=\"6\" cols=\"50\" class=\"widefat code\">{content}</textarea>\n\t\t</p>\n\t\t",
                fid("content"),
                fid("content"),
                fname("content"),
            ))
        }
        "custom_html" => {
            let title = esc_attr(ctx, &instance_str(&inst, "title"))?;
            let content = lossy(&esc_textarea(&instance_str(&inst, "content"))?);
            Ok(format!(
                "\t\t<input id=\"{}\" name=\"{}\" class=\"title sync-input\" type=\"hidden\" value=\"{title}\" />\n\t\t<textarea id=\"{}\" name=\"{}\" class=\"content sync-input\" hidden>{content}</textarea>\n\t\t",
                fid("title"),
                fname("title"),
                fid("content"),
                fname("content"),
            ))
        }
        "archives" => {
            let title = esc_attr(ctx, &instance_str(&inst, "title"))?;
            let dropdown = inst.get(&key("dropdown")).is_some_and(Value::to_bool);
            let count = inst.get(&key("count")).is_some_and(Value::to_bool);
            Ok(format!(
                "\t\t<p>\n\t\t\t<label for=\"{}\">Title:</label>\n\t\t\t<input class=\"widefat\" id=\"{}\" name=\"{}\" type=\"text\" value=\"{title}\" />\n\t\t</p>\n\t\t<p>\n\t\t\t<input class=\"checkbox\" type=\"checkbox\"{} id=\"{}\" name=\"{}\" />\n\t\t\t<label for=\"{}\">Display as dropdown</label>\n\t\t\t<br />\n\t\t\t<input class=\"checkbox\" type=\"checkbox\"{} id=\"{}\" name=\"{}\" />\n\t\t\t<label for=\"{}\">Show post counts</label>\n\t\t</p>\n\t\t",
                fid("title"),
                fid("title"),
                fname("title"),
                checked(dropdown),
                fid("dropdown"),
                fname("dropdown"),
                fid("dropdown"),
                checked(count),
                fid("count"),
                fname("count"),
                fid("count"),
            ))
        }
        "categories" => {
            let title = esc_attr(ctx, &instance_str(&inst, "title"))?;
            let dropdown = inst.get(&key("dropdown")).is_some_and(Value::to_bool);
            let count = inst.get(&key("count")).is_some_and(Value::to_bool);
            let hierarchical = inst.get(&key("hierarchical")).is_some_and(Value::to_bool);
            Ok(format!(
                "\t\t<p>\n\t\t\t<label for=\"{}\">Title:</label>\n\t\t\t<input class=\"widefat\" id=\"{}\" name=\"{}\" type=\"text\" value=\"{title}\" />\n\t\t</p>\n\n\t\t<p>\n\t\t\t<input type=\"checkbox\" class=\"checkbox\" id=\"{}\" name=\"{}\"{} />\n\t\t\t<label for=\"{}\">Display as dropdown</label>\n\t\t\t<br />\n\n\t\t\t<input type=\"checkbox\" class=\"checkbox\" id=\"{}\" name=\"{}\"{} />\n\t\t\t<label for=\"{}\">Show post counts</label>\n\t\t\t<br />\n\n\t\t\t<input type=\"checkbox\" class=\"checkbox\" id=\"{}\" name=\"{}\"{} />\n\t\t\t<label for=\"{}\">Show hierarchy</label>\n\t\t</p>\n\t\t",
                fid("title"),
                fid("title"),
                fname("title"),
                fid("dropdown"),
                fname("dropdown"),
                checked(dropdown),
                fid("dropdown"),
                fid("count"),
                fname("count"),
                checked(count),
                fid("count"),
                fid("hierarchical"),
                fname("hierarchical"),
                checked(hierarchical),
                fid("hierarchical"),
            ))
        }
        "recent-posts" => {
            let title = esc_attr(ctx, &instance_str(&inst, "title"))?;
            let number = inst
                .get(&key("number"))
                .map_or(5, |v| v.to_int().saturating_abs());
            let show_date = inst.get(&key("show_date")).is_some_and(Value::to_bool);
            Ok(format!(
                "\t\t<p>\n\t\t\t<label for=\"{}\">Title:</label>\n\t\t\t<input class=\"widefat\" id=\"{}\" name=\"{}\" type=\"text\" value=\"{title}\" />\n\t\t</p>\n\n\t\t<p>\n\t\t\t<label for=\"{}\">Number of posts to show:</label>\n\t\t\t<input class=\"tiny-text\" id=\"{}\" name=\"{}\" type=\"number\" step=\"1\" min=\"1\" value=\"{number}\" size=\"3\" />\n\t\t</p>\n\n\t\t<p>\n\t\t\t<input class=\"checkbox\" type=\"checkbox\"{} id=\"{}\" name=\"{}\" />\n\t\t\t<label for=\"{}\">Display post date?</label>\n\t\t</p>\n\t\t",
                fid("title"),
                fid("title"),
                fname("title"),
                fid("number"),
                fid("number"),
                fname("number"),
                checked(show_date),
                fid("show_date"),
                fname("show_date"),
                fid("show_date"),
            ))
        }
        "recent-comments" => {
            let title = esc_attr(ctx, &instance_str(&inst, "title"))?;
            let number = inst
                .get(&key("number"))
                .map_or(5, |v| v.to_int().saturating_abs());
            Ok(format!(
                "\t\t<p>\n\t\t\t<label for=\"{}\">Title:</label>\n\t\t\t<input class=\"widefat\" id=\"{}\" name=\"{}\" type=\"text\" value=\"{title}\" />\n\t\t</p>\n\n\t\t<p>\n\t\t\t<label for=\"{}\">Number of comments to show:</label>\n\t\t\t<input class=\"tiny-text\" id=\"{}\" name=\"{}\" type=\"number\" step=\"1\" min=\"1\" value=\"{number}\" size=\"3\" />\n\t\t</p>\n\t\t",
                fid("title"),
                fid("title"),
                fname("title"),
                fid("number"),
                fid("number"),
                fname("number"),
            ))
        }
        "pages" => {
            let title = esc_attr(ctx, &instance_str(&inst, "title"))?;
            let sortby = inst
                .get(&key("sortby"))
                .map(value_bytes)
                .filter(|b| !b.is_empty())
                .unwrap_or_else(|| b"post_title".to_vec());
            let exclude = esc_attr(ctx, &instance_str(&inst, "exclude"))?;
            Ok(format!(
                "\t\t<p>\n\t\t\t<label for=\"{}\">Title:</label>\n\t\t\t<input class=\"widefat\" id=\"{}\" name=\"{}\" type=\"text\" value=\"{title}\" />\n\t\t</p>\n\n\t\t<p>\n\t\t\t<label for=\"{}\">Sort by:</label>\n\t\t\t<select name=\"{}\" id=\"{}\" class=\"widefat\">\n\t\t\t\t<option value=\"post_title\"{}>Page title</option>\n\t\t\t\t<option value=\"menu_order\"{}>Page order</option>\n\t\t\t\t<option value=\"ID\"{}>Page ID</option>\n\t\t\t</select>\n\t\t</p>\n\n\t\t<p>\n\t\t\t<label for=\"{}\">Exclude:</label>\n\t\t\t<input type=\"text\" value=\"{exclude}\" name=\"{}\" id=\"{}\" class=\"widefat\" />\n\t\t\t<br />\n\t\t\t<small>Page IDs, separated by commas.</small>\n\t\t</p>\n\t\t",
                fid("title"),
                fid("title"),
                fname("title"),
                fid("sortby"),
                fname("sortby"),
                fid("sortby"),
                selected(&sortby, b"post_title"),
                selected(&sortby, b"menu_order"),
                selected(&sortby, b"ID"),
                fid("exclude"),
                fname("exclude"),
                fid("exclude"),
            ))
        }
        "text" => {
            let title = esc_attr(ctx, &instance_str(&inst, "title"))?;
            let text = lossy(&esc_textarea(&instance_str(&inst, "text"))?);
            let legacy = inst.get(&key("visual")).is_some_and(|v| !v.to_bool());
            if legacy {
                return unsupported("save-widget legacy text widget form");
            }
            Ok(format!(
                "\t\t\t\t\t\t<input id=\"{}\" name=\"{}\" class=\"title sync-input\" type=\"hidden\" value=\"{title}\">\n\t\t\t<textarea id=\"{}\" name=\"{}\" class=\"text sync-input\" hidden>{text}</textarea>\n\t\t\t<input id=\"{}\" name=\"{}\" class=\"filter sync-input\" type=\"hidden\" value=\"on\">\n\t\t\t<input id=\"{}\" name=\"{}\" class=\"visual sync-input\" type=\"hidden\" value=\"on\">\n\t\t\t\t",
                fid("title"),
                fname("title"),
                fid("text"),
                fname("text"),
                fid("filter"),
                fname("filter"),
                fid("visual"),
                fname("visual"),
            ))
        }
        other => unsupported(&format!("save-widget form for {other}")),
    }
}

// =========================================================================
// 3. menu-locations-save
// =========================================================================

fn menu_locations_save(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !can(ctx, "edit_theme_options", &[])? {
        return ajax_die(ctx, 200, "-1");
    }
    if !ajax_nonce_ok(ctx, request, "add-menu_item", "menu-settings-column-nonce")? {
        return ajax_die(ctx, 403, "-1");
    }
    let Some(locations) = posted(request, "menu-locations") else {
        return ajax_die(ctx, 200, "0");
    };
    let Value::Array(arr) = locations else {
        return unsupported("non-array menu-locations");
    };
    let mut mapped = PhpArray::new();
    for (k, v) in arr.iter() {
        mapped.insert(k.clone(), Value::Int(v.to_int().saturating_abs()));
    }
    let stylesheet = lossy(&option_bytes(ctx, "stylesheet")?);
    let mod_option = format!("theme_mods_{stylesheet}");
    let mut mods = match option(ctx, &mod_option)? {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };
    mods.insert(key("nav_menu_locations"), Value::Array(mapped));
    wprs_options::update(ctx, &mod_option, Value::Array(mods), &Value::Null)
        .map_err(|e| e.to_string())?;
    ajax_die(ctx, 200, "1")
}

// =========================================================================
// 4. menu-get-metabox
// =========================================================================

fn menu_get_metabox(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !can(ctx, "edit_theme_options", &[])? {
        return ajax_die(ctx, 200, "-1");
    }
    require_unhooked(ctx, "nav_menu_meta_box_object")?;
    let item_type = posted_str(request, "item-type");
    let item_object = posted_str(request, "item-object");
    let result = match (item_type.as_str(), item_object.as_str()) {
        ("post_type", "post" | "page") => {
            let markup = super::nav_menus::ajax_post_type_box(ctx, &item_object)?;
            Some((format!("posttype-{item_object}"), markup))
        }
        ("taxonomy", "category" | "post_tag") => {
            let markup = super::nav_menus::ajax_taxonomy_box(ctx, &item_object)?;
            Some((format!("taxonomy-{item_object}"), markup))
        }
        _ => None,
    };
    let Some((replace_id, markup)) = result else {
        return ajax_die(ctx, 200, "");
    };
    let mut map = Map::new();
    map.insert("replace-id".into(), Json::String(replace_id));
    map.insert("markup".into(), Json::String(markup));
    let body = wp_json_encode(&Json::Object(map));
    ajax_die(ctx, 200, &body)
}

// =========================================================================
// 5. menu-quick-search
// =========================================================================

fn get_post(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    wprs_query::cache::get_post(ctx, id).map_err(|e| e.to_string())
}

fn get_term(ctx: &mut Ctx, id: i64, taxonomy: &str) -> Result<Option<Row>> {
    wprs_feeds::permalinks::term_row(ctx, id, taxonomy).map_err(|e| format!("{e:?}"))
}

fn get_the_title(ctx: &mut Ctx, post: &Row) -> Result<String> {
    Ok(lossy(
        &wprs_feeds::content::get_the_title(ctx, post).map_err(|e| format!("{e:?}"))?,
    ))
}

fn menu_quick_search(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !can(ctx, "edit_theme_options", &[])? {
        return ajax_die(ctx, 200, "-1");
    }
    require_unhooked(ctx, "wp_ajax_menu_quick_search_args")?;
    let kind = posted_str(request, "type");
    let object_type = posted_str(request, "object_type");
    let query_str = posted_str(request, "q");
    let format = match posted_str(request, "response-format").as_str() {
        "markup" => "markup",
        _ => "json",
    };

    let mut out = String::new();
    let mut placeholder: i64 = 0;

    if kind == "get-post-item" {
        if matches!(object_type.as_str(), "post" | "page" | "attachment") {
            if let Some(id_val) = posted(request, "ID") {
                let id = id_val.to_int();
                if let Some(post) = get_post(ctx, id)? {
                    if format == "markup" {
                        out.push_str(&super::nav_menus::ajax_checklist_post(
                            ctx,
                            &mut placeholder,
                            &post,
                        )?);
                    } else {
                        let mut m = Map::new();
                        m.insert("ID".into(), Json::from(id));
                        m.insert(
                            "post_title".into(),
                            Json::String(get_the_title(ctx, &post)?),
                        );
                        m.insert(
                            "post_type".into(),
                            Json::String(lossy(&field(&post, "post_type"))),
                        );
                        out.push_str(&wp_json_encode(&Json::Object(m)));
                        out.push('\n');
                    }
                }
            }
        } else if matches!(
            object_type.as_str(),
            "category" | "post_tag" | "nav_menu" | "post_format"
        ) && let Some(id_val) = posted(request, "ID")
        {
            let id = id_val.to_int();
            if let Some(term) = get_term(ctx, id, &object_type)? {
                if format == "markup" {
                    out.push_str(&super::nav_menus::ajax_checklist_term(
                        ctx,
                        &mut placeholder,
                        &term,
                        &object_type,
                    )?);
                } else {
                    let mut m = Map::new();
                    m.insert("ID".into(), Json::from(id));
                    m.insert(
                        "post_title".into(),
                        Json::String(lossy(&field(&term, "name"))),
                    );
                    m.insert("post_type".into(), Json::String(object_type));
                    out.push_str(&wp_json_encode(&Json::Object(m)));
                    out.push('\n');
                }
            }
        }
    } else if let Some(pt) = kind.strip_prefix("quick-search-posttype-") {
        if matches!(pt, "post" | "page") {
            let mut qv = PhpArray::new();
            qv.insert(key("no_found_rows"), Value::Bool(true));
            qv.insert(key("update_post_meta_cache"), Value::Bool(false));
            qv.insert(key("update_post_term_cache"), Value::Bool(false));
            qv.insert(key("posts_per_page"), Value::Int(10));
            qv.insert(key("post_type"), Value::String(pt.as_bytes().to_vec()));
            qv.insert(key("s"), Value::String(query_str.as_bytes().to_vec()));
            let mut cols = PhpArray::new();
            cols.insert(Key::Int(0), Value::String(b"post_title".to_vec()));
            qv.insert(key("search_columns"), Value::Array(cols));
            qv.insert(key("post_status"), Value::String(b"publish".to_vec()));
            if pt == "page" {
                qv.insert(key("orderby"), Value::String(b"menu_order title".to_vec()));
            }
            let mut q = wprs_query::wp_query::WpQuery::default();
            q.admin = true;
            q.query(ctx, qv).map_err(|e| e.to_string())?;
            for post in &q.posts {
                let id = int(&field(post, "ID"));
                if format == "markup" {
                    out.push_str(&super::nav_menus::ajax_checklist_post(
                        ctx,
                        &mut placeholder,
                        post,
                    )?);
                } else {
                    let mut m = Map::new();
                    m.insert("ID".into(), Json::from(id));
                    m.insert("post_title".into(), Json::String(get_the_title(ctx, post)?));
                    m.insert("post_type".into(), Json::String(pt.into()));
                    out.push_str(&wp_json_encode(&Json::Object(m)));
                    out.push('\n');
                }
            }
        }
    } else if let Some(tax) = kind.strip_prefix("quick-search-taxonomy-")
        && matches!(tax, "category" | "post_tag")
    {
        let p = ctx.table_prefix();
        let like = escape_like(&query_str);
        let escaped_like = escape_sql(&format!("%{like}%"));
        let sql = format!(
            "SELECT t.*, tt.* FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('{tax}') AND t.name LIKE '{escaped_like}' ORDER BY t.name ASC LIMIT 10"
        );
        let rows = ctx.query_rows(&sql).map_err(|e| e.to_string())?;
        for term in &rows {
            if format == "markup" {
                out.push_str(&super::nav_menus::ajax_checklist_term(
                    ctx,
                    &mut placeholder,
                    term,
                    tax,
                )?);
            } else {
                let mut m = Map::new();
                m.insert("ID".into(), Json::from(int(&field(term, "term_id"))));
                m.insert(
                    "post_title".into(),
                    Json::String(lossy(&field(term, "name"))),
                );
                m.insert("post_type".into(), Json::String(tax.into()));
                out.push_str(&wp_json_encode(&Json::Object(m)));
                out.push('\n');
            }
        }
    }

    ajax_die(ctx, 200, &out)
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn escape_sql(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\0' => out.push_str("\\0"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out
}

// =========================================================================
// 6. add-menu-item
// =========================================================================

fn add_menu_item(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "add-menu_item", "menu-settings-column-nonce")? {
        return ajax_die(ctx, 403, "-1");
    }
    if !can(ctx, "edit_theme_options", &[])? {
        return ajax_die(ctx, 200, "-1");
    }
    for hook in [
        "wp_edit_nav_menu_walker",
        "wp_add_nav_menu_item",
        "wp_update_nav_menu_item",
    ] {
        require_unhooked(ctx, hook)?;
    }

    let items_post = match posted(request, "menu-item") {
        Some(Value::Array(arr)) => arr.clone(),
        _ => PhpArray::new(),
    };

    let mut saved_ids: Vec<i64> = Vec::new();
    for (_pos_key, val) in items_post.iter() {
        let Value::Array(item_data) = val else {
            continue;
        };
        let mut data = item_data.clone();
        let item_type = lossy(&instance_str(&data, "menu-item-type"));
        let object_id_val = instance_str(&data, "menu-item-object-id");
        let object_id = int(&object_id_val);
        let item_object = lossy(&instance_str(&data, "menu-item-object"));

        // Restore menu-item-description for non-custom items.
        if !item_type.is_empty() && item_type != "custom" && object_id != 0 {
            let desc = match item_type.as_str() {
                "post_type" => match get_post(ctx, object_id)? {
                    Some(p) => super::nav_menus::ajax_setup_post_description(ctx, &p)?,
                    None => Vec::new(),
                },
                "taxonomy" => match get_term(ctx, object_id, &item_object)? {
                    Some(t) => {
                        super::nav_menus::ajax_setup_term_description(ctx, &t, &item_object)?
                    }
                    None => Vec::new(),
                },
                _ => Vec::new(),
            };
            data.insert(key("menu-item-description"), Value::String(desc));
        }

        // wp_save_nav_menu_items( 0, ... ) filter check.
        let url_str = lossy(&instance_str(&data, "menu-item-url"));
        let has_db_id_key = data.get(&key("menu-item-db-id")).is_some();
        let db_id_nonempty = data
            .get(&key("menu-item-db-id"))
            .is_some_and(Value::to_bool);
        let obj_id_empty = data
            .get(&key("menu-item-object-id"))
            .is_none_or(|v| !v.to_bool());
        if obj_id_empty
            && (data.get(&key("menu-item-type")).is_none()
                || matches!(url_str.as_str(), "https://" | "http://" | "")
                || !(item_type == "custom" && !has_db_id_key)
                || db_id_nonempty)
        {
            continue;
        }

        let new_id = insert_nav_menu_item_draft(ctx, &data)?;
        saved_ids.push(new_id);
    }

    let admin_url = lossy(&login::admin_url(ctx, "nav-menus.php", "admin")?);
    let now = ctx.now();
    let mut out = String::new();
    for id in saved_ids {
        if let Some(post) = get_post(ctx, id)? {
            out.push_str(&super::nav_menus::ajax_edit_item(
                ctx, &post, &admin_url, now,
            )?);
        }
    }
    ajax_die(ctx, 200, &out)
}

fn insert_nav_menu_item_draft(ctx: &mut Ctx, data: &PhpArray) -> Result<i64> {
    let item_type = {
        let s = lossy(&instance_str(data, "menu-item-type"));
        if s.is_empty() {
            "custom".to_string()
        } else {
            s
        }
    };
    let mut object_id = int(&instance_str(data, "menu-item-object-id"));
    let mut object = lossy(&instance_str(data, "menu-item-object"));
    let mut title = instance_str(data, "menu-item-title");
    let mut description = instance_str(data, "menu-item-description");
    let attr_title = instance_str(data, "menu-item-attr-title");
    let mut url = instance_str(data, "menu-item-url");
    let mut original_parent: i64 = 0;

    if item_type == "custom" {
        let trimmed = lossy(&url).trim().as_bytes().to_vec();
        url = trimmed;
    } else {
        url = Vec::new();
        let mut original_title = Vec::new();
        if item_type == "taxonomy" {
            if let Some(t) = get_term(ctx, object_id, &object)? {
                original_parent = int(&field(&t, "parent"));
                original_title = field(&t, "name");
            }
        } else if item_type == "post_type"
            && let Some(p) = get_post(ctx, object_id)?
        {
            original_parent = int(&field(&p, "post_parent"));
            original_title = field(&p, "post_title");
        }
        if title == original_title {
            title = Vec::new();
        }
        if title.is_empty() && description.is_empty() {
            description = b" ".to_vec();
        }
    }

    let now_local = local_now(ctx)?;
    let date_str = now_local.format("%Y-%m-%d %H:%M:%S").to_string();
    let p = ctx.table_prefix();
    let uid = ctx.current_user;
    let sql = format!(
        "INSERT INTO {p}posts (post_author, post_date, post_date_gmt, post_content, post_content_filtered, post_title, post_excerpt, post_status, post_type, comment_status, ping_status, post_password, post_name, to_ping, pinged, post_modified, post_modified_gmt, post_parent, menu_order, post_mime_type, guid) VALUES ({uid}, '{}', '0000-00-00 00:00:00', '{}', '', '{}', '{}', 'draft', 'nav_menu_item', 'closed', 'closed', '', '', '', '', '{}', '0000-00-00 00:00:00', {original_parent}, 1, '', '')",
        escape_sql(&date_str),
        escape_sql(&lossy(&description)),
        escape_sql(&lossy(&title)),
        escape_sql(&lossy(&attr_title)),
        escape_sql(&date_str),
    );
    ctx.query_rows(&sql).map_err(|e| e.to_string())?;
    let id = ctx
        .query_column("SELECT LAST_INSERT_ID()")
        .map_err(|e| e.to_string())?
        .first()
        .map_or(0, |v| int(v));

    // Set guid: home_url("/?p={id}").
    let home =
        lossy(&wprs_feeds::links::home_url(ctx, b"/", Value::Null).map_err(|e| format!("{e:?}"))?);
    let guid = format!("{home}?p={id}");
    ctx.query_rows(&format!(
        "UPDATE {p}posts SET guid = '{}' WHERE ID = {id}",
        escape_sql(&guid)
    ))
    .map_err(|e| e.to_string())?;

    if item_type == "custom" {
        object_id = id;
        object = "custom".into();
    }

    let mut parent_id = int(&instance_str(data, "menu-item-parent-id"));
    if parent_id == id {
        parent_id = 0;
    }

    let classes_raw = lossy(&instance_str(data, "menu-item-classes"));
    let mut classes_arr = PhpArray::new();
    for (idx, part) in classes_raw.split(' ').enumerate() {
        classes_arr.insert(
            Key::Int(idx as i64),
            Value::String(sanitize_html_class_str(part.as_bytes()).into_bytes()),
        );
    }
    let xfn_raw = lossy(&instance_str(data, "menu-item-xfn"));
    let xfn: String = xfn_raw
        .split(' ')
        .map(|part| sanitize_html_class_str(part.as_bytes()))
        .collect::<Vec<_>>()
        .join(" ");
    let clean_url = wprs_formatting::url::sanitize_url(ctx, Value::String(url), Value::Null)
        .map_err(|e| format!("{e:?}"))?;
    let now_unix = ctx.now();

    let set_meta = |ctx: &mut Ctx, meta_key: &str, value: Value| -> Result<()> {
        meta::update(ctx, MetaType::Post, id as u64, meta_key.as_bytes(), value)
            .map_err(|e| e.to_string())?;
        Ok(())
    };
    set_meta(
        ctx,
        "_menu_item_type",
        Value::String(sanitize_key_str(item_type.as_bytes()).into_bytes()),
    )?;
    set_meta(
        ctx,
        "_menu_item_menu_item_parent",
        Value::String(parent_id.to_string().into_bytes()),
    )?;
    set_meta(
        ctx,
        "_menu_item_object_id",
        Value::String(object_id.to_string().into_bytes()),
    )?;
    set_meta(
        ctx,
        "_menu_item_object",
        Value::String(sanitize_key_str(object.as_bytes()).into_bytes()),
    )?;
    set_meta(
        ctx,
        "_menu_item_target",
        Value::String(sanitize_key_str(&instance_str(data, "menu-item-target")).into_bytes()),
    )?;
    set_meta(ctx, "_menu_item_classes", Value::Array(classes_arr))?;
    set_meta(ctx, "_menu_item_xfn", Value::String(xfn.into_bytes()))?;
    set_meta(ctx, "_menu_item_url", clean_url)?;
    set_meta(
        ctx,
        "_menu_item_orphaned",
        Value::String(now_unix.to_string().into_bytes()),
    )?;
    clean_meta_cache(ctx, MetaGroup::Post, id);
    let _ = ctx.cache.delete(&Value::Int(id), b"posts");
    Ok(id)
}

// =========================================================================
// 7. query-themes
// =========================================================================

fn query_themes(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !can(ctx, "install_themes", &[])? {
        return send_json(ctx, 200, &serde_json::json!({"success": false}));
    }
    for hook in [
        "themes_api",
        "themes_api_args",
        "themes_api_result",
        "pre_http_request",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let browse = match request.request_value("request") {
        Some(Value::Array(arr)) => arr
            .get(&key("browse"))
            .map(|v| lossy(&value_bytes(v)))
            .unwrap_or_else(|| "search".into()),
        _ => "search".into(),
    };
    require_unhooked(ctx, &format!("install_themes_table_api_args_{browse}"))?;
    // WordPress.org is unreachable offline (never contact wordpress.org);
    // themes_api() returns WP_Error, so wp_ajax_query_themes() sends JSON error.
    send_json(ctx, 200, &serde_json::json!({"success": false}))
}

// =========================================================================
// 8. fetch-list
// =========================================================================

fn fetch_list(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    let (list_class, screen_id) = match request.get.get(&key("list_args")) {
        Some(Value::Array(args)) => {
            let cls = args
                .get(&key("class"))
                .map(|v| lossy(&value_bytes(v)))
                .unwrap_or_default();
            let sid = match args.get(&key("screen")) {
                Some(Value::Array(scr)) => scr
                    .get(&key("id"))
                    .map(|v| lossy(&value_bytes(v)))
                    .unwrap_or_default(),
                _ => String::new(),
            };
            (cls, sid)
        }
        _ => (String::new(), String::new()),
    };
    if !ajax_nonce_ok(
        ctx,
        request,
        &format!("fetch-list-{list_class}"),
        "_ajax_fetch_list_nonce",
    )? {
        return ajax_die(ctx, 403, "-1");
    }
    require_unhooked(ctx, "wp_list_table_class_name")?;
    let _ = screen_id;

    match list_class.as_str() {
        "WP_Comments_List_Table" | "WP_Post_Comments_List_Table" => {
            if !can(ctx, "edit_posts", &[])? {
                return ajax_die(ctx, 200, "-1");
            }
            let status_param = request
                .request_value("comment_status")
                .map(|v| value_bytes(&v));
            let post_id = request
                .request_value("p")
                .map_or(0, |v| v.to_int().saturating_abs());
            let paged = request
                .request_value("paged")
                .map_or(1, |v| v.to_int().max(1));
            let no_placeholder = request
                .request_value("no_placeholder")
                .is_some_and(|v| v.to_bool());
            let post_comments = list_class == "WP_Post_Comments_List_Table";
            let (rows, total_items, total_pages) = super::comments_list::fetch_list_ajax(
                ctx,
                status_param.as_deref(),
                post_id,
                paged,
                post_comments,
                no_placeholder,
            )?;
            let mut m = Map::new();
            m.insert("rows".into(), Json::String(rows));
            let items_label = if total_items == 1 {
                format!("{} item", super::list_table::number(total_items))
            } else {
                format!("{} items", super::list_table::number(total_items))
            };
            m.insert("total_items_i18n".into(), Json::String(items_label));
            m.insert("total_pages".into(), Json::from(total_pages));
            m.insert(
                "total_pages_i18n".into(),
                Json::String(super::list_table::number(total_pages)),
            );
            let body = wp_json_encode(&Json::Object(m));
            ajax_die(ctx, 200, &body)
        }
        "WP_Posts_List_Table"
        | "WP_Media_List_Table"
        | "WP_Terms_List_Table"
        | "WP_Users_List_Table"
        | "WP_Links_List_Table"
        | "WP_Plugin_Install_List_Table"
        | "WP_Themes_List_Table"
        | "WP_Theme_Install_List_Table"
        | "WP_Plugins_List_Table"
        | "WP_Application_Passwords_List_Table"
        | "WP_Privacy_Data_Export_Requests_List_Table"
        | "WP_Privacy_Data_Removal_Requests_List_Table" => {
            unsupported(&format!("fetch-list for {list_class}"))
        }
        _ => ajax_die(ctx, 200, "0"),
    }
}
