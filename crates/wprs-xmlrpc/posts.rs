//! XML-RPC post, page, and revision methods:
//! `get_custom_fields`, `set_custom_fields`, `_prepare_post`, `_prepare_media_item`,
//! `_prepare_page`, `_is_greater_than_one`, `_toggle_sticky`, `_insert_post`,
//! `add_enclosure_if_new`, `attach_uploads`, `wp_newPost`, `wp_editPost`,
//! `wp_deletePost` (`wp.deletePost` / `wp.deleteFile`), `wp_getPost`, `wp_getPosts`,
//! `wp_getPage`, `wp_getPages`, `wp_deletePage`, `wp_getPageList`,
//! `wp_getRevisions`, `wp_restoreRevision`.

use super::ixr_server::{
    CallOutcome, IxrError, convert_date, convert_date_gmt, is_wp_error, key, site_zone, text,
    wp_error_message,
};
use super::server::{WpXmlrpcServer, extract_credentials};
use super::terms;
use super::types;
use std::collections::HashMap;
use wprs_auth::capabilities::current_user_can;
use wprs_feeds::permalinks::get_permalink;
use wprs_feeds::rss2::comments_open;
use wprs_formatting::deep::wp_unslash;
use wprs_formatting::time::{iso8601_to_datetime, mysql2date};
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_http_client::ixr_classes::{date_get_iso, date_get_timestamp, htmlspecialchars};
use wprs_model::meta::{self, MetaType};
use wprs_model::post_api::get_extended;
use wprs_model::registry::object_taxonomies;
use wprs_model::taxonomy_api::TaxonomyRegistry;
use wprs_php::functions::wp_validate_boolean;
use wprs_php::functions_php::maybe_serialize;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::post_functions::{get_posts, wp_get_recent_posts};
use wprs_query::post_template::get_page_template_slug;
use wprs_query::taxonomy_functions::{Output, get_term_by, get_terms, wp_get_object_terms};
use wprs_query::term_writes::wp_insert_term;
use wprs_query::{QueryContext, Row};
use wprs_rest::post_api_writes::{stick_post, unstick_post};
use wprs_rest::post_meta::{add_post_meta_value, delete_post_meta_value, update_post_meta_value};
use wprs_rest::revisions_api::wp_restore_post_revision;
use wprs_rest::{set_post_format, wp_delete_post, wp_save_post_array};
use wprs_runtime::Ctx;
use wprs_theme::attachment::{
    image_downsize_info, wp_get_attachment_metadata, wp_get_attachment_url,
};
use wprs_theme::classic::post::get_post_thumbnail_id_for;
use wprs_theme::comment_tags::pings_open;
use wprs_theme::theme_info::current_theme_supports;

pub(super) fn row_field(row: &Row, col: &str) -> Vec<u8> {
    row.iter()
        .find(|(k, _)| k == col)
        .and_then(|(_, v)| v.clone())
        .unwrap_or_default()
}

pub(super) fn row_int(row: &Row, col: &str) -> i64 {
    Value::String(row_field(row, col)).to_int()
}

pub(super) fn php_empty_val(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) | Value::Int(0) => true,
        Value::Float(f) => *f == 0.0,
        Value::String(s) => s.is_empty() || s == b"0",
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

pub(super) fn php_empty_bytes(bytes: &[u8]) -> bool {
    bytes.is_empty() || bytes == b"0"
}

fn is_ixr_date(val: &Value) -> bool {
    matches!(val, Value::Object { class, .. } if class == "IXR_Date")
}

pub(super) fn php_trim_bytes(bytes: &[u8]) -> &[u8] {
    wprs_auth::pluggable::php_trim(bytes)
}

pub(super) fn rtrim_byte(bytes: &[u8], ch: u8) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == ch {
        end -= 1;
    }
    &bytes[..end]
}

pub(super) fn get_post_row(ctx: &mut Ctx, post_id: i64) -> Result<Option<Row>, String> {
    if post_id <= 0 {
        return Ok(None);
    }
    wprs_query::cache::get_post(ctx, post_id).map_err(|e| format!("{e:?}"))
}

pub(super) fn is_sticky_post(ctx: &mut Ctx, post_id: i64) -> Result<bool, String> {
    let sticky_posts = wprs_options::get(ctx, "sticky_posts", None).map_err(|e| e.to_string())?;
    let in_list = match sticky_posts {
        Value::Array(arr) => arr.iter().any(|(_, v)| v.to_int() == post_id),
        _ => false,
    };
    let filtered = apply_filters(
        ctx,
        "is_sticky",
        Value::Bool(in_list),
        &[Value::Int(post_id)],
    );
    Ok(filtered.to_bool())
}

pub(super) fn post_format_slug(ctx: &mut Ctx, post_id: i64) -> Result<Vec<u8>, String> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT t.slug FROM {prefix}terms t \
             INNER JOIN {prefix}term_taxonomy tt ON t.term_id = tt.term_id \
             INNER JOIN {prefix}term_relationships tr ON tt.term_taxonomy_id = tr.term_taxonomy_id \
             WHERE tr.object_id = {post_id} AND tt.taxonomy = 'post_format' \
             ORDER BY t.term_id ASC LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    if let Some(slug) = rows.into_iter().next()
        && let Some(stripped) = slug.strip_prefix(b"post-format-")
        && !stripped.is_empty()
    {
        return Ok(stripped.to_vec());
    }
    Ok(Vec::new())
}

pub(super) fn get_post_meta_values(
    ctx: &mut Ctx,
    post_id: i64,
    meta_key: &str,
) -> Result<Vec<Vec<u8>>, String> {
    let prefix = ctx.table_prefix();
    let esc = String::from_utf8_lossy(&wprs_db::esc_sql(meta_key.as_bytes())).into_owned();
    ctx.query_column(&format!(
        "SELECT meta_value FROM {prefix}postmeta WHERE post_id = {post_id} AND meta_key = '{esc}' ORDER BY meta_id ASC"
    ))
    .map_err(|e| e.to_string())
}

fn is_valid_post_status(status: &[u8]) -> bool {
    matches!(
        status,
        b"publish"
            | b"future"
            | b"draft"
            | b"pending"
            | b"private"
            | b"trash"
            | b"auto-draft"
            | b"inherit"
            | b"request-pending"
            | b"request-confirmed"
            | b"request-failed"
            | b"request-completed"
    )
}

fn revisions_enabled(ctx: &mut Ctx, post: &Row) -> Result<bool, String> {
    let post_type = row_field(post, "post_type");
    let pt_str = String::from_utf8_lossy(&post_type).into_owned();
    if ctx
        .hooks()
        .has("wp_revisions_to_keep", None, None)
        .to_bool()
        || ctx
            .hooks()
            .has(&format!("wp_{pt_str}_revisions_to_keep"), None, None)
            .to_bool()
    {
        return Err("wp_revisions_to_keep callbacks".into());
    }
    types::post_type_supports_feature(ctx, &pt_str, "revisions")
}

fn is_post_autosave(revision: &Row) -> bool {
    if row_field(revision, "post_type") != b"revision" {
        return false;
    }
    let parent = row_int(revision, "post_parent");
    let needle = format!("{parent}-autosave");
    let name = row_field(revision, "post_name");
    let name_str = String::from_utf8_lossy(&name);
    name_str.contains(&needle)
}

fn has_field(fields: &[Vec<u8>], name: &[u8]) -> bool {
    fields.iter().any(|f| f.as_slice() == name)
}

fn string_list(val: &Value) -> Vec<Vec<u8>> {
    match val {
        Value::Array(arr) => arr.iter().map(|(_, v)| v.to_string_bytes()).collect(),
        _ => Vec::new(),
    }
}

fn default_post_fields(ctx: &mut Ctx, method: &str) -> Vec<Vec<u8>> {
    let mut defaults = PhpArray::new();
    defaults.insert(Key::Int(0), text("post"));
    defaults.insert(Key::Int(1), text("terms"));
    defaults.insert(Key::Int(2), text("custom_fields"));
    let filtered = apply_filters(
        ctx,
        "xmlrpc_default_post_fields",
        Value::Array(defaults),
        &[text(method)],
    );
    string_list(&filtered)
}

fn default_revision_fields(ctx: &mut Ctx, method: &str) -> Vec<Vec<u8>> {
    let mut defaults = PhpArray::new();
    defaults.insert(Key::Int(0), text("post_date"));
    defaults.insert(Key::Int(1), text("post_date_gmt"));
    let filtered = apply_filters(
        ctx,
        "xmlrpc_default_revision_fields",
        Value::Array(defaults),
        &[text(method)],
    );
    string_list(&filtered)
}

/// `wp_xmlrpc_server::get_custom_fields( $post_id )`.
pub fn get_custom_fields(ctx: &mut Ctx, post_id: i64) -> Result<Value, String> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT meta_key, meta_value, meta_id, post_id FROM {prefix}postmeta \
             WHERE post_id = {post_id} ORDER BY meta_key, meta_id"
        ))
        .map_err(|e| e.to_string())?;
    let mut custom_fields = PhpArray::new();
    let mut idx = 0_i64;
    for row in rows {
        let meta_key = row_field(&row, "meta_key");
        let can = current_user_can(
            ctx,
            b"edit_post_meta",
            &[Value::Int(post_id), Value::String(meta_key.clone())],
        )
        .map_err(|e| format!("{e:?}"))?;
        if !can {
            continue;
        }
        let mut item = PhpArray::new();
        item.insert(key("id"), Value::String(row_field(&row, "meta_id")));
        item.insert(key("key"), Value::String(meta_key));
        item.insert(key("value"), Value::String(row_field(&row, "meta_value")));
        custom_fields.insert(Key::Int(idx), Value::Array(item));
        idx += 1;
    }
    Ok(Value::Array(custom_fields))
}

/// `wp_xmlrpc_server::set_custom_fields( $post_id, $fields )`.
pub fn set_custom_fields(ctx: &mut Ctx, post_id: i64, fields: &Value) -> Result<(), String> {
    let Value::Array(list) = fields else {
        return Ok(());
    };
    let prefix = ctx.table_prefix();
    for (_, entry) in list.iter() {
        let Value::Array(meta_arr) = entry else {
            continue;
        };
        if let Some(id_val) = meta_arr.get(&key("id"))
            && !matches!(id_val, Value::Null)
        {
            let mid = id_val.to_int();
            let rows = if mid > 0 {
                ctx.query_rows(&format!(
                    "SELECT meta_id, post_id, meta_key, meta_value FROM {prefix}postmeta WHERE meta_id = {mid} LIMIT 1"
                ))
                .map_err(|e| e.to_string())?
            } else {
                Vec::new()
            };
            let Some(pmeta) = rows.first() else {
                continue;
            };
            if row_int(pmeta, "post_id") != post_id {
                continue;
            }
            let existing_key = row_field(pmeta, "meta_key");
            if let Some(meta_key_val) = meta_arr.get(&key("key"))
                && !matches!(meta_key_val, Value::Null)
            {
                let unslashed_key = wp_unslash(meta_key_val.clone()).to_string_bytes();
                if unslashed_key != existing_key {
                    continue;
                }
                let raw_val = meta_arr.get(&key("value")).cloned().unwrap_or(Value::Null);
                let unslashed_val = wp_unslash(raw_val);
                if current_user_can(
                    ctx,
                    b"edit_post_meta",
                    &[Value::Int(post_id), Value::String(unslashed_key)],
                )
                .map_err(|e| format!("{e:?}"))?
                {
                    let stored = maybe_serialize(&unslashed_val).to_string_bytes();
                    let escaped = String::from_utf8_lossy(&wprs_db::esc_sql(&stored)).into_owned();
                    ctx.query_execute(&format!(
                        "UPDATE {prefix}postmeta SET meta_value = '{escaped}' WHERE meta_id = {mid}"
                    ))
                    .map_err(|e| e.to_string())?;
                    let _ = ctx.cache.delete(&Value::Int(post_id), b"post_meta");
                }
            } else if current_user_can(
                ctx,
                b"delete_post_meta",
                &[Value::Int(post_id), Value::String(existing_key)],
            )
            .map_err(|e| format!("{e:?}"))?
            {
                let _ =
                    meta::delete_by_mid(ctx, MetaType::Post, mid).map_err(|e| format!("{e:?}"))?;
                let _ = ctx.cache.delete(&Value::Int(post_id), b"post_meta");
            }
        } else {
            let key_raw = meta_arr.get(&key("key")).cloned().unwrap_or(Value::Null);
            let unslashed_key = wp_unslash(key_raw).to_string_bytes();
            if current_user_can(
                ctx,
                b"add_post_meta",
                &[Value::Int(post_id), Value::String(unslashed_key.clone())],
            )
            .map_err(|e| format!("{e:?}"))?
            {
                let raw_val = meta_arr.get(&key("value")).cloned().unwrap_or(Value::Null);
                let unslashed_val = wp_unslash(raw_val);
                let _ = add_post_meta_value(ctx, post_id, &unslashed_key, unslashed_val, false)
                    .map_err(|e| format!("{e:?}"))?;
            }
        }
    }
    Ok(())
}

/// `wp_xmlrpc_server::_prepare_media_item( $media_item, $thumbnail_size = 'thumbnail' )`.
pub fn prepare_media_item(
    ctx: &mut Ctx,
    media_item: Option<&Row>,
    thumbnail_size: &[u8],
) -> Result<Value, String> {
    let Some(media_item) = media_item else {
        // PHP calls _prepare_media_item( null, $thumbnail_size ) when a post's
        // _thumbnail_id meta points to a missing attachment.
        let empty_date = convert_date_gmt(ctx, b"", b"")?;
        let mut out = PhpArray::new();
        out.insert(key("attachment_id"), text(""));
        out.insert(key("date_created_gmt"), empty_date);
        out.insert(key("parent"), Value::Null);
        out.insert(key("link"), Value::Bool(false));
        out.insert(key("title"), Value::Null);
        out.insert(key("caption"), Value::Null);
        out.insert(key("description"), Value::Null);
        out.insert(key("metadata"), Value::Bool(false));
        out.insert(key("type"), Value::Null);
        out.insert(key("alt"), Value::Bool(false));
        out.insert(key("thumbnail"), Value::Bool(false));
        return Ok(apply_filters(
            ctx,
            "xmlrpc_prepare_media_item",
            Value::Array(out),
            &[Value::Null, Value::String(thumbnail_size.to_vec())],
        ));
    };
    let id = row_int(media_item, "ID");
    let post_date = row_field(media_item, "post_date");
    let post_date_gmt = row_field(media_item, "post_date_gmt");
    let date_created_gmt = convert_date_gmt(ctx, &post_date_gmt, &post_date)?;

    let link_val = match wp_get_attachment_url(ctx, id).map_err(|e| format!("{e:?}"))? {
        Some(url) => Value::String(url),
        None => Value::Bool(false),
    };
    let metadata_val = match wp_get_attachment_metadata(ctx, id).map_err(|e| format!("{e:?}"))? {
        Some(arr) => Value::Array(arr),
        None => Value::Bool(false),
    };
    let alt = get_post_meta_values(ctx, id, "_wp_attachment_image_alt")?
        .into_iter()
        .next()
        .unwrap_or_default();

    let thumbnail_val =
        match image_downsize_info(ctx, id, thumbnail_size).map_err(|e| format!("{e:?}"))? {
            Some((url, _, _, _)) => Value::String(url),
            None => link_val.clone(),
        };

    let mut out = PhpArray::new();
    out.insert(
        key("attachment_id"),
        Value::String(id.to_string().into_bytes()),
    );
    out.insert(key("date_created_gmt"), date_created_gmt);
    out.insert(
        key("parent"),
        Value::Int(row_int(media_item, "post_parent")),
    );
    out.insert(key("link"), link_val);
    out.insert(
        key("title"),
        Value::String(row_field(media_item, "post_title")),
    );
    out.insert(
        key("caption"),
        Value::String(row_field(media_item, "post_excerpt")),
    );
    out.insert(
        key("description"),
        Value::String(row_field(media_item, "post_content")),
    );
    out.insert(key("metadata"), metadata_val);
    out.insert(
        key("type"),
        Value::String(row_field(media_item, "post_mime_type")),
    );
    out.insert(key("alt"), Value::String(alt));
    out.insert(key("thumbnail"), thumbnail_val);
    let mut media_arr = PhpArray::new();
    for (k, v) in media_item {
        media_arr.insert(key(k), Value::String(v.clone().unwrap_or_default()));
    }
    Ok(apply_filters(
        ctx,
        "xmlrpc_prepare_media_item",
        Value::Array(out),
        &[
            Value::Object {
                class: "WP_Post".into(),
                properties: media_arr,
            },
            Value::String(thumbnail_size.to_vec()),
        ],
    ))
}

/// `wp_xmlrpc_server::_prepare_post( $post, $fields )`.
pub fn prepare_post(ctx: &mut Ctx, post: &Row, fields: &[Vec<u8>]) -> Result<Value, String> {
    let post_id = row_int(post, "ID");
    let post_type_bytes = row_field(post, "post_type");
    let post_type_str = String::from_utf8_lossy(&post_type_bytes).into_owned();
    let post_date = row_field(post, "post_date");
    let post_date_gmt = row_field(post, "post_date_gmt");
    let post_modified = row_field(post, "post_modified");
    let post_modified_gmt = row_field(post, "post_modified_gmt");
    let mut post_status = row_field(post, "post_status");
    if post_status == b"future" {
        post_status = b"publish".to_vec();
    }

    let link = get_permalink(ctx, post).map_err(|e| e.to_string())?;
    let sticky = post_type_bytes == b"post" && is_sticky_post(ctx, post_id)?;

    let mut post_thumbnail = Value::Array(PhpArray::new());
    let thumb_id = get_post_thumbnail_id_for(ctx, post_id).map_err(|e| format!("{e:?}"))?;
    if thumb_id != 0 {
        let thumb_post = get_post_row(ctx, thumb_id)?;
        let size = if current_theme_supports(ctx, "post-thumbnail").map_err(|e| format!("{e:?}"))? {
            b"post-thumbnail".as_slice()
        } else {
            b"thumbnail".as_slice()
        };
        post_thumbnail = prepare_media_item(ctx, thumb_post.as_ref(), size)?;
    }

    let mut post_format = post_format_slug(ctx, post_id)?;
    if php_empty_bytes(&post_format) {
        post_format = b"standard".to_vec();
    }

    let mut post_fields = PhpArray::new();
    post_fields.insert(
        key("post_title"),
        Value::String(row_field(post, "post_title")),
    );
    post_fields.insert(key("post_date"), convert_date(ctx, &post_date)?);
    post_fields.insert(
        key("post_date_gmt"),
        convert_date_gmt(ctx, &post_date_gmt, &post_date)?,
    );
    post_fields.insert(key("post_modified"), convert_date(ctx, &post_modified)?);
    post_fields.insert(
        key("post_modified_gmt"),
        convert_date_gmt(ctx, &post_modified_gmt, &post_modified)?,
    );
    post_fields.insert(key("post_status"), Value::String(post_status));
    post_fields.insert(key("post_type"), Value::String(post_type_bytes.clone()));
    post_fields.insert(
        key("post_name"),
        Value::String(row_field(post, "post_name")),
    );
    post_fields.insert(
        key("post_author"),
        Value::String(row_field(post, "post_author")),
    );
    post_fields.insert(
        key("post_password"),
        Value::String(row_field(post, "post_password")),
    );
    post_fields.insert(
        key("post_excerpt"),
        Value::String(row_field(post, "post_excerpt")),
    );
    post_fields.insert(
        key("post_content"),
        Value::String(row_field(post, "post_content")),
    );
    post_fields.insert(
        key("post_parent"),
        Value::String(row_int(post, "post_parent").to_string().into_bytes()),
    );
    post_fields.insert(
        key("post_mime_type"),
        Value::String(row_field(post, "post_mime_type")),
    );
    post_fields.insert(key("link"), Value::String(link));
    post_fields.insert(key("guid"), Value::String(row_field(post, "guid")));
    post_fields.insert(key("menu_order"), Value::Int(row_int(post, "menu_order")));
    post_fields.insert(
        key("comment_status"),
        Value::String(row_field(post, "comment_status")),
    );
    post_fields.insert(
        key("ping_status"),
        Value::String(row_field(post, "ping_status")),
    );
    post_fields.insert(key("sticky"), Value::Bool(sticky));
    post_fields.insert(key("post_thumbnail"), post_thumbnail);
    post_fields.insert(key("post_format"), Value::String(post_format));

    let mut out = PhpArray::new();
    out.insert(
        key("post_id"),
        Value::String(post_id.to_string().into_bytes()),
    );

    if has_field(fields, b"post") {
        for (k, v) in post_fields.iter() {
            out.insert(k.clone(), v.clone());
        }
    } else {
        for (k, v) in post_fields.iter() {
            let k_bytes = match k {
                Key::String(s) => s.as_slice(),
                Key::Int(_) => continue,
            };
            if has_field(fields, k_bytes) {
                out.insert(k.clone(), v.clone());
            }
        }
    }

    let all_tax = has_field(fields, b"taxonomies");
    if all_tax || has_field(fields, b"terms") {
        let mut tax_arr = PhpArray::new();
        for (i, t) in object_taxonomies(&post_type_str).into_iter().enumerate() {
            tax_arr.insert(Key::Int(i as i64), text(t));
        }
        let reg = TaxonomyRegistry::with_core_defaults();
        let terms_val = wp_get_object_terms(
            ctx,
            &reg,
            &Value::Int(post_id),
            &Value::Array(tax_arr),
            &Value::Array(PhpArray::new()),
        )
        .map_err(|e| format!("{e:?}"))?;
        let mut prepared_terms = PhpArray::new();
        if let Value::Array(list) = terms_val {
            for (i, (_, term)) in list.iter().enumerate() {
                prepared_terms.insert(Key::Int(i as i64), terms::prepare_term(ctx, term)?);
            }
        }
        out.insert(key("terms"), Value::Array(prepared_terms));
    }

    if has_field(fields, b"custom_fields") {
        out.insert(key("custom_fields"), get_custom_fields(ctx, post_id)?);
    }

    if has_field(fields, b"enclosure") {
        let mut enc_out = PhpArray::new();
        let enclosures = get_post_meta_values(ctx, post_id, "enclosure")?;
        if let Some(first) = enclosures.first() {
            let mut parts = first.split(|&b| b == b'\n');
            let url = parts.next().unwrap_or_default();
            let length = parts.next().unwrap_or_default();
            let mime = parts.next().unwrap_or_default();
            enc_out.insert(
                key("url"),
                Value::String(php_trim_bytes(&htmlspecialchars(url)).to_vec()),
            );
            enc_out.insert(
                key("length"),
                Value::Int(Value::String(php_trim_bytes(length).to_vec()).to_int()),
            );
            enc_out.insert(key("type"), Value::String(php_trim_bytes(mime).to_vec()));
        }
        out.insert(key("enclosure"), Value::Array(enc_out));
    }

    let mut post_arr = PhpArray::new();
    for (k, v) in post {
        post_arr.insert(key(k), Value::String(v.clone().unwrap_or_default()));
    }
    let mut fields_arr = PhpArray::new();
    for (i, f) in fields.iter().enumerate() {
        fields_arr.insert(Key::Int(i as i64), Value::String(f.clone()));
    }
    Ok(apply_filters(
        ctx,
        "xmlrpc_prepare_post",
        Value::Array(out),
        &[Value::Array(post_arr), Value::Array(fields_arr)],
    ))
}

/// `wp_xmlrpc_server::_prepare_page( $page )`.
pub fn prepare_page(ctx: &mut Ctx, page: &Row) -> Result<Value, String> {
    let page_id = row_int(page, "ID");
    let post_content = row_field(page, "post_content");
    let full_page = get_extended(&post_content);
    let main_text = full_page
        .get(&key("main"))
        .cloned()
        .unwrap_or_else(|| text(""));
    let extended_text = full_page
        .get(&key("extended"))
        .cloned()
        .unwrap_or_else(|| text(""));
    let link = get_permalink(ctx, page).map_err(|e| e.to_string())?;

    let post_parent = row_int(page, "post_parent");
    let parent_title = if post_parent != 0 {
        get_post_row(ctx, post_parent)?
            .map(|p| row_field(&p, "post_title"))
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let allow_comments = if comments_open(ctx, page).map_err(|e| e.to_string())? {
        1
    } else {
        0
    };
    let allow_pings = if pings_open(ctx, Some(page))
        .map_err(|e| format!("{e:?}"))?
        .to_bool()
    {
        1
    } else {
        0
    };

    let post_date = row_field(page, "post_date");
    let post_date_gmt = row_field(page, "post_date_gmt");
    let page_date = convert_date(ctx, &post_date)?;
    let page_date_gmt = convert_date_gmt(ctx, &post_date_gmt, &post_date)?;

    // 'page' is not in the 'category' taxonomy in stock WordPress.
    let categories = PhpArray::new();

    let author_id = row_int(page, "post_author");
    let prefix = ctx.table_prefix();
    let author_row = if author_id > 0 {
        ctx.query_rows(&format!(
            "SELECT ID, display_name FROM {prefix}users WHERE ID = {author_id} LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
    } else {
        None
    };
    let (author_display, author_id_str) = match author_row {
        Some(r) => (row_field(&r, "display_name"), row_field(&r, "ID")),
        None => (Vec::new(), Vec::new()),
    };

    let mut page_template = get_page_template_slug(ctx, &Value::Int(page_id), Some(page))
        .map_err(|e| format!("{e:?}"))?
        .to_string_bytes();
    if php_empty_bytes(&page_template) {
        page_template = b"default".to_vec();
    }

    let mut out = PhpArray::new();
    out.insert(key("dateCreated"), page_date);
    out.insert(key("userid"), Value::String(row_field(page, "post_author")));
    out.insert(key("page_id"), Value::Int(page_id));
    out.insert(
        key("page_status"),
        Value::String(row_field(page, "post_status")),
    );
    out.insert(key("description"), main_text);
    out.insert(key("title"), Value::String(row_field(page, "post_title")));
    out.insert(key("link"), Value::String(link.clone()));
    out.insert(key("permaLink"), Value::String(link));
    out.insert(key("categories"), Value::Array(categories));
    out.insert(
        key("excerpt"),
        Value::String(row_field(page, "post_excerpt")),
    );
    out.insert(key("text_more"), extended_text);
    out.insert(key("mt_allow_comments"), Value::Int(allow_comments));
    out.insert(key("mt_allow_pings"), Value::Int(allow_pings));
    out.insert(key("wp_slug"), Value::String(row_field(page, "post_name")));
    out.insert(
        key("wp_password"),
        Value::String(row_field(page, "post_password")),
    );
    out.insert(key("wp_author"), Value::String(author_display.clone()));
    out.insert(key("wp_page_parent_id"), Value::Int(post_parent));
    out.insert(key("wp_page_parent_title"), Value::String(parent_title));
    out.insert(
        key("wp_page_order"),
        Value::Int(row_int(page, "menu_order")),
    );
    out.insert(key("wp_author_id"), Value::String(author_id_str));
    out.insert(key("wp_author_display_name"), Value::String(author_display));
    out.insert(key("date_created_gmt"), page_date_gmt);
    out.insert(key("custom_fields"), get_custom_fields(ctx, page_id)?);
    out.insert(key("wp_page_template"), Value::String(page_template));

    let mut page_arr = PhpArray::new();
    for (k, v) in page {
        page_arr.insert(key(k), Value::String(v.clone().unwrap_or_default()));
    }
    Ok(apply_filters(
        ctx,
        "xmlrpc_prepare_page",
        Value::Array(out),
        &[Value::Object {
            class: "WP_Post".into(),
            properties: page_arr,
        }],
    ))
}

/// `wp_xmlrpc_server::_is_greater_than_one( $count )`.
pub fn is_greater_than_one(count: usize) -> bool {
    count > 1
}

/// `wp_xmlrpc_server::add_enclosure_if_new( $post_id, $enclosure )`.
pub fn add_enclosure_if_new(ctx: &mut Ctx, post_id: i64, enclosure: &Value) -> Result<(), String> {
    let Value::Array(enc) = enclosure else {
        return Ok(());
    };
    let (Some(url_v), Some(len_v), Some(type_v)) = (
        enc.get(&key("url")),
        enc.get(&key("length")),
        enc.get(&key("type")),
    ) else {
        return Ok(());
    };
    if matches!(url_v, Value::Null) || matches!(len_v, Value::Null) || matches!(type_v, Value::Null)
    {
        return Ok(());
    }
    let mut encstring = Vec::new();
    encstring.extend_from_slice(&wp_unslash(url_v.clone()).to_string_bytes());
    encstring.push(b'\n');
    encstring.extend_from_slice(&wp_unslash(len_v.clone()).to_string_bytes());
    encstring.push(b'\n');
    encstring.extend_from_slice(&wp_unslash(type_v.clone()).to_string_bytes());
    encstring.push(b'\n');

    let target_trimmed = rtrim_byte(&encstring, b'\n');
    let existing = get_post_meta_values(ctx, post_id, "enclosure")?;
    let found = existing
        .iter()
        .any(|e| rtrim_byte(e, b'\n') == target_trimmed);
    if !found {
        let _ = add_post_meta_value(ctx, post_id, b"enclosure", Value::String(encstring), false)
            .map_err(|e| format!("{e:?}"))?;
    }
    Ok(())
}

/// `wp_xmlrpc_server::attach_uploads( $post_id, $post_content )`.
pub fn attach_uploads(ctx: &mut Ctx, post_id: i64, post_content: &[u8]) -> Result<(), String> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT ID, guid FROM {prefix}posts WHERE post_parent = '0' AND post_type = 'attachment'"
        ))
        .map_err(|e| e.to_string())?;
    let content_str = String::from_utf8_lossy(post_content);
    for row in rows {
        let guid = row_field(&row, "guid");
        if php_empty_bytes(&guid) {
            continue;
        }
        let guid_str = String::from_utf8_lossy(&guid);
        if content_str.contains(guid_str.as_ref()) {
            let file_id = row_int(&row, "ID");
            ctx.query_execute(&format!(
                "UPDATE {prefix}posts SET post_parent = {post_id} WHERE ID = {file_id}"
            ))
            .map_err(|e| e.to_string())?;
            wprs_query::cache::clean_post_cache(ctx, &[file_id]);
        }
    }
    Ok(())
}

/// `wp_xmlrpc_server::_toggle_sticky( $post_data, $update = false )`.
pub(super) fn toggle_sticky(
    ctx: &mut Ctx,
    post_type_obj: &wprs_rest::PostTypeObject,
    post_id: i64,
    post_status: &[u8],
    post_password: &[u8],
    sticky_val: Option<&Value>,
    update: bool,
) -> Result<Option<IxrError>, String> {
    if post_status == b"private" || !php_empty_bytes(post_password) {
        if sticky_val.is_some_and(|v| !php_empty_val(v)) {
            return Ok(Some(IxrError::new(
                401,
                "Sorry, you cannot stick a private post.",
            )));
        }
        if update {
            unstick_post(ctx, post_id).map_err(|e| format!("{e:?}"))?;
        }
    } else if let Some(sv) = sticky_val
        && !matches!(sv, Value::Null)
    {
        let edit_others = types::post_type_cap_bytes(post_type_obj, "edit_others_posts");
        if !current_user_can(ctx, &edit_others, &[]).map_err(|e| format!("{e:?}"))? {
            return Ok(Some(IxrError::new(
                401,
                "Sorry, you are not allowed to make posts sticky.",
            )));
        }
        let sticky = wp_validate_boolean(sv);
        if sticky {
            stick_post(ctx, post_id).map_err(|e| format!("{e:?}"))?;
        } else {
            unstick_post(ctx, post_id).map_err(|e| format!("{e:?}"))?;
        }
    }
    Ok(None)
}

/// `wp_xmlrpc_server::_insert_post( $user, $content_struct )`.
fn insert_post(ctx: &mut Ctx, user_id: u64, content_struct: &PhpArray) -> CallOutcome {
    let default_entries: [(&str, Value); 21] = [
        ("post_status", text("draft")),
        ("post_type", text("post")),
        ("post_author", Value::Int(0)),
        ("post_password", text("")),
        ("post_excerpt", text("")),
        ("post_content", text("")),
        ("post_title", text("")),
        ("post_date", text("")),
        ("post_date_gmt", text("")),
        ("post_format", Value::Null),
        ("post_name", Value::Null),
        ("post_thumbnail", Value::Null),
        ("post_parent", Value::Int(0)),
        ("ping_status", text("")),
        ("comment_status", text("")),
        ("custom_fields", Value::Null),
        ("terms_names", Value::Null),
        ("terms", Value::Null),
        ("sticky", Value::Null),
        ("enclosure", Value::Null),
        ("ID", Value::Null),
    ];

    let mut post_data = PhpArray::new();
    for (k, default_val) in default_entries {
        let val = content_struct.get(&key(k)).cloned().unwrap_or(default_val);
        post_data.insert(key(k), val);
    }

    let post_type_raw = post_data
        .get(&key("post_type"))
        .map(Value::to_string_bytes)
        .unwrap_or_else(|| b"post".to_vec());
    let post_type_name = String::from_utf8_lossy(&post_type_raw).into_owned();

    let post_type_obj = match wprs_rest::post_type_object(ctx, &post_type_name) {
        Ok(Some(obj)) => obj,
        Ok(None) => return CallOutcome::Fault(IxrError::new(403, "Invalid post type.")),
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let is_internal_only = types::post_type_is_internal_only(&post_type_name, &post_type_obj);
    let allowed = apply_filters(
        ctx,
        "xmlrpc_allow_post_type_writes",
        Value::Bool(!is_internal_only),
        &[],
    )
    .to_bool();
    if !allowed {
        return CallOutcome::Fault(IxrError::new(
            403,
            "Sorry, this post type is not supported over XML-RPC.",
        ));
    }

    let existing_id = post_data
        .get(&key("ID"))
        .filter(|v| !php_empty_val(v))
        .map(Value::to_int);
    let update = existing_id.is_some();

    if let Some(pid) = existing_id {
        let existing_post = match get_post_row(ctx, pid) {
            Ok(Some(p)) => p,
            Ok(None) => return CallOutcome::Fault(IxrError::new(401, "Invalid post ID.")),
            Err(e) => return CallOutcome::Unsupported(e),
        };
        match current_user_can(ctx, b"edit_post", &[Value::Int(pid)]) {
            Ok(true) => {}
            Ok(false) => {
                return CallOutcome::Fault(IxrError::new(
                    401,
                    "Sorry, you are not allowed to edit this post.",
                ));
            }
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        }
        if row_field(&existing_post, "post_type") != post_type_raw {
            return CallOutcome::Fault(IxrError::new(401, "The post type may not be changed."));
        }
    } else {
        let create_cap = types::post_type_cap_bytes(&post_type_obj, "create_posts");
        let edit_cap = types::post_type_cap_bytes(&post_type_obj, "edit_posts");
        let can_create = match current_user_can(ctx, &create_cap, &[]) {
            Ok(v) => v,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        };
        let can_edit = match current_user_can(ctx, &edit_cap, &[]) {
            Ok(v) => v,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        };
        if !can_create || !can_edit {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to post on this site.",
            ));
        }
    }

    let publish_cap = types::post_type_cap_bytes(&post_type_obj, "publish_posts");
    let mut post_status = post_data
        .get(&key("post_status"))
        .map(Value::to_string_bytes)
        .unwrap_or_else(|| b"draft".to_vec());
    match post_status.as_slice() {
        b"draft" | b"pending" => {}
        b"private" => match current_user_can(ctx, &publish_cap, &[]) {
            Ok(true) => {}
            Ok(false) => {
                return CallOutcome::Fault(IxrError::new(
                    401,
                    "Sorry, you are not allowed to create private posts in this post type.",
                ));
            }
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        },
        b"publish" | b"future" => match current_user_can(ctx, &publish_cap, &[]) {
            Ok(true) => {}
            Ok(false) => {
                return CallOutcome::Fault(IxrError::new(
                    401,
                    "Sorry, you are not allowed to publish posts in this post type.",
                ));
            }
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        },
        _ => {
            if !is_valid_post_status(&post_status) {
                post_status = b"draft".to_vec();
            }
        }
    }
    post_data.insert(key("post_status"), Value::String(post_status.clone()));

    let post_password = post_data
        .get(&key("post_password"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    if !php_empty_bytes(&post_password) {
        match current_user_can(ctx, &publish_cap, &[]) {
            Ok(true) => {}
            Ok(false) => {
                return CallOutcome::Fault(IxrError::new(
                    401,
                    "Sorry, you are not allowed to create password protected posts in this post type.",
                ));
            }
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        }
    }

    let mut post_author = post_data
        .get(&key("post_author"))
        .map(|v| v.to_int().unsigned_abs())
        .unwrap_or(0);
    if post_author != 0 && post_author != user_id {
        let edit_others = types::post_type_cap_bytes(&post_type_obj, "edit_others_posts");
        match current_user_can(ctx, &edit_others, &[]) {
            Ok(true) => {}
            Ok(false) => {
                return CallOutcome::Fault(IxrError::new(
                    401,
                    "Sorry, you are not allowed to create posts as this user.",
                ));
            }
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        }
        let prefix = ctx.table_prefix();
        let author_exists = match ctx.query_column(&format!(
            "SELECT ID FROM {prefix}users WHERE ID = {post_author} LIMIT 1"
        )) {
            Ok(rows) => !rows.is_empty(),
            Err(e) => return CallOutcome::Unsupported(e.to_string()),
        };
        if !author_exists {
            return CallOutcome::Fault(IxrError::new(404, "Invalid author ID."));
        }
    } else {
        post_author = user_id;
    }
    post_data.insert(key("post_author"), Value::Int(post_author as i64));

    let comment_status = post_data
        .get(&key("comment_status"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    if comment_status != b"open" && comment_status != b"closed" {
        post_data.remove(&key("comment_status"));
    }
    let ping_status = post_data
        .get(&key("ping_status"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    if ping_status != b"open" && ping_status != b"closed" {
        post_data.remove(&key("ping_status"));
    }

    // Timestamp voodoo.
    let date_created = if let Some(gmt_val) = post_data.get(&key("post_date_gmt"))
        && !php_empty_val(gmt_val)
    {
        let iso = date_get_iso(gmt_val);
        let mut s = rtrim_byte(&iso, b'Z').to_vec();
        s.push(b'Z');
        Some(s)
    } else if let Some(local_val) = post_data.get(&key("post_date"))
        && !php_empty_val(local_val)
    {
        Some(date_get_iso(local_val))
    } else {
        None
    };

    post_data.insert(key("edit_date"), Value::Bool(false));
    if let Some(dc) = date_created
        && !php_empty_bytes(&dc)
    {
        let zone = match site_zone(ctx) {
            Ok(z) => z,
            Err(e) => return CallOutcome::Unsupported(e),
        };
        let local_dt = iso8601_to_datetime(&dc, b"user", zone);
        let gmt_dt = iso8601_to_datetime(&dc, b"gmt", zone);
        post_data.insert(key("post_date"), local_dt);
        post_data.insert(key("post_date_gmt"), gmt_dt);
        post_data.insert(key("edit_date"), Value::Bool(true));
    }

    // get_default_post_to_edit( $post_type, true ) when creating a new post.
    let post_id = match existing_id {
        Some(id) => id,
        None => {
            match wprs_runtime::admin::dashboard::insert_auto_draft(ctx, user_id, &post_type_name) {
                Ok(id) => {
                    post_data.insert(key("ID"), Value::Int(id));
                    id
                }
                Err(e) => return CallOutcome::Unsupported(e),
            }
        }
    };

    if post_type_name == "post" {
        let sticky_val = post_data.get(&key("sticky")).cloned();
        match toggle_sticky(
            ctx,
            &post_type_obj,
            post_id,
            &post_status,
            &post_password,
            sticky_val.as_ref(),
            update,
        ) {
            Ok(Some(err)) => return CallOutcome::Fault(err),
            Ok(None) => {}
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }

    if let Some(thumb_val) = post_data.get(&key("post_thumbnail")).cloned()
        && !matches!(thumb_val, Value::Null)
    {
        if !thumb_val.to_bool() {
            if let Err(e) = delete_post_meta_value(ctx, post_id, b"_thumbnail_id", None) {
                return CallOutcome::Unsupported(format!("{e:?}"));
            }
        } else {
            let thumb_id = thumb_val.to_int().saturating_abs();
            match get_post_row(ctx, thumb_id) {
                Ok(Some(_)) => {}
                Ok(None) => {
                    return CallOutcome::Fault(IxrError::new(404, "Invalid attachment ID."));
                }
                Err(e) => return CallOutcome::Unsupported(e),
            }
            if let Err(e) =
                update_post_meta_value(ctx, post_id, b"_thumbnail_id", Value::Int(thumb_id))
            {
                return CallOutcome::Unsupported(format!("{e:?}"));
            }
        }
    }

    if let Some(cf) = post_data.get(&key("custom_fields")).cloned()
        && !matches!(cf, Value::Null)
        && let Err(e) = set_custom_fields(ctx, post_id, &cf)
    {
        return CallOutcome::Unsupported(e);
    }

    let has_terms = post_data
        .get(&key("terms"))
        .is_some_and(|v| !matches!(v, Value::Null));
    let has_terms_names = post_data
        .get(&key("terms_names"))
        .is_some_and(|v| !matches!(v, Value::Null));

    if has_terms || has_terms_names {
        let supported_taxes = object_taxonomies(&post_type_name);
        let reg = TaxonomyRegistry::with_core_defaults();
        let mut terms_map: HashMap<String, Vec<i64>> = HashMap::new();
        let mut tax_order: Vec<String> = Vec::new();

        if let Some(Value::Array(terms_by_tax)) = post_data.get(&key("terms")).cloned() {
            for (tax_key, term_ids_val) in terms_by_tax.iter() {
                let tax_bytes = match tax_key {
                    Key::String(s) => s.clone(),
                    Key::Int(i) => i.to_string().into_bytes(),
                };
                let tax_name = String::from_utf8_lossy(&tax_bytes).into_owned();
                if !supported_taxes.contains(&tax_name.as_str()) {
                    return CallOutcome::Fault(IxrError::new(
                        401,
                        "Sorry, one of the given taxonomies is not supported by the post type.",
                    ));
                }
                let assign_cap = match tax_cap_bytes(ctx, &tax_name, "assign_terms") {
                    Ok(c) => c,
                    Err(e) => return CallOutcome::Unsupported(e),
                };
                match current_user_can(ctx, &assign_cap, &[]) {
                    Ok(true) => {}
                    Ok(false) => {
                        return CallOutcome::Fault(IxrError::new(
                            401,
                            "Sorry, you are not allowed to assign a term to one of the given taxonomies.",
                        ));
                    }
                    Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
                }
                if !terms_map.contains_key(&tax_name) {
                    tax_order.push(tax_name.clone());
                }
                let entry = terms_map.entry(tax_name.clone()).or_default();
                if let Value::Array(id_list) = term_ids_val {
                    for (_, tid_val) in id_list.iter() {
                        let tid = tid_val.to_int();
                        match get_term_by(
                            ctx,
                            &reg,
                            b"id",
                            &Value::Int(tid),
                            &tax_bytes,
                            Output::Object,
                            b"raw",
                        ) {
                            Ok(Value::Bool(false)) | Ok(Value::Null) => {
                                return CallOutcome::Fault(IxrError::new(403, "Invalid term ID."));
                            }
                            Ok(_) => entry.push(tid),
                            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
                        }
                    }
                }
            }
        }

        if let Some(Value::Array(names_by_tax)) = post_data.get(&key("terms_names")).cloned() {
            for (tax_key, names_val) in names_by_tax.iter() {
                let tax_bytes = match tax_key {
                    Key::String(s) => s.clone(),
                    Key::Int(i) => i.to_string().into_bytes(),
                };
                let tax_name = String::from_utf8_lossy(&tax_bytes).into_owned();
                if !supported_taxes.contains(&tax_name.as_str()) {
                    return CallOutcome::Fault(IxrError::new(
                        401,
                        "Sorry, one of the given taxonomies is not supported by the post type.",
                    ));
                }
                let assign_cap = match tax_cap_bytes(ctx, &tax_name, "assign_terms") {
                    Ok(c) => c,
                    Err(e) => return CallOutcome::Unsupported(e),
                };
                match current_user_can(ctx, &assign_cap, &[]) {
                    Ok(true) => {}
                    Ok(false) => {
                        return CallOutcome::Fault(IxrError::new(
                            401,
                            "Sorry, you are not allowed to assign a term to one of the given taxonomies.",
                        ));
                    }
                    Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
                }

                let mut ambiguous_terms: Vec<Vec<u8>> = Vec::new();
                if reg.get(&tax_bytes).is_some_and(|t| t.hierarchical) {
                    let mut q = PhpArray::new();
                    q.insert(key("taxonomy"), Value::String(tax_bytes.clone()));
                    q.insert(key("fields"), text("names"));
                    q.insert(key("hide_empty"), Value::Bool(false));
                    let all_names =
                        match get_terms(ctx, &reg, &Value::Array(q), &Value::String(Vec::new())) {
                            Ok(v) => v,
                            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
                        };
                    let mut counts: HashMap<Vec<u8>, usize> = HashMap::new();
                    if let Value::Array(arr) = all_names {
                        for (_, v) in arr.iter() {
                            *counts.entry(v.to_string_bytes()).or_insert(0) += 1;
                        }
                    }
                    for (name, count) in counts {
                        if is_greater_than_one(count) {
                            ambiguous_terms.push(name);
                        }
                    }
                }

                if !terms_map.contains_key(&tax_name) {
                    tax_order.push(tax_name.clone());
                }
                let entry = terms_map.entry(tax_name.clone()).or_default();
                if let Value::Array(name_list) = names_val {
                    for (_, tname_val) in name_list.iter() {
                        let tname_bytes = tname_val.to_string_bytes();
                        if ambiguous_terms.contains(&tname_bytes) {
                            return CallOutcome::Fault(IxrError::new(
                                401,
                                "Ambiguous term name used in a hierarchical taxonomy. Please use term ID instead.",
                            ));
                        }
                        match get_term_by(
                            ctx,
                            &reg,
                            b"name",
                            tname_val,
                            &tax_bytes,
                            Output::Object,
                            b"raw",
                        ) {
                            Ok(Value::Bool(false)) | Ok(Value::Null) => {
                                let edit_terms_cap =
                                    match tax_cap_bytes(ctx, &tax_name, "edit_terms") {
                                        Ok(c) => c,
                                        Err(e) => return CallOutcome::Unsupported(e),
                                    };
                                match current_user_can(ctx, &edit_terms_cap, &[]) {
                                    Ok(true) => {}
                                    Ok(false) => {
                                        return CallOutcome::Fault(IxrError::new(
                                            401,
                                            "Sorry, you are not allowed to add a term to one of the given taxonomies.",
                                        ));
                                    }
                                    Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
                                }
                                let created = match wp_insert_term(
                                    ctx,
                                    &reg,
                                    tname_val,
                                    &tax_bytes,
                                    &Value::Array(PhpArray::new()),
                                ) {
                                    Ok(v) => v,
                                    Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
                                };
                                if is_wp_error(&created) {
                                    return CallOutcome::Fault(IxrError::new(
                                        500,
                                        wp_error_message(&created),
                                    ));
                                }
                                if let Value::Array(info) = created
                                    && let Some(tid) = info.get(&key("term_id"))
                                {
                                    entry.push(tid.to_int());
                                }
                            }
                            Ok(term_obj) => {
                                let tid = match &term_obj {
                                    Value::Object { properties, .. } | Value::Array(properties) => {
                                        properties.get(&key("term_id")).map_or(0, Value::to_int)
                                    }
                                    _ => 0,
                                };
                                entry.push(tid);
                            }
                            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
                        }
                    }
                }
            }
        }

        let mut tax_input = PhpArray::new();
        for tax_name in tax_order {
            if let Some(ids) = terms_map.remove(&tax_name) {
                let mut id_arr = PhpArray::new();
                for (i, id) in ids.into_iter().enumerate() {
                    id_arr.insert(Key::Int(i as i64), Value::Int(id));
                }
                tax_input.insert(key(&tax_name), Value::Array(id_arr));
            }
        }
        post_data.insert(key("tax_input"), Value::Array(tax_input));
        post_data.remove(&key("terms"));
        post_data.remove(&key("terms_names"));
    }

    if let Some(format_val) = post_data.get(&key("post_format")).cloned()
        && !matches!(format_val, Value::Null)
    {
        let fmt = wp_unslash(format_val).to_string_bytes();
        if let Err(e) = set_post_format(ctx, post_id, &fmt) {
            return CallOutcome::Unsupported(format!("{e:?}"));
        }
        post_data.remove(&key("post_format"));
    }

    if let Some(enc) = post_data.get(&key("enclosure")).cloned()
        && !matches!(enc, Value::Null)
        && let Err(e) = add_enclosure_if_new(ctx, post_id, &enc)
    {
        return CallOutcome::Unsupported(e);
    }

    let post_content_slashed = post_data
        .get(&key("post_content"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    if let Err(e) = attach_uploads(ctx, post_id, &post_content_slashed) {
        return CallOutcome::Unsupported(e);
    }

    let filtered_post_data = apply_filters(
        ctx,
        "xmlrpc_wp_insert_post_data",
        Value::Array(post_data),
        &[Value::Array(content_struct.clone())],
    );
    let post_data = match filtered_post_data {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };

    // Build the unslashed $postarr for wprs_rest::wp_save_post_array.
    // Note: when `!update`, PHP calls `wp_insert_post($post_data, true)` WITH
    // `$post_data['ID'] = $auto_draft_id`, so PHP's wp_insert_post sees `$update = true`
    // and does NOT merge the auto-draft's comment_status/ping_status:
    // omitted comment_status -> 'closed'; omitted ping_status -> get_default_comment_status(post_type, 'pingback').
    let mut save_arr = PhpArray::new();
    for (k, v) in post_data.iter() {
        if matches!(v, Value::Null) {
            continue;
        }
        let k_bytes = match k {
            Key::String(s) => s.as_slice(),
            Key::Int(_) => continue,
        };
        if matches!(
            k_bytes,
            b"post_thumbnail" | b"custom_fields" | b"sticky" | b"enclosure"
        ) {
            continue;
        }
        let val = if matches!(k_bytes, b"tax_input" | b"edit_date") {
            v.clone()
        } else {
            wp_unslash(v.clone())
        };
        save_arr.insert(k.clone(), val);
    }

    if !update {
        if save_arr.get(&key("comment_status")).is_none() {
            save_arr.insert(key("comment_status"), text("closed"));
        }
        if save_arr.get(&key("ping_status")).is_none() {
            let default_ping = if post_type_name == "post" {
                match wprs_options::get(ctx, "default_ping_status", None) {
                    Ok(v) => v.to_string_bytes(),
                    Err(e) => return CallOutcome::Unsupported(e.to_string()),
                }
            } else {
                b"closed".to_vec()
            };
            save_arr.insert(key("ping_status"), Value::String(default_ping));
        }
    }

    match wp_save_post_array(ctx, &save_arr, false) {
        Ok(Ok(saved_id)) => {
            if saved_id <= 0 {
                if update {
                    CallOutcome::Fault(IxrError::new(401, "Sorry, the post could not be updated."))
                } else {
                    CallOutcome::Fault(IxrError::new(401, "Sorry, the post could not be created."))
                }
            } else {
                if save_arr
                    .get(&key("post_status"))
                    .is_some_and(|v| v.to_string_bytes() == b"publish")
                {
                    do_action(ctx, "xmlrpc_publish_post", &[Value::Int(saved_id)]);
                }
                CallOutcome::Value(Value::String(saved_id.to_string().into_bytes()))
            }
        }
        Ok(Err(msg)) => CallOutcome::Fault(IxrError::new(500, msg)),
        Err(e) => CallOutcome::Unsupported(format!("{e:?}")),
    }
}

/// Exposes `insert_post` for differential hook verification (`wprs_xmlrpc_hooks`).
pub fn insert_post_for_test(ctx: &mut Ctx, user_id: u64, content_struct: &PhpArray) -> CallOutcome {
    insert_post(ctx, user_id, content_struct)
}

fn tax_cap_bytes(ctx: &mut Ctx, tax_name: &str, cap: &str) -> Result<Vec<u8>, String> {
    let Some(obj) = wprs_rest::taxonomy_object(ctx, tax_name).map_err(|e| format!("{e:?}"))? else {
        return Ok(Vec::new());
    };
    Ok(match &obj.cap {
        Value::Object { properties, .. } | Value::Array(properties) => properties
            .get(&key(cap))
            .map(Value::to_string_bytes)
            .unwrap_or_default(),
        _ => Vec::new(),
    })
}

/// `wp_xmlrpc_server::wp_newPost( $args )`.
pub fn wp_new_post(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 4) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let user_id = match server.login(ctx, &username, &password) {
        Ok(uid) => uid,
        Err(fail) => return fail.into_outcome(),
    };

    let mut content_struct = match &args {
        Value::Array(arr) => match arr.get(&Key::Int(3)) {
            Some(Value::Array(m)) => m.clone(),
            _ => PhpArray::new(),
        },
        _ => PhpArray::new(),
    };

    if let Some(pd) = content_struct.get(&key("post_date")).cloned()
        && !matches!(pd, Value::Null)
        && !is_ixr_date(&pd)
    {
        match convert_date(ctx, &pd.to_string_bytes()) {
            Ok(d) => {
                content_struct.insert(key("post_date"), d);
            }
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }

    if let Some(pdg) = content_struct.get(&key("post_date_gmt")).cloned()
        && !matches!(pdg, Value::Null)
        && !is_ixr_date(&pdg)
    {
        let raw = pdg.to_string_bytes();
        let has_local = content_struct
            .get(&key("post_date"))
            .is_some_and(|v| !matches!(v, Value::Null));
        if raw == b"0000-00-00 00:00:00" || has_local {
            content_struct.remove(&key("post_date_gmt"));
        } else {
            match convert_date(ctx, &raw) {
                Ok(d) => {
                    content_struct.insert(key("post_date_gmt"), d);
                }
                Err(e) => return CallOutcome::Unsupported(e),
            }
        }
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.newPost"), args.clone()]);

    content_struct.remove(&key("ID"));
    insert_post(ctx, user_id, &content_struct)
}

/// `wp_xmlrpc_server::wp_editPost( $args )`.
pub fn wp_edit_post(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 5) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (post_id, content_struct) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(3)).map_or(0, Value::to_int),
            match arr.get(&Key::Int(4)) {
                Some(Value::Array(m)) => m.clone(),
                _ => PhpArray::new(),
            },
        ),
        _ => (0, PhpArray::new()),
    };

    let user_id = match server.login(ctx, &username, &password) {
        Ok(uid) => uid,
        Err(fail) => return fail.into_outcome(),
    };

    do_action(ctx, "xmlrpc_call", &[text("wp.editPost"), args.clone()]);

    let post_row = match get_post_row(ctx, post_id) {
        Ok(Some(p)) => p,
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    if let Some(inms) = content_struct.get(&key("if_not_modified_since"))
        && !matches!(inms, Value::Null)
    {
        let zone = match site_zone(ctx) {
            Ok(z) => z,
            Err(e) => return CallOutcome::Unsupported(e),
        };
        let mod_gmt = row_field(&post_row, "post_modified_gmt");
        let mod_ts = mysql2date(ctx, b"U", &mod_gmt, false, zone).to_int();
        let req_ts = match date_get_timestamp(inms) {
            Ok(v) => v.to_int(),
            Err(e) => return CallOutcome::Unsupported(format!("{}: {}", e.class, e.message)),
        };
        if mod_ts > req_ts {
            return CallOutcome::Fault(IxrError::new(
                409,
                "There is a revision of this post that is more recent.",
            ));
        }
    }

    // Build $post array (ARRAY_A) with date conversions matching PHP lines 1809-1833.
    let mut post_arr = PhpArray::new();
    for (col, val) in &post_row {
        let v = match (col.as_str(), val) {
            ("ID" | "post_parent" | "menu_order", Some(b)) => {
                Value::Int(Value::String(b.clone()).to_int())
            }
            (_, Some(b)) => Value::String(b.clone()),
            (_, None) => Value::Null,
        };
        post_arr.insert(key(col), v);
    }

    let post_date_raw = row_field(&post_row, "post_date");
    let post_date_gmt_raw = row_field(&post_row, "post_date_gmt");
    let client_has_post_date = content_struct
        .get(&key("post_date"))
        .is_some_and(|v| !matches!(v, Value::Null));

    if client_has_post_date {
        match convert_date(ctx, &post_date_raw) {
            Ok(d) => {
                post_arr.insert(key("post_date"), d);
            }
            Err(e) => return CallOutcome::Unsupported(e),
        }
    } else {
        post_arr.remove(&key("post_date"));
    }

    if post_date_gmt_raw == b"0000-00-00 00:00:00" || client_has_post_date {
        post_arr.remove(&key("post_date_gmt"));
    } else {
        match convert_date(ctx, &post_date_gmt_raw) {
            Ok(d) => {
                post_arr.insert(key("post_date_gmt"), d);
            }
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }

    let mut escaped_post = Value::Array(post_arr);
    WpXmlrpcServer::escape(&mut escaped_post);
    let mut merged = match escaped_post {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };
    for (k, v) in content_struct.iter() {
        merged.insert(k.clone(), v.clone());
    }

    match insert_post(ctx, user_id, &merged) {
        CallOutcome::Value(_) => CallOutcome::Value(Value::Bool(true)),
        other => other,
    }
}

/// `wp_xmlrpc_server::wp_deletePost( $args )` (also `wp.deleteFile`).
pub fn wp_delete_post_method(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 4) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let post_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(3)).map_or(0, Value::to_int),
        _ => 0,
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.deletePost"), args.clone()]);

    match get_post_row(ctx, post_id) {
        Ok(Some(_)) => {}
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    }

    match current_user_can(ctx, b"delete_post", &[Value::Int(post_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to delete this post.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    match wp_delete_post(ctx, post_id, false) {
        Ok(true) => CallOutcome::Value(Value::Bool(true)),
        Ok(false) => {
            CallOutcome::Fault(IxrError::new(500, "Sorry, the post could not be deleted."))
        }
        Err(e) => CallOutcome::Unsupported(format!("{e:?}")),
    }
}

/// `wp_xmlrpc_server::wp_getPost( $args )`.
pub fn wp_get_post(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 4) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (post_id, explicit_fields) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(3)).map_or(0, Value::to_int),
            arr.get(&Key::Int(4))
                .filter(|v| !matches!(v, Value::Null))
                .map(string_list),
        ),
        _ => (0, None),
    };

    let fields = match explicit_fields {
        Some(f) => f,
        None => default_post_fields(ctx, "wp.getPost"),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.getPost"), args.clone()]);

    let post_row = match get_post_row(ctx, post_id) {
        Ok(Some(p)) => p,
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    match current_user_can(ctx, b"edit_post", &[Value::Int(post_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to edit this post.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    match prepare_post(ctx, &post_row, &fields) {
        Ok(val) => CallOutcome::Value(val),
        Err(e) => CallOutcome::Unsupported(e),
    }
}

/// `wp_xmlrpc_server::wp_getPosts( $args )`.
pub fn wp_get_posts(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 3) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (filter, explicit_fields) = match &args {
        Value::Array(arr) => (
            match arr.get(&Key::Int(3)) {
                Some(Value::Array(f)) => f.clone(),
                _ => PhpArray::new(),
            },
            arr.get(&Key::Int(4))
                .filter(|v| !matches!(v, Value::Null))
                .map(string_list),
        ),
        _ => (PhpArray::new(), None),
    };

    let fields = match explicit_fields {
        Some(f) => f,
        None => default_post_fields(ctx, "wp.getPosts"),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.getPosts"), args.clone()]);

    let post_type_name = match filter.get(&key("post_type")) {
        Some(v) if !matches!(v, Value::Null) => {
            String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
        }
        _ => "post".to_string(),
    };
    let post_type_obj = match wprs_rest::post_type_object(ctx, &post_type_name) {
        Ok(Some(obj)) => obj,
        Ok(None) => return CallOutcome::Fault(IxrError::new(403, "Invalid post type.")),
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let edit_posts_cap = types::post_type_cap_bytes(&post_type_obj, "edit_posts");
    match current_user_can(ctx, &edit_posts_cap, &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to edit posts in this post type.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    let mut query = PhpArray::new();
    query.insert(key("post_type"), text(&post_type_name));

    if let Some(status) = filter.get(&key("post_status"))
        && !matches!(status, Value::Null)
    {
        query.insert(key("post_status"), status.clone());
    }
    if let Some(num) = filter.get(&key("number"))
        && !matches!(num, Value::Null)
    {
        query.insert(
            key("numberposts"),
            Value::Int(num.to_int().saturating_abs()),
        );
    }
    if let Some(off) = filter.get(&key("offset"))
        && !matches!(off, Value::Null)
    {
        query.insert(key("offset"), Value::Int(off.to_int().saturating_abs()));
    }
    if let Some(ob) = filter.get(&key("orderby"))
        && !matches!(ob, Value::Null)
    {
        query.insert(key("orderby"), ob.clone());
        if let Some(ord) = filter.get(&key("order"))
            && !matches!(ord, Value::Null)
        {
            query.insert(key("order"), ord.clone());
        }
    }
    if let Some(s) = filter.get(&key("s"))
        && !matches!(s, Value::Null)
    {
        query.insert(key("s"), wp_unslash(s.clone()));
    }

    let posts_list = match wp_get_recent_posts(ctx, &Value::Array(query), true) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let mut out = PhpArray::new();
    let mut idx = 0_i64;
    if let Value::Array(list) = posts_list {
        for (_, item) in list.iter() {
            let pid = match item {
                Value::Array(a) => a.get(&key("ID")).map_or(0, Value::to_int),
                _ => 0,
            };
            let can = match current_user_can(ctx, b"edit_post", &[Value::Int(pid)]) {
                Ok(v) => v,
                Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
            };
            if !can {
                continue;
            }
            let Some(row) = (match get_post_row(ctx, pid) {
                Ok(r) => r,
                Err(e) => return CallOutcome::Unsupported(e),
            }) else {
                continue;
            };
            match prepare_post(ctx, &row, &fields) {
                Ok(prepared) => {
                    out.insert(Key::Int(idx), prepared);
                    idx += 1;
                }
                Err(e) => return CallOutcome::Unsupported(e),
            }
        }
    }
    CallOutcome::Value(Value::Array(out))
}

/// `wp_xmlrpc_server::wp_getPage( $args )`.
pub fn wp_get_page(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let page_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(1)).map_or(0, Value::to_int),
        _ => 0,
    };
    let (username, password) = extract_credentials(&args, 2, 3);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    let page = match get_post_row(ctx, page_id) {
        Ok(Some(p)) => p,
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    match current_user_can(ctx, b"edit_page", &[Value::Int(page_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to edit this page.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.getPage"), args.clone()]);

    if row_int(&page, "ID") != 0 && row_field(&page, "post_type") == b"page" {
        match prepare_page(ctx, &page) {
            Ok(val) => CallOutcome::Value(val),
            Err(e) => CallOutcome::Unsupported(e),
        }
    } else {
        CallOutcome::Fault(IxrError::new(404, "Sorry, no such page."))
    }
}

/// `wp_xmlrpc_server::wp_getPages( $args )`.
pub fn wp_get_pages(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let num_pages = match &args {
        Value::Array(arr) => arr
            .get(&Key::Int(3))
            .filter(|v| !matches!(v, Value::Null))
            .map_or(10, Value::to_int),
        _ => 10,
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match current_user_can(ctx, b"edit_pages", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to edit pages.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.getPages"), args.clone()]);

    let mut q = PhpArray::new();
    q.insert(key("post_type"), text("page"));
    q.insert(key("post_status"), text("any"));
    q.insert(key("numberposts"), Value::Int(num_pages));

    let pages = match get_posts(ctx, &Value::Array(q)) {
        Ok(p) => p,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let mut out = PhpArray::new();
    let mut idx = 0_i64;
    for page in pages {
        let pid = row_int(&page, "ID");
        match current_user_can(ctx, b"edit_page", &[Value::Int(pid)]) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        }
        match prepare_page(ctx, &page) {
            Ok(val) => {
                out.insert(Key::Int(idx), val);
                idx += 1;
            }
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }
    CallOutcome::Value(Value::Array(out))
}

/// `wp_xmlrpc_server::wp_deletePage( $args )`.
pub fn wp_delete_page(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let page_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(3)).map_or(0, Value::to_int),
        _ => 0,
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.deletePage"), args.clone()]);

    let actual_page = match get_post_row(ctx, page_id) {
        Ok(p) => p,
        Err(e) => return CallOutcome::Unsupported(e),
    };
    let Some(page) = actual_page else {
        return CallOutcome::Fault(IxrError::new(404, "Sorry, no such page."));
    };
    if row_field(&page, "post_type") != b"page" {
        return CallOutcome::Fault(IxrError::new(404, "Sorry, no such page."));
    }

    match current_user_can(ctx, b"delete_page", &[Value::Int(page_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to delete this page.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    match wp_delete_post(ctx, page_id, false) {
        Ok(true) => {
            do_action(
                ctx,
                "xmlrpc_call_success_wp_deletePage",
                &[Value::Int(page_id), args],
            );
            CallOutcome::Value(Value::Bool(true))
        }
        Ok(false) => CallOutcome::Fault(IxrError::new(500, "Failed to delete the page.")),
        Err(e) => CallOutcome::Unsupported(format!("{e:?}")),
    }
}

/// `wp_xmlrpc_server::wp_getPageList( $args )`.
pub fn wp_get_page_list(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match current_user_can(ctx, b"edit_pages", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to edit pages.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.getPageList"), args.clone()]);

    let prefix = ctx.table_prefix();
    let rows = match ctx.query_rows(&format!(
        "SELECT ID page_id, post_title page_title, post_parent page_parent_id, \
         post_date_gmt, post_date, post_status \
         FROM {prefix}posts WHERE post_type = 'page' AND post_status NOT IN ('auto-draft', 'trash') ORDER BY ID"
    )) {
        Ok(r) => r,
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    };

    let mut out = PhpArray::new();
    let mut out_idx = 0_i64;
    for row in rows {
        let page_id = Value::String(row_field(&row, "page_id")).to_int();
        match current_user_can(ctx, b"edit_page", &[Value::Int(page_id)]) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        }
        let post_date = row_field(&row, "post_date");
        let post_date_gmt = row_field(&row, "post_date_gmt");
        let date_created = match convert_date(ctx, &post_date) {
            Ok(d) => d,
            Err(e) => return CallOutcome::Unsupported(e),
        };
        let date_created_gmt = match convert_date_gmt(ctx, &post_date_gmt, &post_date) {
            Ok(d) => d,
            Err(e) => return CallOutcome::Unsupported(e),
        };
        let mut item = PhpArray::new();
        item.insert(key("page_id"), Value::String(row_field(&row, "page_id")));
        item.insert(
            key("page_title"),
            Value::String(row_field(&row, "page_title")),
        );
        item.insert(
            key("page_parent_id"),
            Value::String(row_field(&row, "page_parent_id")),
        );
        item.insert(key("dateCreated"), date_created);
        item.insert(key("date_created_gmt"), date_created_gmt);
        out.insert(Key::Int(out_idx), Value::Array(item));
        out_idx += 1;
    }
    CallOutcome::Value(Value::Array(out))
}

/// `wp_xmlrpc_server::wp_getRevisions( $args )`.
pub fn wp_get_revisions(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 4) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (post_id, explicit_fields) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(3)).map_or(0, Value::to_int),
            arr.get(&Key::Int(4))
                .filter(|v| !matches!(v, Value::Null))
                .map(string_list),
        ),
        _ => (0, None),
    };

    let fields = match explicit_fields {
        Some(f) => f,
        None => default_revision_fields(ctx, "wp.getRevisions"),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.getRevisions"), args.clone()]);

    let post = match get_post_row(ctx, post_id) {
        Ok(Some(p)) => p,
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    match current_user_can(ctx, b"edit_post", &[Value::Int(post_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to edit posts.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    match revisions_enabled(ctx, &post) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(401, "Sorry, revisions are disabled."));
        }
        Err(e) => return CallOutcome::Unsupported(e),
    }

    let prefix = ctx.table_prefix();
    let revisions = match ctx.query_rows(&format!(
        "SELECT * FROM {prefix}posts \
         WHERE post_parent = {post_id} AND post_type = 'revision' AND post_status = 'inherit' \
         ORDER BY post_date DESC, ID DESC"
    )) {
        Ok(r) => r,
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    };

    let mut out = PhpArray::new();
    let mut idx = 0_i64;
    for rev in revisions {
        let rev_id = row_int(&rev, "ID");
        match current_user_can(ctx, b"read_post", &[Value::Int(rev_id)]) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        }
        if is_post_autosave(&rev) {
            continue;
        }
        match prepare_post(ctx, &rev, &fields) {
            Ok(prepared) => {
                out.insert(Key::Int(idx), prepared);
                idx += 1;
            }
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }
    CallOutcome::Value(Value::Array(out))
}

/// `wp_xmlrpc_server::wp_restoreRevision( $args )`.
pub fn wp_restore_revision(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 3) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let revision_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(3)).map_or(0, Value::to_int),
        _ => 0,
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("wp.restoreRevision"), args.clone()],
    );

    let revision = match get_post_row(ctx, revision_id) {
        Ok(Some(r)) if row_field(&r, "post_type") == b"revision" => r,
        Ok(_) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    if is_post_autosave(&revision) {
        return CallOutcome::Fault(IxrError::new(404, "Invalid post ID."));
    }

    let parent_id = row_int(&revision, "post_parent");
    let parent_post = match get_post_row(ctx, parent_id) {
        Ok(Some(p)) => p,
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    match current_user_can(ctx, b"edit_post", &[Value::Int(parent_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to edit this post.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    match revisions_enabled(ctx, &parent_post) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(401, "Sorry, revisions are disabled."));
        }
        Err(e) => return CallOutcome::Unsupported(e),
    }

    match wp_restore_post_revision(ctx, revision_id, None) {
        Ok(res) => CallOutcome::Value(Value::Bool(res.to_bool())),
        Err(e) => CallOutcome::Unsupported(format!("{e:?}")),
    }
}
