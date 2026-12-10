//! wp-admin/admin-ajax.php Customizer actions registered by `WP_Customize_Manager`:
//! - `customize_save` (`WP_Customize_Manager::save`, `save_changeset_post`, `_publish_changeset_values`)
//! - `customize_trash` (`WP_Customize_Manager::handle_changeset_trash_request`, `trash_changeset_post`)
//! - `customize_refresh_nonces` (`WP_Customize_Manager::refresh_nonces`)
//! - `customize_override_changeset_lock` (`WP_Customize_Manager::handle_override_changeset_lock_request`)
//! - `customize_dismiss_autosave_or_lock` (`WP_Customize_Manager::handle_dismiss_autosave_or_lock_request`)
use super::customize::{
    row_i64, row_string, set_changeset_lock, sql_escape, wp_generate_uuid4, wp_is_uuid,
};
use super::options::{Request, unslash};
use super::page::{lossy, nonce, option_bytes};
use super::terms::{ajax_nonce_ok, ajax_prelude, ajax_response};
use super::{Result, require_unhooked, unsupported};
use crate::Ctx;
use serde_json::{Map, Value as Json, json};
use std::time::{SystemTime, UNIX_EPOCH};
use wprs_feeds::Response;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;

const ACTIONS: [&str; 5] = [
    "customize_save",
    "customize_trash",
    "customize_refresh_nonces",
    "customize_override_changeset_lock",
    "customize_dismiss_autosave_or_lock",
];

fn request_action(ctx: &Ctx, query: &str) -> Option<&'static str> {
    if ctx.method == "POST" {
        let post = wprs_php::functions::parse_str_arrays(&ctx.rest_body.0);
        if let Some(Value::String(a)) = post.get(&Key::String(b"action".to_vec())) {
            return ACTIONS.iter().copied().find(|n| n.as_bytes() == a);
        }
    }
    let get = wprs_php::functions::parse_str(query.as_bytes())?;
    match get.get(&Key::String(b"action".to_vec())) {
        Some(Value::String(a)) => ACTIONS.iter().copied().find(|n| n.as_bytes() == a),
        _ => None,
    }
}

/// admin-ajax.php for the Customizer actions; `None` leaves the request to
/// the other handlers.
pub(crate) fn serve(ctx: &mut Ctx, query: &str) -> Result<Option<Response>> {
    let Some(action) = request_action(ctx, query) else {
        return Ok(None);
    };
    if ctx.method == "POST"
        && !ctx.rest_body.0.is_empty()
        && !ctx.rest_body.1.as_ref().is_some_and(|v| {
            v.split(|b| *b == b';').next().is_some_and(|v| {
                v.trim_ascii()
                    .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
            })
        })
    {
        return unsupported("admin-ajax.php bodies outside form encoding");
    }
    let get = wprs_php::functions::parse_str(query.as_bytes()).ok_or("unparseable query string")?;
    let post = if ctx.method == "POST" {
        crate::login::add_magic_quotes(wprs_php::functions::parse_str_arrays(&ctx.rest_body.0))
    } else {
        PhpArray::new()
    };
    let request = Request { get, post };

    // `_wp_customize_include()` only instantiates WP_Customize_Manager (and
    // registers `wp_ajax_customize_*`) when `wp_customize=on` or
    // `customize_changeset_uuid` is present in GET or POST.
    let wp_customize_on = req_string(&request, "wp_customize").as_deref() == Some("on");
    let has_uuid_param =
        req_string(&request, "customize_changeset_uuid").is_some_and(|s| !s.is_empty());
    if !wp_customize_on && !has_uuid_param {
        return Ok(None);
    }

    ajax_prelude(ctx, action)?;

    let stylesheet = req_string(&request, "customize_theme")
        .or_else(|| req_string(&request, "theme"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            option_bytes(ctx, "stylesheet")
                .map(|b| lossy(&b))
                .unwrap_or_default()
        });

    let uuid = req_string(&request, "customize_changeset_uuid")
        .or_else(|| req_string(&request, "changeset_uuid"))
        .filter(|s| wp_is_uuid(s))
        .unwrap_or_else(wp_generate_uuid4);

    let response = match action {
        "customize_save" => handle_save(ctx, &request, &stylesheet, &uuid)?,
        "customize_trash" => handle_trash(ctx, &request, &uuid)?,
        "customize_refresh_nonces" => handle_refresh_nonces(ctx, &stylesheet)?,
        "customize_override_changeset_lock" => handle_override_lock(ctx, &request, &uuid)?,
        "customize_dismiss_autosave_or_lock" => {
            handle_dismiss_autosave_or_lock(ctx, &request, &uuid)?
        }
        _ => return Ok(None),
    };
    Ok(Some(response))
}

fn req_string(request: &Request, name: &str) -> Option<String> {
    let key = Key::String(name.as_bytes().to_vec());
    if let Some(Value::String(v)) = request.post.get(&key) {
        return Some(lossy(&unslash(v)));
    }
    if let Some(Value::String(v)) = request.get.get(&key) {
        return Some(lossy(v));
    }
    None
}

fn post_string(request: &Request, name: &str) -> Option<String> {
    let key = Key::String(name.as_bytes().to_vec());
    match request.post.get(&key) {
        Some(Value::String(v)) => Some(lossy(&unslash(v))),
        _ => None,
    }
}

fn send_json(ctx: &mut Ctx, status: u16, value: &Json) -> Result<Response> {
    require_unhooked(ctx, "wp_send_json")?;
    let body = serde_json::to_string(value).expect("json serialize");
    ajax_response(ctx, status, "application/json", body.into_bytes())
}

fn send_json_success(ctx: &mut Ctx, data: Option<Json>) -> Result<Response> {
    let payload = match data {
        Some(d) => json!({ "success": true, "data": d }),
        None => json!({ "success": true }),
    };
    send_json(ctx, 200, &payload)
}

fn send_json_error(ctx: &mut Ctx, data: Json, status: u16) -> Result<Response> {
    let payload = json!({ "success": false, "data": data });
    send_json(ctx, status, &payload)
}

fn can(ctx: &mut Ctx, cap: &str) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), &[]).map_err(|e| e.to_string())
}

struct ChangesetPost {
    id: i64,
    status: String,
    content: String,
    date: String,
}

fn find_changeset_post(ctx: &mut Ctx, uuid: &str) -> Result<Option<ChangesetPost>> {
    let p = ctx.table_prefix();
    let esc = sql_escape(uuid);
    let rows = ctx
        .query_rows(&format!(
            "SELECT ID, post_status, post_content, post_date \
             FROM {p}posts \
             WHERE post_type = 'customize_changeset' AND post_name = '{esc}' \
             ORDER BY ID DESC LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    Ok(rows.first().map(|r| ChangesetPost {
        id: row_i64(r, "ID"),
        status: row_string(r, "post_status"),
        content: row_string(r, "post_content"),
        date: row_string(r, "post_date"),
    }))
}

fn now_mysql_gmt() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    format_unix_mysql(secs)
}

fn format_unix_mysql(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02}")
}

/// Core setting metadata for validation and publishing.
struct CoreSetting {
    setting_type: &'static str,
    capability: &'static str,
}

fn lookup_core_setting(id: &str, stylesheet: &str) -> Option<CoreSetting> {
    match id {
        "blogname" | "blogdescription" | "site_icon" | "show_on_front" | "page_on_front"
        | "page_for_posts" => Some(CoreSetting {
            setting_type: "option",
            capability: "manage_options",
        }),
        "nav_menus_created_posts" => Some(CoreSetting {
            setting_type: "option",
            capability: "edit_theme_options",
        }),
        "active_theme" => Some(CoreSetting {
            setting_type: "theme_mod",
            capability: "switch_themes",
        }),
        other if other == format!("custom_css[{stylesheet}]") => Some(CoreSetting {
            setting_type: "custom_css",
            capability: "edit_css",
        }),
        _ => None,
    }
}

/// `WP_Customize_Manager::save()`.
fn handle_save(ctx: &mut Ctx, request: &Request, stylesheet: &str, uuid: &str) -> Result<Response> {
    let nonce_action = format!("save-customize_{stylesheet}");
    if !ajax_nonce_ok(ctx, request, &nonce_action, "nonce")? {
        return send_json_error(ctx, json!("invalid_nonce"), 200);
    }

    let existing = find_changeset_post(ctx, uuid)?;
    let is_new = existing.is_none();

    if !can(ctx, "edit_theme_options")? {
        let code = if is_new {
            "cannot_create_changeset_post"
        } else {
            "cannot_edit_changeset_post"
        };
        return send_json_error(ctx, json!(code), 200);
    }

    // Parse `customize_changeset_data`.
    let mut input_data: Map<String, Json> = match post_string(request, "customize_changeset_data") {
        Some(raw) if !raw.is_empty() => match serde_json::from_str::<Json>(&raw) {
            Ok(Json::Object(map)) => map,
            Ok(Json::Array(arr)) if arr.is_empty() => Map::new(),
            _ => return send_json_error(ctx, json!("invalid_customize_changeset_data"), 200),
        },
        _ => Map::new(),
    };

    // Merge legacy `customized` JSON param if supplied.
    if let Some(raw) = post_string(request, "customized")
        && !raw.is_empty()
        && let Ok(Json::Object(map)) = serde_json::from_str::<Json>(&raw)
    {
        for (k, v) in map {
            input_data.entry(k).or_insert_with(|| json!({ "value": v }));
        }
    }

    let changeset_title =
        post_string(request, "customize_changeset_title").map(|s| s.trim().to_string());

    let mut changeset_status: Option<String> = None;
    let mut is_publish = false;
    if let Some(status) = post_string(request, "customize_changeset_status") {
        if !matches!(status.as_str(), "draft" | "pending" | "publish" | "future") {
            return send_json_error(ctx, json!("bad_customize_changeset_status"), 400);
        }
        is_publish = matches!(status.as_str(), "publish" | "future");
        if is_publish && !can(ctx, "edit_theme_options")? {
            return send_json_error(ctx, json!("changeset_publish_unauthorized"), 403);
        }
        changeset_status = Some(status);
    }

    let autosave = post_string(request, "customize_changeset_autosave")
        .is_some_and(|v| !v.is_empty() && v != "0" && v != "false");

    // Check if existing changeset is already published or trashed.
    if let Some(ref post) = existing
        && matches!(post.status.as_str(), "publish" | "trash")
    {
        let mut err = json!({
            "message": "The previous set of changes has already been published. Please try saving your current set of changes again.",
            "code": "changeset_already_published",
            "next_changeset_uuid": wp_generate_uuid4(),
        });
        if autosave {
            err["autosaved"] = json!(false);
        }
        return send_json_error(ctx, err, 200);
    }

    // Validate settings.
    let mut setting_validities = Map::new();
    let mut invalid_count = 0usize;
    for setting_id in input_data.keys() {
        match lookup_core_setting(setting_id, stylesheet) {
            Some(meta) => {
                let cap_ok = if meta.capability == "edit_css" {
                    can(ctx, "unfiltered_html")? && can(ctx, "edit_theme_options")?
                } else {
                    can(ctx, meta.capability)?
                };
                if cap_ok {
                    setting_validities.insert(setting_id.clone(), json!(true));
                } else {
                    invalid_count += 1;
                    setting_validities.insert(
                        setting_id.clone(),
                        json!({
                            "unauthorized": {
                                "message": "Unauthorized to modify setting.",
                                "data": null
                            }
                        }),
                    );
                }
            }
            None => {
                invalid_count += 1;
                setting_validities.insert(
                    setting_id.clone(),
                    json!({
                        "unrecognized": {
                            "message": "Setting does not exist or is unrecognized.",
                            "data": null
                        }
                    }),
                );
            }
        }
    }

    let update_transactionally = changeset_status.is_some();
    if update_transactionally && invalid_count > 0 {
        let msg = if invalid_count == 1 {
            "Unable to save due to 1 invalid setting.".to_string()
        } else {
            format!("Unable to save due to {invalid_count} invalid settings.")
        };
        let mut resp = json!({
            "message": msg,
            "code": "transaction_fail",
            "setting_validities": setting_validities,
        });
        if autosave {
            resp["autosaved"] = json!(false);
        }
        return send_json_error(ctx, resp, 200);
    }

    // Merge new data into existing changeset JSON.
    let mut data: Map<String, Json> = existing
        .as_ref()
        .and_then(|p| serde_json::from_str::<Json>(&p.content).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    let now_gmt = now_mysql_gmt();
    let user_id = ctx.current_user;
    for (setting_id, setting_params) in &input_data {
        let Some(meta) = lookup_core_setting(setting_id, stylesheet) else {
            continue;
        };
        if setting_validities.get(setting_id) != Some(&json!(true)) {
            continue;
        }
        let changeset_setting_id = if meta.setting_type == "theme_mod" {
            format!("{stylesheet}::{setting_id}")
        } else {
            setting_id.clone()
        };
        if setting_params.is_null() {
            data.remove(&changeset_setting_id);
        } else if let Some(params_obj) = setting_params.as_object() {
            let mut merged = data
                .get(&changeset_setting_id)
                .and_then(Json::as_object)
                .cloned()
                .unwrap_or_default();
            for (k, v) in params_obj {
                merged.insert(k.clone(), v.clone());
            }
            merged.insert("type".into(), json!(meta.setting_type));
            merged.insert("user_id".into(), json!(user_id));
            merged.insert("date_modified_gmt".into(), json!(now_gmt));
            merged.remove("starter_content");
            data.insert(changeset_setting_id, Json::Object(merged));
        }
    }

    let post_content =
        serde_json::to_string_pretty(&Json::Object(data.clone())).expect("json serialize");
    let p = ctx.table_prefix();
    let esc_content = sql_escape(&post_content);
    let esc_now = sql_escape(&now_gmt);
    let final_status = changeset_status.clone().unwrap_or_else(|| {
        existing
            .as_ref()
            .map_or_else(|| "auto-draft".into(), |e| e.status.clone())
    });

    let post_id = if let Some(ref post) = existing {
        let title_sql = match &changeset_title {
            Some(t) => format!(", post_title = '{}'", sql_escape(t)),
            None => String::new(),
        };
        let status_sql = sql_escape(&final_status);
        ctx.database
            .execute(
                &mut ctx.connection,
                &format!(
                    "UPDATE {p}posts SET post_content = '{esc_content}', post_status = '{status_sql}', \
                     post_modified = '{esc_now}', post_modified_gmt = '{esc_now}'{title_sql} \
                     WHERE ID = {}",
                    post.id
                ),
            )
            .map_err(|e| e.to_string())?;
        post.id
    } else {
        let esc_uuid = sql_escape(uuid);
        let esc_title = sql_escape(changeset_title.as_deref().unwrap_or(""));
        let status_sql = sql_escape(&final_status);
        ctx.database
            .execute(
                &mut ctx.connection,
                &format!(
                    "INSERT INTO {p}posts \
                     (post_author, post_date, post_date_gmt, post_content, post_title, post_excerpt, \
                      post_status, comment_status, ping_status, post_password, post_name, to_ping, \
                      pinged, post_modified, post_modified_gmt, post_content_filtered, post_parent, \
                      guid, menu_order, post_type, post_mime_type, comment_count) \
                     VALUES ({user_id}, '{esc_now}', '{esc_now}', '{esc_content}', '{esc_title}', '', \
                      '{status_sql}', 'closed', 'closed', '', '{esc_uuid}', '', '', \
                      '{esc_now}', '{esc_now}', '', 0, '', 0, 'customize_changeset', '', 0)"
                ),
            )
            .map_err(|e| e.to_string())?;
        let rows = ctx
            .query_rows("SELECT LAST_INSERT_ID() AS id")
            .map_err(|e| e.to_string())?;
        rows.first().map_or(0, |r| row_i64(r, "id"))
    };

    // Publish settings if status is `publish`, then trash the changeset post
    // (revisions are not enabled for `customize_changeset`).
    let mut reported_status = final_status.clone();
    if changeset_status.as_deref() == Some("publish") {
        publish_changeset_values(ctx, &data, stylesheet)?;
        trash_changeset_post(ctx, post_id, "publish")?;
        if is_publish {
            reported_status = "publish".into();
        }
    }

    if reported_status != "publish" {
        set_changeset_lock(ctx, post_id, user_id)?;
    }

    let mut resp = Map::new();
    resp.insert(
        "setting_validities".into(),
        Json::Object(setting_validities),
    );
    resp.insert("changeset_status".into(), json!(reported_status));
    if reported_status == "future"
        && let Some(post) = find_changeset_post(ctx, uuid)?
    {
        resp.insert("changeset_date".into(), json!(post.date));
    }
    if reported_status == "publish" || reported_status == "trash" {
        resp.insert("next_changeset_uuid".into(), json!(wp_generate_uuid4()));
    }
    if autosave {
        resp.insert("autosaved".into(), json!(true));
    }

    send_json_success(ctx, Some(Json::Object(resp)))
}

fn publish_changeset_values(
    ctx: &mut Ctx,
    data: &Map<String, Json>,
    stylesheet: &str,
) -> Result<()> {
    let theme_prefix = format!("{stylesheet}::");
    for (raw_id, entry) in data {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(val) = obj.get("value") else {
            continue;
        };
        let setting_id = raw_id
            .strip_prefix(theme_prefix.as_str())
            .unwrap_or(raw_id.as_str());
        let Some(meta) = lookup_core_setting(setting_id, stylesheet) else {
            continue;
        };
        let cap_ok = if meta.capability == "edit_css" {
            can(ctx, "unfiltered_html")? && can(ctx, "edit_theme_options")?
        } else {
            can(ctx, meta.capability)?
        };
        if !cap_ok {
            continue;
        }
        match meta.setting_type {
            "option" => {
                let php_val = json_to_php_value(val);
                wprs_options::update(ctx, setting_id, php_val, &Value::Null)
                    .map_err(|e| e.to_string())?;
            }
            "custom_css" => {
                if let Some(css) = val.as_str() {
                    save_custom_css_post(ctx, stylesheet, css)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn json_to_php_value(v: &Json) -> Value {
    match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else {
                Value::String(n.to_string().into_bytes())
            }
        }
        Json::String(s) => Value::String(s.as_bytes().to_vec()),
        Json::Array(arr) => {
            let mut php = PhpArray::new();
            for (i, item) in arr.iter().enumerate() {
                php.insert(Key::Int(i as i64), json_to_php_value(item));
            }
            Value::Array(php)
        }
        Json::Object(map) => {
            let mut php = PhpArray::new();
            for (k, item) in map {
                php.insert(Key::String(k.as_bytes().to_vec()), json_to_php_value(item));
            }
            Value::Array(php)
        }
    }
}

fn save_custom_css_post(ctx: &mut Ctx, stylesheet: &str, css: &str) -> Result<()> {
    let p = ctx.table_prefix();
    let esc_sheet = sql_escape(stylesheet);
    let esc_css = sql_escape(css);
    let now = now_mysql_gmt();
    let esc_now = sql_escape(&now);
    let rows = ctx
        .query_rows(&format!(
            "SELECT ID FROM {p}posts WHERE post_type = 'custom_css' AND post_name = '{esc_sheet}' LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    let post_id = if let Some(row) = rows.first() {
        let id = row_i64(row, "ID");
        ctx.database
            .execute(
                &mut ctx.connection,
                &format!(
                    "UPDATE {p}posts SET post_content = '{esc_css}', post_modified = '{esc_now}', \
                     post_modified_gmt = '{esc_now}' WHERE ID = {id}"
                ),
            )
            .map_err(|e| e.to_string())?;
        id
    } else {
        let user_id = ctx.current_user;
        ctx.database
            .execute(
                &mut ctx.connection,
                &format!(
                    "INSERT INTO {p}posts \
                     (post_author, post_date, post_date_gmt, post_content, post_title, post_excerpt, \
                      post_status, comment_status, ping_status, post_password, post_name, to_ping, \
                      pinged, post_modified, post_modified_gmt, post_content_filtered, post_parent, \
                      guid, menu_order, post_type, post_mime_type, comment_count) \
                     VALUES ({user_id}, '{esc_now}', '{esc_now}', '{esc_css}', '{esc_sheet}', '', \
                      'publish', 'closed', 'closed', '', '{esc_sheet}', '', '', \
                      '{esc_now}', '{esc_now}', '', 0, '', 0, 'custom_css', '', 0)"
                ),
            )
            .map_err(|e| e.to_string())?;
        let id_rows = ctx
            .query_rows("SELECT LAST_INSERT_ID() AS id")
            .map_err(|e| e.to_string())?;
        id_rows.first().map_or(0, |r| row_i64(r, "id"))
    };

    let opt_name = format!("theme_mods_{stylesheet}");
    let mut mods = match wprs_options::get(ctx, &opt_name, None).map_err(|e| e.to_string())? {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };
    mods.insert(
        Key::String(b"custom_css_post_id".to_vec()),
        Value::Int(post_id),
    );
    wprs_options::update(ctx, &opt_name, Value::Array(mods), &Value::Null)
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn trash_changeset_post(ctx: &mut Ctx, post_id: i64, previous_status: &str) -> Result<()> {
    let p = ctx.table_prefix();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let esc_prev = sql_escape(previous_status);
    ctx.database
        .execute(
            &mut ctx.connection,
            &format!(
                "INSERT INTO {p}postmeta (post_id, meta_key, meta_value) \
                 VALUES ({post_id}, '_wp_trash_meta_status', '{esc_prev}'), \
                        ({post_id}, '_wp_trash_meta_time', '{now}')"
            ),
        )
        .map_err(|e| e.to_string())?;
    ctx.database
        .execute(
            &mut ctx.connection,
            &format!("UPDATE {p}posts SET post_status = 'trash' WHERE ID = {post_id}"),
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// `WP_Customize_Manager::handle_changeset_trash_request()`.
fn handle_trash(ctx: &mut Ctx, request: &Request, uuid: &str) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "trash_customize_changeset", "nonce")? {
        return send_json_error(
            ctx,
            json!({
                "code": "invalid_nonce",
                "message": "There was an authentication problem. Please reload and try again."
            }),
            200,
        );
    }
    let Some(post) = find_changeset_post(ctx, uuid)? else {
        return send_json_error(
            ctx,
            json!({
                "message": "No changes saved yet, so there is nothing to trash.",
                "code": "non_existent_changeset"
            }),
            200,
        );
    };
    if !can(ctx, "edit_theme_options")? {
        return send_json_error(
            ctx,
            json!({
                "code": "changeset_trash_unauthorized",
                "message": "Unable to trash changes."
            }),
            200,
        );
    }
    if post.status == "trash" {
        return send_json_error(
            ctx,
            json!({
                "message": "Changes have already been trashed.",
                "code": "changeset_already_trashed"
            }),
            200,
        );
    }
    trash_changeset_post(ctx, post.id, &post.status)?;
    send_json_success(ctx, None)
}

/// `WP_Customize_Manager::refresh_nonces()`.
fn handle_refresh_nonces(ctx: &mut Ctx, stylesheet: &str) -> Result<Response> {
    if !can(ctx, "customize")? {
        return send_json_error(ctx, json!("not_allowed"), 403);
    }
    let mut map = Map::new();
    map.insert(
        "save".into(),
        json!(nonce(ctx, &format!("save-customize_{stylesheet}"))?),
    );
    map.insert(
        "preview".into(),
        json!(nonce(ctx, &format!("preview-customize_{stylesheet}"))?),
    );
    map.insert("switch_themes".into(), json!(nonce(ctx, "switch_themes")?));
    map.insert(
        "dismiss_autosave_or_lock".into(),
        json!(nonce(ctx, "customize_dismiss_autosave_or_lock")?),
    );
    map.insert(
        "override_lock".into(),
        json!(nonce(ctx, "customize_override_changeset_lock")?),
    );
    map.insert(
        "trash".into(),
        json!(nonce(ctx, "trash_customize_changeset")?),
    );
    map.insert(
        "customize-menus".into(),
        json!(nonce(ctx, "customize-menus")?),
    );
    send_json_success(ctx, Some(Json::Object(map)))
}

/// `WP_Customize_Manager::handle_override_changeset_lock_request()`.
fn handle_override_lock(ctx: &mut Ctx, request: &Request, uuid: &str) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "customize_override_changeset_lock", "nonce")? {
        return send_json_error(
            ctx,
            json!({
                "code": "invalid_nonce",
                "message": "Security check failed."
            }),
            200,
        );
    }
    let Some(post) = find_changeset_post(ctx, uuid)? else {
        return send_json_error(
            ctx,
            json!({
                "code": "no_changeset_found_to_take_over",
                "message": "No changeset found to take over"
            }),
            200,
        );
    };
    if !can(ctx, "edit_theme_options")? {
        return send_json_error(
            ctx,
            json!({
                "code": "cannot_remove_changeset_lock",
                "message": "Sorry, you are not allowed to take over."
            }),
            200,
        );
    }
    let user_id = ctx.current_user;
    set_changeset_lock(ctx, post.id, user_id)?;
    send_json_success(ctx, Some(json!("changeset_taken_over")))
}

/// `WP_Customize_Manager::handle_dismiss_autosave_or_lock_request()`.
fn handle_dismiss_autosave_or_lock(
    ctx: &mut Ctx,
    request: &Request,
    uuid: &str,
) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "customize_dismiss_autosave_or_lock", "nonce")? {
        return send_json_error(ctx, json!("invalid_nonce"), 403);
    }
    let post = find_changeset_post(ctx, uuid)?;
    let dismiss_lock = post_string(request, "dismiss_lock")
        .is_some_and(|v| !v.is_empty() && v != "0" && v != "false");
    let dismiss_autosave = post_string(request, "dismiss_autosave")
        .is_some_and(|v| !v.is_empty() && v != "0" && v != "false");

    let p = ctx.table_prefix();
    if dismiss_lock {
        if post.is_none() && !dismiss_autosave {
            return send_json_error(ctx, json!("no_changeset_to_dismiss_lock"), 404);
        }
        if !can(ctx, "edit_theme_options")? {
            if !dismiss_autosave {
                return send_json_error(ctx, json!("cannot_remove_changeset_lock"), 403);
            }
        } else if let Some(ref cp) = post {
            ctx.database
                .execute(
                    &mut ctx.connection,
                    &format!(
                        "DELETE FROM {p}postmeta WHERE post_id = {} AND meta_key = '_edit_lock'",
                        cp.id
                    ),
                )
                .map_err(|e| e.to_string())?;
        }
        if !dismiss_autosave {
            return send_json_success(ctx, Some(json!("changeset_lock_dismissed")));
        }
    }

    if dismiss_autosave {
        let user_id = ctx.current_user;
        let rows = ctx
            .query_rows(&format!(
                "SELECT ID FROM {p}posts \
                 WHERE post_type = 'customize_changeset' AND post_status = 'auto-draft' \
                   AND post_author = {user_id}"
            ))
            .map_err(|e| e.to_string())?;
        if rows.is_empty() {
            return send_json_error(ctx, json!("no_auto_draft_to_delete"), 404);
        }
        for row in &rows {
            let id = row_i64(row, "ID");
            ctx.database
                .execute(
                    &mut ctx.connection,
                    &format!("DELETE FROM {p}postmeta WHERE post_id = {id}"),
                )
                .map_err(|e| e.to_string())?;
            ctx.database
                .execute(
                    &mut ctx.connection,
                    &format!("DELETE FROM {p}posts WHERE ID = {id}"),
                )
                .map_err(|e| e.to_string())?;
        }
        return send_json_success(ctx, Some(json!("auto_draft_dismissed")));
    }

    send_json_error(ctx, json!("no_changeset_to_dismiss_lock"), 404)
}
