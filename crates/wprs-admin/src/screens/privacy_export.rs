//! admin-ajax.php's wp-privacy-export-personal-data action:
//! wp_ajax_wp_privacy_export_personal_data() with the core exporters (user,
//! comments, media, in their filter-priority order), the
//! wp_privacy_personal_data_export_page default
//! (wp_privacy_process_personal_data_export_page: the _export_data_raw
//! accumulation, the grouping and, after the last exporter,
//! wp_privacy_generate_personal_data_export_file's zip of export.json and
//! index.html), then either the export URL in the response or
//! wp_privacy_send_personal_data_export_email() and the completed request.
use super::page::{self, esc_attr, esc_html, esc_url, lossy};
use super::privacy_requests::AjaxReply;
use super::{Result, require_unhooked, unsupported};
use crate::{Ctx, login};
use serde_json::{Map, Value as Json, json};
use wprs_model::meta::{self, MetaType};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;

fn json_error(message: &str) -> Result<AjaxReply> {
    Ok(AjaxReply::Json(
        json!({ "success": false, "data": message }),
    ))
}

fn field(row: &wprs_query::Row, name: &str) -> Vec<u8> {
    wprs_feeds::content::field(row, name)
}

/// sanitize_title_with_dashes( $title ) in the display context.
fn anchor(title: &[u8]) -> Result<Vec<u8>> {
    wprs_formatting::slug::sanitize_title_with_dashes::<std::convert::Infallible>(title, false)
        .map_err(|e| format!("sanitize_title_with_dashes: {e:?}"))
}

fn text(bytes: &[u8]) -> String {
    lossy(bytes)
}

/// One exported item: group_id, group_label, group_description, item_id
/// and its name/value pairs, as the exporters return it.
fn item(
    group_id: &str,
    label: &str,
    description: &str,
    item_id: String,
    data: Vec<(&str, String)>,
) -> Json {
    let data: Vec<Json> = data
        .into_iter()
        .map(|(name, value)| json!({ "name": name, "value": value }))
        .collect();
    json!({
        "group_id": group_id,
        "group_label": label,
        "group_description": description,
        "item_id": item_id,
        "data": data,
    })
}

/// wp_user_personal_data_exporter( $email ): the profile group; users with
/// a community events location or session tokens refuse (date_i18n).
fn user_exporter(ctx: &mut Ctx, email: &[u8]) -> Result<(Vec<Json>, bool)> {
    require_unhooked(ctx, "wp_privacy_additional_user_profile_data")?;
    let email = wprs_auth::pluggable::php_trim(email).to_vec();
    let p = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT * FROM {p}users WHERE user_email = '{}' LIMIT 1",
            lossy(&wprs_db::esc_sql(&email))
        ))
        .map_err(|e| e.to_string())?;
    let Some(user) = rows.first() else {
        return Ok((Vec::new(), true));
    };
    let id = field(user, "ID");
    let id_text = text(&id);
    let meta = |ctx: &mut Ctx, key: &str| -> Result<Option<Vec<u8>>> {
        Ok(ctx
            .query_column(&format!(
                "SELECT meta_value FROM {p}usermeta WHERE user_id = {id_text} AND meta_key = '{key}' ORDER BY umeta_id LIMIT 1"
            ))
            .map_err(|e| e.to_string())?
            .into_iter()
            .next())
    };
    if meta(ctx, "community-events-location")?.is_some() || meta(ctx, "session_tokens")?.is_some() {
        return unsupported(
            "exporting users with session tokens or an events location (date_i18n)",
        );
    }
    let mut data = Vec::new();
    for (key, name) in [
        ("ID", "User ID"),
        ("user_login", "User Login Name"),
        ("user_nicename", "User Nice Name"),
        ("user_email", "User Email"),
        ("user_url", "User URL"),
        ("user_registered", "User Registration Date"),
        ("display_name", "User Display Name"),
        ("nickname", "User Nickname"),
        ("first_name", "User First Name"),
        ("last_name", "User Last Name"),
        ("description", "User Description"),
    ] {
        let value = if matches!(key, "nickname" | "first_name" | "last_name" | "description") {
            meta(ctx, key)?.unwrap_or_default()
        } else {
            field(user, key)
        };
        // ! empty( $value ).
        if !value.is_empty() && value != b"0" {
            data.push((name, text(&value)));
        }
    }
    let item = item(
        "user",
        "User",
        "User&#8217;s profile data.",
        format!("user-{id_text}"),
        data,
    );
    Ok((vec![item], true))
}

/// wp_comments_personal_data_exporter( $email, $page ): 500 a page.
fn comments_exporter(ctx: &mut Ctx, email: &[u8], page_index: i64) -> Result<(Vec<Json>, bool)> {
    for hook in ["get_comment_text", "get_comment_link"] {
        require_unhooked(ctx, hook)?;
    }
    let p = ctx.table_prefix();
    let offset = (page_index - 1).max(0) * 500;
    let rows = ctx
        .query_rows(&format!(
            "SELECT * FROM {p}comments WHERE comment_author_email = '{}' AND ( comment_approved = '0' OR comment_approved = '1' ) ORDER BY comment_ID ASC LIMIT {offset}, 500",
            lossy(&wprs_db::esc_sql(email))
        ))
        .map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    for comment in &rows {
        let mut data = Vec::new();
        for (key, name) in [
            ("comment_author", "Comment Author"),
            ("comment_author_email", "Comment Author Email"),
            ("comment_author_url", "Comment Author URL"),
            ("comment_author_IP", "Comment Author IP"),
            ("comment_agent", "Comment Author User Agent"),
            ("comment_date", "Comment Date"),
            ("comment_content", "Comment Content"),
            ("comment_link", "Comment URL"),
        ] {
            let value = match key {
                "comment_link" => {
                    let link = wprs_theme::comments::comment_link(ctx, comment)
                        .map_err(|e| e.to_string())?;
                    let url = esc_url(ctx, &link)?;
                    let shown = esc_html(ctx, &link)?;
                    format!("<a href=\"{url}\" target=\"_blank\">{shown}</a>")
                }
                // get_comment_text(): the content (no default filter).
                _ => text(&field(comment, key)),
            };
            if !value.is_empty() && value != "0" {
                data.push((name, value));
            }
        }
        items.push(item(
            "comments",
            "Comments",
            "User&#8217;s comment data.",
            format!("comment-{}", text(&field(comment, "comment_ID"))),
            data,
        ));
    }
    Ok((items, rows.len() < 500))
}

/// wp_media_personal_data_exporter( $email, $page ): 50 attachments a page
/// authored by the user with that email, ordered by ID ASC.
fn media_exporter(ctx: &mut Ctx, email: &[u8], page: i64) -> Result<(Vec<Json>, bool)> {
    let p = ctx.table_prefix();
    let user = ctx
        .query_column(&format!(
            "SELECT ID FROM {p}users WHERE user_email = '{}' LIMIT 1",
            lossy(&wprs_db::esc_sql(email))
        ))
        .map_err(|e| e.to_string())?;
    let Some(user) = user.first() else {
        return Ok((Vec::new(), true));
    };
    let offset = (page - 1) * 50;
    let attachments = ctx
        .query_column(&format!(
            "SELECT ID FROM {p}posts WHERE post_author = {} AND post_type = 'attachment' AND post_status NOT IN ('trash', 'auto-draft') ORDER BY ID ASC LIMIT {offset}, 51",
            text(user)
        ))
        .map_err(|e| e.to_string())?;
    let done = attachments.len() <= 50;
    let mut items = Vec::new();
    for raw_id in attachments.into_iter().take(50) {
        let post_id: i64 = text(&raw_id).parse().unwrap_or(0);
        if post_id <= 0 {
            continue;
        }
        if let Some(url) = wprs_theme::attachment::wp_get_attachment_url(ctx, post_id)
            .map_err(|e| e.to_string())?
            && !url.is_empty()
        {
            items.push(item(
                "media",
                "Media",
                "User&#8217;s media data.",
                format!("post-{post_id}"),
                vec![("URL", text(&url))],
            ));
        }
    }
    Ok((items, done))
}

/// A stored PHP value as JSON: lists (keys 0..n) as arrays, other arrays as
/// objects, as json_encode() maps them.
pub(crate) fn value_json(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Int(n) => json!(n),
        Value::Float(f) => json!(f),
        Value::String(s) => Json::String(lossy(s)),
        Value::Array(array) => {
            let list = array
                .iter()
                .enumerate()
                .all(|(i, (key, _))| matches!(key, Key::Int(k) if *k == i as i64));
            if list {
                Json::Array(array.iter().map(|(_, v)| value_json(v)).collect())
            } else {
                let mut map = Map::new();
                for (key, v) in array.iter() {
                    let key = match key {
                        Key::Int(n) => n.to_string(),
                        Key::String(s) => lossy(s),
                    };
                    map.insert(key, value_json(v));
                }
                Json::Object(map)
            }
        }
        _ => Json::Null,
    }
}

/// get_post_meta( $id, $key, true ) of a structured value.
fn post_meta(ctx: &mut Ctx, id: i64, key: &str) -> Result<Option<Value>> {
    let p = ctx.table_prefix();
    Ok(ctx
        .query_column(&format!(
            "SELECT meta_value FROM {p}postmeta WHERE post_id = {id} AND meta_key = '{key}' ORDER BY meta_id LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .map(|raw| wprs_php::storage::decode_stored(&raw)))
}

fn update_meta(ctx: &mut Ctx, id: i64, key: &str, value: Value) -> Result<()> {
    meta::update(ctx, MetaType::Post, id as u64, key.as_bytes(), value)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// delete_post_meta( $id, $key ).
fn delete_meta(ctx: &mut Ctx, id: i64, key: &str) -> Result<()> {
    let p = ctx.table_prefix();
    ctx.query_rows(&format!(
        "DELETE FROM {p}postmeta WHERE post_id = {id} AND meta_key = '{key}'"
    ))
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// PHP json_encode() of a decoded value (wp_json_encode's defaults).
fn php_json(value: &Json) -> Result<String> {
    wprs_php::functions::json_encode_decoded(value)
        .ok_or_else(|| "personal data with numbers PHP prints differently".to_string())
}

/// wp_privacy_generate_personal_data_export_group_html().
fn group_html(
    ctx: &mut Ctx,
    group: &Map<String, Json>,
    group_id: &str,
    groups_count: usize,
) -> Result<String> {
    let label = group["group_label"].as_str().unwrap_or_default();
    let anchor = anchor(format!("{label}-{group_id}").as_bytes())?;
    let mut html = format!(
        "<h2 id=\"{}\">{}",
        esc_attr(ctx, &anchor)?,
        esc_html(ctx, label.as_bytes())?
    );
    let items = group["items"].as_object().cloned().unwrap_or_default();
    if items.len() > 1 {
        html.push_str(&format!(" <span class=\"count\">({})</span>", items.len()));
    }
    html.push_str("</h2>");
    let description = group["group_description"].as_str().unwrap_or_default();
    if !description.is_empty() && description != "0" {
        html.push_str(&format!(
            "<p>{}</p>",
            esc_html(ctx, description.as_bytes())?
        ));
    }
    html.push_str("<div>");
    for (_, data) in items {
        html.push_str("<table><tbody>");
        for datum in data.as_array().cloned().unwrap_or_default() {
            let name = datum["name"].as_str().unwrap_or_default().to_string();
            let mut value = datum["value"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| datum["value"].to_string());
            if !value.contains(' ')
                && (value.starts_with("http://") || value.starts_with("https://"))
            {
                value = format!(
                    "<a href=\"{}\">{}</a>",
                    esc_url(ctx, value.as_bytes())?,
                    esc_html(ctx, value.as_bytes())?
                );
            }
            let kept = wprs_formatting::kses::kses_context(
                ctx,
                value.as_bytes(),
                &Value::String(b"personal_data_export".to_vec()),
            )
            .map_err(|e| format!("kses: {e:?}"))?;
            html.push_str(&format!(
                "<tr><th>{}</th><td>{}</td></tr>",
                esc_html(ctx, name.as_bytes())?,
                lossy(&kept)
            ));
        }
        html.push_str("</tbody></table>");
    }
    if groups_count > 1 {
        html.push_str("<div class=\"return-to-top\"><a href=\"#top\"><span aria-hidden=\"true\">&uarr; </span> Go to top</a></div>");
    }
    html.push_str("</div>");
    Ok(html)
}

/// A zip of stored (uncompressed) entries.
fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let crc = crc32fast::hash(data);
        let offset = out.len() as u32;
        let header = |signature: u32, central_entry: bool, out: &mut Vec<u8>| {
            out.extend(signature.to_le_bytes());
            if central_entry {
                out.extend(20u16.to_le_bytes());
            }
            out.extend(20u16.to_le_bytes()); // version needed
            out.extend(0u16.to_le_bytes()); // flags
            out.extend(0u16.to_le_bytes()); // stored
            out.extend(0u16.to_le_bytes()); // time
            out.extend(0x21u16.to_le_bytes()); // date: 1980-01-01
            out.extend(crc.to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes()); // extra
            if central_entry {
                out.extend(0u16.to_le_bytes()); // comment
                out.extend(0u16.to_le_bytes()); // disk
                out.extend(0u16.to_le_bytes()); // internal attributes
                out.extend(0u32.to_le_bytes()); // external attributes
                out.extend(offset.to_le_bytes());
            }
            out.extend(name.as_bytes());
        };
        header(0x0403_4b50, false, &mut out);
        out.extend(*data);
        header(0x0201_4b50, true, &mut central);
    }
    let central_offset = out.len() as u32;
    out.extend(&central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(central_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

/// wp_privacy_generate_personal_data_export_file( $request_id ): Ok(Err) is
/// the wp_send_json_error message.
fn generate_export_file(
    ctx: &mut Ctx,
    id: i64,
    email: &[u8],
    groups: &Map<String, Json>,
) -> Result<std::result::Result<(), String>> {
    require_unhooked(ctx, "wp_privacy_personal_data_export_file_created")?;
    let rest = |e: wprs_rest::RestError| e.to_string();
    let uploads = wprs_rest::media_writes::upload_dir(ctx, None).map_err(rest)?;
    let dir = uploads.basedir.join("wp-personal-data-exports");
    if std::fs::create_dir_all(&dir).is_err() {
        return Ok(Err("Unable to create personal data export folder.".into()));
    }
    let index = dir.join("index.php");
    if !index.exists() && std::fs::write(&index, "<?php\n// Silence is golden.\n").is_err() {
        return Ok(Err(
            "Unable to protect personal data export folder from browsing.".into(),
        ));
    }
    // wp_generate_password( 32, false, false ).
    require_unhooked(ctx, "random_password")?;
    let obscura = wprs_auth::pluggable::generate_password(32).map_err(|_| "random source")?;
    let basename = format!("wp-personal-data-file-{obscura}");
    let title = format!("Personal Data Export for {}", lossy(email));
    let blogname = page::option_bytes(ctx, "blogname")?;
    let home = login::home_url(ctx, "")?;
    // current_time( 'mysql' ).
    let now = wprs_theme::date::current_time_mysql(ctx, false).map_err(|e| format!("{e:?}"))?;
    let mut all = Map::new();
    all.insert(
        "about".into(),
        json!({
            "group_label": "About",
            "group_description": "Overview of export report.",
            "items": {
                "about-1": [
                    { "name": "Report generated for", "value": lossy(email) },
                    { "name": "For site", "value": lossy(&blogname) },
                    { "name": "At URL", "value": lossy(&home) },
                    { "name": "On", "value": now },
                ]
            }
        }),
    );
    for (key, value) in groups {
        all.insert(key.clone(), value.clone());
    }
    let groups_json = php_json(&Json::Object(all.clone()))?;
    let title_json = serde_json::to_string(&title).map_err(|e| e.to_string())?;
    let json_report = format!("{{{title_json}:{groups_json}}}");
    let mut html = String::from(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta http-equiv='Content-Type' content='text/html; charset=UTF-8' />\n<style>body { color: black; font-family: Arial, sans-serif; font-size: 11pt; margin: 15px auto; width: 860px; }table { background: #f0f0f0; border: 1px solid #ddd; margin-bottom: 20px; width: 100%; }th { padding: 5px; text-align: left; width: 20%; }td { padding: 5px; }tr:nth-child(odd) { background-color: #fafafa; }.return-to-top { text-align: right; }</style><title>",
    );
    html.push_str(&esc_html(ctx, title.as_bytes())?);
    html.push_str("</title></head>\n<body>\n<h1 id=\"top\">Personal Data Export</h1>");
    let count = all.len();
    if count > 1 {
        html.push_str("<div id=\"table_of_contents\"><h2>Table of Contents</h2><ul>");
        for (group_id, group) in &all {
            let label = group["group_label"].as_str().unwrap_or_default();
            let mut shown = esc_html(ctx, label.as_bytes())?;
            let anchor = anchor(format!("{label}-{group_id}").as_bytes())?;
            let items = group["items"].as_object().map_or(0, Map::len);
            if items > 1 {
                shown.push_str(&format!(" <span class=\"count\">({items})</span>"));
            }
            html.push_str(&format!(
                "<li><a href=\"#{}\">{shown}</a></li>",
                esc_attr(ctx, &anchor)?
            ));
        }
        html.push_str("</ul></div>");
    }
    for (group_id, group) in &all {
        let group = group.as_object().cloned().unwrap_or_default();
        html.push_str(&group_html(ctx, &group, group_id, count)?);
    }
    html.push_str("</body>\n</html>\n");
    // The archive name: _export_file_name, else a new one.
    let archive = match post_meta(ctx, id, "_export_file_name")? {
        Some(Value::String(name)) if !name.is_empty() => lossy(&name),
        _ => {
            if post_meta(ctx, id, "_export_file_path")?.is_some() {
                return unsupported("legacy _export_file_path export metadata");
            }
            let name = format!("{basename}.zip");
            update_meta(
                ctx,
                id,
                "_export_file_name",
                Value::String(name.clone().into_bytes()),
            )?;
            name
        }
    };
    let Some(path) = resolve_safe_export_path(&dir, &archive) else {
        return Ok(Err(
            "Unable to open personal data export file (archive) for writing.".into(),
        ));
    };
    let _ = std::fs::remove_file(&path);
    let bytes = zip(&[
        ("export.json", json_report.as_bytes()),
        ("index.html", html.as_bytes()),
    ]);
    if std::fs::write(&path, bytes).is_err() {
        return Ok(Err(
            "Unable to open personal data export file (archive) for writing.".into(),
        ));
    }
    Ok(Ok(()))
}

/// Validates that an export archive name is a plain filename with no path
/// separators, traversal segments, or NUL bytes.
fn is_safe_export_file_name(name: &str) -> bool {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.contains("..")
    {
        return false;
    }
    let mut comps = std::path::Path::new(name).components();
    matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none()
}

/// Resolves `archive` strictly inside `dir`, rejecting traversal paths,
/// non-plain filenames, and symlinks pointing outside `dir`.
fn resolve_safe_export_path(dir: &std::path::Path, archive: &str) -> Option<std::path::PathBuf> {
    if !is_safe_export_file_name(archive) {
        return None;
    }
    let canonical_dir = std::fs::canonicalize(dir).ok()?;
    let candidate = canonical_dir.join(archive);
    if candidate.parent() != Some(canonical_dir.as_path()) {
        return None;
    }
    if let Ok(meta) = std::fs::symlink_metadata(&candidate) {
        if meta.file_type().is_symlink() {
            return None;
        }
        let canonical_target = std::fs::canonicalize(&candidate).ok()?;
        if !canonical_target.starts_with(&canonical_dir) || canonical_target == canonical_dir {
            return None;
        }
    }
    Some(candidate)
}

/// wp_privacy_exports_url() . _export_file_name.
fn export_file_url(ctx: &mut Ctx, id: i64) -> Result<String> {
    let rest = |e: wprs_rest::RestError| e.to_string();
    require_unhooked(ctx, "wp_privacy_exports_url")?;
    let uploads = wprs_rest::media_writes::upload_dir(ctx, None).map_err(rest)?;
    let name = match post_meta(ctx, id, "_export_file_name")? {
        Some(Value::String(name)) => {
            let s = lossy(&name);
            if is_safe_export_file_name(&s) {
                s
            } else {
                String::new()
            }
        }
        _ => String::new(),
    };
    Ok(format!(
        "{}/wp-personal-data-exports/{name}",
        lossy(&uploads.baseurl)
    ))
}

/// wp_privacy_send_personal_data_export_email( $request_id ): Ok(false)
/// when wp_mail() fails.
fn send_export_email(ctx: &mut Ctx, request: &wprs_rest::UserRequest) -> Result<bool> {
    use wprs_mail::notify::{Quotes, wp_specialchars_decode};
    for hook in [
        "wp_privacy_export_expiration",
        "wp_privacy_personal_data_email_to",
        "wp_privacy_personal_data_email_subject",
        "wp_privacy_personal_data_email_content",
        "wp_privacy_personal_data_email_headers",
    ] {
        require_unhooked(ctx, hook)?;
    }
    if request.user_id != 0 {
        let p = ctx.table_prefix();
        let locale = ctx
            .query_column(&format!(
                "SELECT meta_value FROM {p}usermeta WHERE user_id = {} AND meta_key = 'locale' LIMIT 1",
                request.user_id
            ))
            .map_err(|e| e.to_string())?
            .into_iter()
            .next()
            .unwrap_or_default();
        if !locale.is_empty() && locale != b"en_US" {
            return unsupported("export emails in a user locale");
        }
    }
    // date_i18n( date_format, time() + 3 days ): an explicit timestamp is
    // taken as already offset, so it is formatted as UTC.
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let format = wprs_theme::date::date_format(ctx).map_err(|e| format!("{e:?}"))?;
    let when = chrono::DateTime::from_timestamp(now + 3 * 86_400, 0)
        .ok_or("expiration outside range")?
        .fixed_offset();
    let expiration = wprs_theme::date::format(ctx, &when, &format).map_err(|e| format!("{e:?}"))?;
    let link = export_file_url(ctx, request.id)?;
    let sanitize_url = |ctx: &mut Ctx, url: &[u8]| -> Result<Vec<u8>> {
        match wprs_formatting::url::sanitize_url(ctx, Value::String(url.to_vec()), Value::Null) {
            Ok(Value::String(url)) => Ok(url),
            Ok(_) => unsupported("non-string sanitize_url result"),
            Err(error) => Err(format!("sanitize_url: {error:?}")),
        }
    };
    let link = sanitize_url(ctx, link.as_bytes())?;
    let site_name = wp_specialchars_decode(&page::option_bytes(ctx, "blogname")?, Quotes::Both);
    let site_url = login::home_url(ctx, "")?;
    let site_url = sanitize_url(ctx, &site_url)?;
    let subject = [b"[".as_slice(), &site_name, b"] Personal Data Export"].concat();
    let mut content = b"Howdy,\n\nYour request for an export of personal data has been completed. You may\ndownload your personal data by clicking on the link below. For privacy\nand security, we will automatically delete the file on ###EXPIRATION###,\nso please download it before then.\n\n###LINK###\n\nRegards,\nAll at ###SITENAME###\n###SITEURL###".to_vec();
    for (needle, with) in [
        (b"###EXPIRATION###".as_slice(), expiration.as_bytes()),
        (b"###LINK###", &link),
        (b"###EMAIL###", &request.email),
        (b"###SITENAME###", &site_name),
        (b"###SITEURL###", &site_url),
    ] {
        content = str_replace(&content, needle, with);
    }
    let sent = wprs_mail::wp_mail(
        ctx,
        Value::String(request.email.clone()),
        Value::String(subject),
        Value::String(content),
        Value::String(Vec::new()),
        Value::Array(PhpArray::new()),
    )
    .map_err(|e| e.to_string())?;
    Ok(sent.to_bool())
}

fn str_replace(text: &[u8], needle: &[u8], with: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with(needle) {
            out.extend_from_slice(with);
            i += needle.len();
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    out
}

/// ajax-actions.php::wp_ajax_wp_privacy_export_personal_data().
pub(crate) fn ajax_export(ctx: &mut Ctx, post: &PhpArray, get: &PhpArray) -> Result<AjaxReply> {
    for hook in [
        "wp_privacy_personal_data_exporters",
        "wp_privacy_personal_data_export_page",
        "wp_privacy_personal_data_export_file",
        "check_ajax_referer",
        "update_post_metadata",
        "add_post_metadata",
        "delete_post_metadata",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let posted = |name: &str| {
        post.get(&Key::from_bytes(name.as_bytes().to_vec()))
            .cloned()
    };
    if !posted("id").is_some_and(|v| v.to_bool()) {
        return json_error("Missing request ID.");
    }
    let id = posted("id").map_or(0, |v| v.to_int());
    if id < 1 {
        return json_error("Invalid request ID.");
    }
    if !wprs_auth::capabilities::current_user_can(ctx, b"export_others_personal_data", &[])
        .map_err(|e| e.to_string())?
    {
        return json_error("Sorry, you are not allowed to perform this action.");
    }
    let request_field = |name: &str| {
        post.get(&Key::from_bytes(name.as_bytes().to_vec()))
            .or_else(|| get.get(&Key::from_bytes(name.as_bytes().to_vec())))
            .cloned()
    };
    let nonce = match ["security", "_ajax_nonce", "_wpnonce"]
        .iter()
        .find_map(|n| request_field(n))
    {
        Some(Value::String(n)) => n,
        Some(_) => return unsupported("array Ajax nonces"),
        None => Vec::new(),
    };
    if !super::media_ajax::verify_nonce(
        ctx,
        &nonce,
        &format!("wp-privacy-export-personal-data-{id}"),
    )? {
        return Ok(AjaxReply::Forbidden);
    }
    let rest = |e: wprs_rest::RestError| e.to_string();
    let Some(request) = wprs_rest::get_user_request(ctx, id)
        .map_err(rest)?
        .filter(|r| r.action_name == b"export_personal_data")
    else {
        return json_error("Invalid request type.");
    };
    if !wprs_formatting::email::is_email(ctx, &request.email).to_bool() {
        return json_error("A valid email address must be given.");
    }
    let Some(exporter) = posted("exporter") else {
        return json_error("Missing exporter index.");
    };
    let exporter = exporter.to_int();
    let Some(page_index) = posted("page") else {
        return json_error("Missing page index.");
    };
    let page_index = page_index.to_int();
    let send_as_email = matches!(posted("sendAsEmail"), Some(Value::String(v)) if v == b"true");
    // The three core exporters.
    if exporter < 1 {
        return json_error("Exporter index cannot be negative.");
    }
    if exporter > 3 {
        return json_error("Exporter index is out of range.");
    }
    if page_index < 1 {
        return json_error("Page index cannot be less than one.");
    }
    let email = request.email.clone();
    let (data, done) = match exporter {
        1 => user_exporter(ctx, &email)?,
        2 => comments_exporter(ctx, &email, page_index)?,
        _ => media_exporter(ctx, &email, page_index)?,
    };
    let mut response = Map::new();
    response.insert("data".into(), Json::Array(data.clone()));
    response.insert("done".into(), Json::Bool(done));
    // wp_privacy_process_personal_data_export_page().
    let to_value = |json: Json| Value::from_json(json);
    let mut export_data: Vec<Json> = Vec::new();
    if exporter == 1 && page_index == 1 {
        update_meta(ctx, id, "_export_data_raw", Value::Array(PhpArray::new()))?;
    } else if let Some(Value::Array(accumulated)) = post_meta(ctx, id, "_export_data_raw")?
        && !accumulated.is_empty()
    {
        let accumulated = value_json(&Value::Array(accumulated));
        export_data = accumulated.as_array().cloned().unwrap_or_default();
    }
    export_data.extend(data);
    update_meta(
        ctx,
        id,
        "_export_data_raw",
        to_value(Json::Array(export_data.clone())),
    )?;
    if exporter != 3 || !done {
        return Ok(AjaxReply::Json(
            json!({ "success": true, "data": response }),
        ));
    }
    let mut groups: Map<String, Json> = Map::new();
    for datum in &export_data {
        let group_id = datum["group_id"].as_str().unwrap_or_default().to_string();
        let group = groups.entry(group_id).or_insert_with(|| {
            json!({
                "group_label": datum["group_label"],
                "group_description": datum["group_description"].as_str().filter(|d| !d.is_empty()).unwrap_or(""),
                "items": {},
            })
        });
        let item_id = datum["item_id"].as_str().unwrap_or_default().to_string();
        let items = group["items"].as_object_mut().ok_or("export items")?;
        let old = items
            .get(&item_id)
            .and_then(Json::as_array)
            .cloned()
            .unwrap_or_default();
        // array_merge( $export_datum['data'], $old_item_data ).
        let mut merged = datum["data"].as_array().cloned().unwrap_or_default();
        merged.extend(old);
        items.insert(item_id, Json::Array(merged));
    }
    delete_meta(ctx, id, "_export_data_raw")?;
    update_meta(
        ctx,
        id,
        "_export_data_grouped",
        to_value(Json::Object(groups.clone())),
    )?;
    if let Err(message) = generate_export_file(ctx, id, &email, &groups)? {
        return json_error(&message);
    }
    delete_meta(ctx, id, "_export_data_grouped")?;
    if send_as_email {
        if !send_export_email(ctx, &request)? {
            return json_error("Unable to send personal data export email.");
        }
        wprs_rest::wp_privacy_completed_request(ctx, id).map_err(rest)?;
    } else {
        let url = export_file_url(ctx, id)?;
        response.insert("url".into(), Json::String(url));
    }
    Ok(AjaxReply::Json(
        json!({ "success": true, "data": response }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_file_name_blocks_traversal_absolute_and_symlinks() {
        let root =
            std::env::temp_dir().join(format!("wprs-privacy-export-test-{}", std::process::id()));
        let export_dir = root.join("wp-personal-data-exports");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&export_dir).expect("create export dir");

        let outside = root.join("outside.txt");
        std::fs::write(&outside, b"keep").expect("write outside");

        assert!(resolve_safe_export_path(&export_dir, "wp-personal-data-file-abc.zip").is_some());
        assert!(resolve_safe_export_path(&export_dir, "../outside.txt").is_none());
        assert!(resolve_safe_export_path(&export_dir, "/etc/passwd").is_none());
        assert!(resolve_safe_export_path(&export_dir, "sub/file.zip").is_none());
        assert!(resolve_safe_export_path(&export_dir, "a\\b.zip").is_none());
        assert!(resolve_safe_export_path(&export_dir, "bad\0.zip").is_none());
        assert!(resolve_safe_export_path(&export_dir, "..").is_none());
        assert!(resolve_safe_export_path(&export_dir, ".").is_none());
        assert!(resolve_safe_export_path(&export_dir, "").is_none());

        #[cfg(unix)]
        {
            let link = export_dir.join("evil-link.zip");
            std::os::unix::fs::symlink(&outside, &link).expect("symlink");
            assert!(
                resolve_safe_export_path(&export_dir, "evil-link.zip").is_none(),
                "symlink inside export dir must be rejected"
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }
}
