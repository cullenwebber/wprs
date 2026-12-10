//! Legacy XML-RPC API methods:
//! - WordPress page creation/editing delegates: `wp_newPage`, `wp_editPage`
//! - MetaWeblog API: `mw_newPost`, `mw_editPost`, `mw_getPost`, `mw_getRecentPosts`
//! - Blogger API: `blogger_getPost`, `blogger_getRecentPosts`, `blogger_getTemplate`,
//!   `blogger_setTemplate`, `blogger_newPost`, `blogger_editPost`, `blogger_deletePost`
//!   (also aliased as `metaWeblog.deletePost`)
//! - MovableType API: `mt_getRecentPostTitles`, `mt_getPostCategories`,
//!   `mt_setPostCategories`, `mt_getTrackbackPings`, `mt_publishPost`

use super::ixr_server::{
    CallOutcome, IxrError, convert_date, convert_date_gmt, key, site_zone, text,
};
use super::options::get_post_format_strings;
use super::posts::{
    add_enclosure_if_new, attach_uploads, get_custom_fields, get_post_meta_values, get_post_row,
    is_sticky_post, php_empty_bytes, php_empty_val, php_trim_bytes, post_format_slug, row_field,
    row_int, rtrim_byte, set_custom_fields, toggle_sticky,
};
use super::server::{WpXmlrpcServer, extract_credentials};
use super::types;
use wprs_auth::capabilities::current_user_can;
use wprs_feeds::permalinks::get_permalink;
use wprs_formatting::deep::wp_unslash;
use wprs_formatting::strings::sanitize_key;
use wprs_formatting::time::{get_date_from_gmt, iso8601_to_datetime};
use wprs_hooks::{apply_filters, do_action};
use wprs_http_client::ixr_classes::{date_get_iso, htmlspecialchars};
use wprs_model::post_api::get_extended;
use wprs_model::taxonomy_api::TaxonomyRegistry;
use wprs_php::functions_php::{xmlrpc_getpostcategory, xmlrpc_getposttitle, xmlrpc_removepostdata};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::post_functions::wp_get_recent_posts;
use wprs_query::taxonomy_functions::{Output, get_term_by, wp_get_object_terms};
use wprs_query::{QueryContext, Row};
use wprs_rest::post_api_writes::wp_set_post_categories;
use wprs_rest::post_meta::{delete_post_meta_value, update_post_meta_value};
use wprs_rest::{set_post_format, wp_delete_post, wp_save_post_array};
use wprs_runtime::Ctx;
use wprs_theme::attachment::image_downsize_info;
use wprs_theme::classic::post::get_post_thumbnail_id_for;

/// PHP `is_numeric( $value )`.
fn php_is_numeric(val: &Value) -> bool {
    match val {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(bytes) => {
            let trimmed = php_trim_bytes(bytes);
            if trimmed.is_empty() {
                return false;
            }
            let Ok(s) = std::str::from_utf8(trimmed) else {
                return false;
            };
            let s = s.strip_prefix(['+', '-']).unwrap_or(s);
            if s.is_empty() {
                return false;
            }
            let (mantissa, exp) = match s.find(['e', 'E']) {
                Some(idx) => (&s[..idx], Some(&s[idx + 1..])),
                None => (s, None),
            };
            let mantissa_ok = match mantissa.find('.') {
                Some(dot) => {
                    let before = &mantissa[..dot];
                    let after = &mantissa[dot + 1..];
                    (!before.is_empty() || !after.is_empty())
                        && before.bytes().all(|b| b.is_ascii_digit())
                        && after.bytes().all(|b| b.is_ascii_digit())
                }
                None => !mantissa.is_empty() && mantissa.bytes().all(|b| b.is_ascii_digit()),
            };
            if !mantissa_ok {
                return false;
            }
            if let Some(e) = exp {
                let e = e.strip_prefix(['+', '-']).unwrap_or(e);
                !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit())
            } else {
                true
            }
        }
        _ => false,
    }
}

/// `get_default_comment_status( $post_type, $comment_type )`.
fn get_default_comment_status(
    ctx: &mut Ctx,
    post_type: &str,
    comment_type: &str,
) -> Result<Vec<u8>, String> {
    let status = if post_type == "page" {
        b"closed".to_vec()
    } else if post_type == "post" {
        let opt = match comment_type {
            "pingback" | "trackback" => "default_ping_status",
            _ => "default_comment_status",
        };
        wprs_options::get(ctx, opt, None)
            .map_err(|e| e.to_string())?
            .to_string_bytes()
    } else {
        b"closed".to_vec()
    };
    let filtered = apply_filters(
        ctx,
        "get_default_comment_status",
        Value::String(status),
        &[text(post_type), text(comment_type)],
    );
    Ok(filtered.to_string_bytes())
}

/// `get_cat_ID( $cat_name )`: returns term ID or 0 if not found.
fn get_cat_id(ctx: &mut Ctx, cat_name: &Value) -> Result<i64, String> {
    let reg = TaxonomyRegistry::with_core_defaults();
    let unslashed = wp_unslash(cat_name.clone());
    match get_term_by(
        ctx,
        &reg,
        b"name",
        &unslashed,
        b"category",
        Output::Object,
        b"raw",
    )
    .map_err(|e| format!("{e:?}"))?
    {
        Value::Object { properties, .. } | Value::Array(properties) => {
            Ok(properties.get(&key("term_id")).map_or(0, Value::to_int))
        }
        _ => Ok(0),
    }
}

/// `get_cat_name( $cat_id )`: returns category name or empty bytes.
fn get_cat_name(ctx: &mut Ctx, cat_id: i64) -> Result<Vec<u8>, String> {
    let reg = TaxonomyRegistry::with_core_defaults();
    match get_term_by(
        ctx,
        &reg,
        b"id",
        &Value::Int(cat_id),
        b"category",
        Output::Object,
        b"raw",
    )
    .map_err(|e| format!("{e:?}"))?
    {
        Value::Object { properties, .. } | Value::Array(properties) => Ok(properties
            .get(&key("name"))
            .map(Value::to_string_bytes)
            .unwrap_or_default()),
        _ => Ok(Vec::new()),
    }
}

/// `wp_get_post_categories( $post_id )`: category term IDs ordered by name.
fn get_post_category_ids(ctx: &mut Ctx, post_id: i64) -> Result<Vec<i64>, String> {
    let reg = TaxonomyRegistry::with_core_defaults();
    let mut args = PhpArray::new();
    args.insert(key("fields"), text("ids"));
    let val = wp_get_object_terms(
        ctx,
        &reg,
        &Value::Int(post_id),
        &text("category"),
        &Value::Array(args),
    )
    .map_err(|e| format!("{e:?}"))?;
    let mut ids = Vec::new();
    if let Value::Array(arr) = val {
        for (_, v) in arr.iter() {
            ids.push(v.to_int());
        }
    }
    Ok(ids)
}

/// `wp_get_post_tags( $post_id )`: tag names ordered by name.
fn get_post_tag_names(ctx: &mut Ctx, post_id: i64) -> Result<Vec<Vec<u8>>, String> {
    let reg = TaxonomyRegistry::with_core_defaults();
    let val = wp_get_object_terms(
        ctx,
        &reg,
        &Value::Int(post_id),
        &text("post_tag"),
        &Value::Array(PhpArray::new()),
    )
    .map_err(|e| format!("{e:?}"))?;
    let mut names = Vec::new();
    if let Value::Array(arr) = val {
        for (_, v) in arr.iter() {
            if let Value::Object { properties, .. } | Value::Array(properties) = v
                && let Some(name) = properties.get(&key("name"))
            {
                names.push(name.to_string_bytes());
            }
        }
    }
    Ok(names)
}

/// `set_post_thumbnail( $post_id, $thumbnail_id )`.
fn set_post_thumbnail_xmlrpc(
    ctx: &mut Ctx,
    post_id: i64,
    thumb_val: &Value,
) -> Result<bool, String> {
    let thumb_id = thumb_val.to_int().unsigned_abs() as i64;
    if thumb_id > 0
        && get_post_row(ctx, post_id)?.is_some()
        && get_post_row(ctx, thumb_id)?.is_some()
    {
        if image_downsize_info(ctx, thumb_id, b"thumbnail")
            .map_err(|e| format!("{e:?}"))?
            .is_some()
        {
            let res = update_post_meta_value(ctx, post_id, b"_thumbnail_id", Value::Int(thumb_id))
                .map_err(|e| format!("{e:?}"))?;
            return Ok(res != Value::Bool(false));
        }
        return delete_post_meta_value(ctx, post_id, b"_thumbnail_id", None)
            .map_err(|e| format!("{e:?}"));
    }
    Ok(false)
}

/// `delete_post_thumbnail( $post_id )`.
fn delete_post_thumbnail_xmlrpc(ctx: &mut Ctx, post_id: i64) -> Result<bool, String> {
    if get_post_row(ctx, post_id)?.is_some() {
        return delete_post_meta_value(ctx, post_id, b"_thumbnail_id", None)
            .map_err(|e| format!("{e:?}"));
    }
    Ok(false)
}

/// Load author `(ID, display_name)` from `wp_users`.
fn author_info(ctx: &mut Ctx, author_id: i64) -> Result<(Vec<u8>, Vec<u8>), String> {
    if author_id <= 0 {
        return Ok((Vec::new(), Vec::new()));
    }
    let prefix = ctx.table_prefix();
    let row = ctx
        .query_rows(&format!(
            "SELECT ID, display_name FROM {prefix}users WHERE ID = {author_id} LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next();
    Ok(match row {
        Some(r) => (row_field(&r, "ID"), row_field(&r, "display_name")),
        None => (Vec::new(), Vec::new()),
    })
}

/// Check if a user ID exists in `wp_users`.
fn user_exists(ctx: &mut Ctx, user_id: i64) -> Result<bool, String> {
    if user_id <= 0 {
        return Ok(false);
    }
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT ID FROM {prefix}users WHERE ID = {user_id} LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    Ok(!rows.is_empty())
}

/// Validate a non-empty `page_template` for `'page'` against the active theme.
fn is_valid_page_template(ctx: &mut Ctx, template: &[u8]) -> Result<bool, String> {
    if template == b"default" {
        return Ok(true);
    }
    let theme = wprs_runtime::wp_theme::wp_get_theme(ctx, b"")?;
    let templates = wprs_runtime::wp_theme_files::get_page_templates(ctx, &theme, "page")?;
    Ok(templates.get(&Key::from_bytes(template.to_vec())).is_some())
}

/// Parse `mt_allow_comments` from `content_struct`.
fn parse_allow_comments(ctx: &mut Ctx, val: &Value, post_type: &str) -> Result<Vec<u8>, String> {
    if !php_is_numeric(val) {
        match val.to_string_bytes().as_slice() {
            b"closed" => Ok(b"closed".to_vec()),
            b"open" => Ok(b"open".to_vec()),
            _ => get_default_comment_status(ctx, post_type, "comment"),
        }
    } else {
        match val.to_int() {
            0 | 2 => Ok(b"closed".to_vec()),
            1 => Ok(b"open".to_vec()),
            _ => get_default_comment_status(ctx, post_type, "comment"),
        }
    }
}

/// Parse `mt_allow_pings` from `content_struct`.
fn parse_allow_pings(ctx: &mut Ctx, val: &Value, post_type: &str) -> Result<Vec<u8>, String> {
    if !php_is_numeric(val) {
        match val.to_string_bytes().as_slice() {
            b"closed" => Ok(b"closed".to_vec()),
            b"open" => Ok(b"open".to_vec()),
            _ => get_default_comment_status(ctx, post_type, "pingback"),
        }
    } else {
        match val.to_int() {
            0 => Ok(b"closed".to_vec()),
            1 => Ok(b"open".to_vec()),
            _ => get_default_comment_status(ctx, post_type, "pingback"),
        }
    }
}

/// Convert `date_created_gmt` / `dateCreated` IXR_Date entries into `(post_date, post_date_gmt)`.
fn resolve_mw_dates(
    ctx: &mut Ctx,
    content_struct: &PhpArray,
) -> Result<Option<(Value, Value)>, String> {
    let date_created = if let Some(gmt_val) = content_struct.get(&key("date_created_gmt"))
        && !php_empty_val(gmt_val)
    {
        let iso = date_get_iso(gmt_val);
        let mut s = rtrim_byte(&iso, b'Z').to_vec();
        s.push(b'Z');
        Some(s)
    } else if let Some(local_val) = content_struct.get(&key("dateCreated"))
        && !php_empty_val(local_val)
    {
        Some(date_get_iso(local_val))
    } else {
        None
    };

    if let Some(dc) = date_created
        && !php_empty_bytes(&dc)
    {
        let zone = site_zone(ctx)?;
        let local_dt = iso8601_to_datetime(&dc, b"user", zone);
        let gmt_dt = iso8601_to_datetime(&dc, b"gmt", zone);
        return Ok(Some((local_dt, gmt_dt)));
    }
    Ok(None)
}

/// Extract trackback title using PHP's `substr( $content, 8, ( strpos( $content, '</strong>' ) - 8 ) )`.
fn extract_trackback_title(content: &[u8]) -> Vec<u8> {
    let needle = b"</strong>";
    let pos = content.windows(needle.len()).position(|w| w == needle);
    let len_arg: isize = match pos {
        Some(p) => p as isize - 8,
        None => -8,
    };
    if content.len() <= 8 {
        return Vec::new();
    }
    let end = if len_arg >= 0 {
        (8 + len_arg as usize).min(content.len())
    } else {
        let neg = (-len_arg) as usize;
        content.len().saturating_sub(neg)
    };
    if end <= 8 {
        Vec::new()
    } else {
        content[8..end].to_vec()
    }
}

/// Unslash `tags_input` (string or array of strings).
fn unslash_tags_input(val: &Value) -> Value {
    match val {
        Value::Array(arr) => {
            let mut out = PhpArray::new();
            for (k, v) in arr.iter() {
                out.insert(k.clone(), wp_unslash(v.clone()));
            }
            Value::Array(out)
        }
        other => wp_unslash(other.clone()),
    }
}

/// `wp_xmlrpc_server::wp_newPage( $args )`.
pub fn wp_new_page(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    let (mut user_val, mut pass_val) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(1)).cloned().unwrap_or_else(|| text("")),
            arr.get(&Key::Int(2)).cloned().unwrap_or_else(|| text("")),
        ),
        _ => (text(""), text("")),
    };
    WpXmlrpcServer::escape(&mut user_val);
    WpXmlrpcServer::escape(&mut pass_val);
    let username = user_val.to_string_bytes();
    let password = pass_val.to_string_bytes();

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.newPage"), args.clone()]);

    if let Value::Array(arr) = &mut args {
        let mut content = match arr.get(&Key::Int(3)) {
            Some(Value::Array(map)) => map.clone(),
            _ => PhpArray::new(),
        };
        content.insert(key("post_type"), text("page"));
        arr.insert(Key::Int(3), Value::Array(content));
    }

    mw_new_post(server, ctx, args)
}

/// `wp_xmlrpc_server::wp_editPage( $args )`.
pub fn wp_edit_page(server: &mut WpXmlrpcServer, ctx: &mut Ctx, args: Value) -> CallOutcome {
    let (page_id, username_val, password_val, content_val, publish_val) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(1)).map_or(0, Value::to_int),
            arr.get(&Key::Int(2)).cloned().unwrap_or_else(|| text("")),
            arr.get(&Key::Int(3)).cloned().unwrap_or_else(|| text("")),
            arr.get(&Key::Int(4))
                .cloned()
                .unwrap_or_else(|| Value::Array(PhpArray::new())),
            arr.get(&Key::Int(5)).cloned().unwrap_or(Value::Int(0)),
        ),
        _ => (
            0,
            text(""),
            text(""),
            Value::Array(PhpArray::new()),
            Value::Int(0),
        ),
    };

    let mut escaped_user = username_val.clone();
    let mut escaped_pass = password_val.clone();
    WpXmlrpcServer::escape(&mut escaped_user);
    WpXmlrpcServer::escape(&mut escaped_pass);
    if let Err(fail) = server.login(
        ctx,
        &escaped_user.to_string_bytes(),
        &escaped_pass.to_string_bytes(),
    ) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.editPage"), args.clone()]);

    match get_post_row(ctx, page_id) {
        Ok(Some(row)) if row_field(&row, "post_type") == b"page" => {}
        Ok(_) => return CallOutcome::Fault(IxrError::new(404, "Sorry, no such page.")),
        Err(e) => return CallOutcome::Unsupported(e),
    }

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

    let mut content = match content_val {
        Value::Array(map) => map,
        _ => PhpArray::new(),
    };
    content.insert(key("post_type"), text("page"));

    let mut mw_args = PhpArray::new();
    mw_args.insert(Key::Int(0), Value::Int(page_id));
    mw_args.insert(Key::Int(1), username_val);
    mw_args.insert(Key::Int(2), password_val);
    mw_args.insert(Key::Int(3), Value::Array(content));
    mw_args.insert(Key::Int(4), publish_val);

    mw_edit_post(server, ctx, Value::Array(mw_args))
}

/// `wp_xmlrpc_server::mw_newPost( $args )`.
pub fn mw_new_post(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (content_struct, publish) = match &args {
        Value::Array(arr) => (
            match arr.get(&Key::Int(3)) {
                Some(Value::Array(map)) => map.clone(),
                _ => PhpArray::new(),
            },
            arr.get(&Key::Int(4)).is_some_and(Value::to_bool),
        ),
        _ => (PhpArray::new(), false),
    };

    let user_id = match server.login(ctx, &username, &password) {
        Ok(id) => id,
        Err(fail) => return fail.into_outcome(),
    };

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("metaWeblog.newPost"), args.clone()],
    );

    let mut page_template: Vec<u8> = Vec::new();
    let (post_type, cap, error_message) =
        if let Some(pt_val) = content_struct.get(&key("post_type"))
            && !php_empty_val(pt_val)
        {
            let has_pw = content_struct
                .get(&key("wp_password"))
                .is_some_and(|v| !php_empty_val(v));
            match pt_val.to_string_bytes().as_slice() {
                b"page" => {
                    let cap = if publish
                        || has_pw
                        || content_struct.get(&key("page_status")).is_some_and(|v| {
                            matches!(v.to_string_bytes().as_slice(), b"publish" | b"private")
                        }) {
                        b"publish_pages".as_slice()
                    } else {
                        b"edit_pages".as_slice()
                    };
                    if let Some(tpl) = content_struct.get(&key("wp_page_template"))
                        && !php_empty_val(tpl)
                    {
                        page_template = wp_unslash(tpl.clone()).to_string_bytes();
                    }
                    (
                        "page",
                        cap,
                        "Sorry, you are not allowed to publish pages on this site.",
                    )
                }
                b"post" => {
                    let cap = if publish
                        || has_pw
                        || content_struct.get(&key("post_status")).is_some_and(|v| {
                            matches!(v.to_string_bytes().as_slice(), b"publish" | b"private")
                        }) {
                        b"publish_posts".as_slice()
                    } else {
                        b"edit_posts".as_slice()
                    };
                    (
                        "post",
                        cap,
                        "Sorry, you are not allowed to publish posts on this site.",
                    )
                }
                _ => return CallOutcome::Fault(IxrError::new(401, "Invalid post type.")),
            }
        } else {
            let has_pw = content_struct
                .get(&key("wp_password"))
                .is_some_and(|v| !php_empty_val(v));
            let cap = if publish
                || has_pw
                || content_struct.get(&key("post_status")).is_some_and(|v| {
                    matches!(v.to_string_bytes().as_slice(), b"publish" | b"private")
                }) {
                b"publish_posts".as_slice()
            } else {
                b"edit_posts".as_slice()
            };
            (
                "post",
                cap,
                "Sorry, you are not allowed to publish posts on this site.",
            )
        };

    let post_type_obj = match wprs_rest::post_type_object(ctx, post_type) {
        Ok(Some(obj)) => obj,
        Ok(None) => return CallOutcome::Fault(IxrError::new(401, "Invalid post type.")),
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    let create_cap = types::post_type_cap_bytes(&post_type_obj, "create_posts");
    match current_user_can(ctx, &create_cap, &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to publish posts on this site.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }
    match current_user_can(ctx, cap, &[]) {
        Ok(true) => {}
        Ok(false) => return CallOutcome::Fault(IxrError::new(401, error_message)),
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    let post_format: Option<Vec<u8>> =
        if let Some(fmt_val) = content_struct.get(&key("wp_post_format")) {
            let sanitized = sanitize_key(ctx, &fmt_val.to_string_bytes()).to_string_bytes();
            let formats = get_post_format_strings();
            if formats.get(&Key::from_bytes(sanitized.clone())).is_none() {
                return CallOutcome::Fault(IxrError::new(404, "Invalid post format."));
            }
            Some(sanitized)
        } else {
            None
        };

    let post_name = content_struct
        .get(&key("wp_slug"))
        .map(|v| wp_unslash(v.clone()).to_string_bytes());
    let post_password = content_struct
        .get(&key("wp_password"))
        .map(|v| wp_unslash(v.clone()).to_string_bytes())
        .unwrap_or_default();
    let post_parent = content_struct
        .get(&key("wp_page_parent_id"))
        .map_or(0, Value::to_int);
    let menu_order = content_struct
        .get(&key("wp_page_order"))
        .map_or(0, Value::to_int);

    let mut post_author = user_id as i64;
    if let Some(author_val) = content_struct.get(&key("wp_author_id")) {
        let requested_author = author_val.to_int();
        if user_id as i64 != requested_author {
            let (other_cap, other_msg) = match post_type {
                "post" => (
                    b"edit_others_posts".as_slice(),
                    "Sorry, you are not allowed to create posts as this user.",
                ),
                "page" => (
                    b"edit_others_pages".as_slice(),
                    "Sorry, you are not allowed to create pages as this user.",
                ),
                _ => return CallOutcome::Fault(IxrError::new(401, "Invalid post type.")),
            };
            match current_user_can(ctx, other_cap, &[]) {
                Ok(true) => {}
                Ok(false) => return CallOutcome::Fault(IxrError::new(401, other_msg)),
                Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
            }
            match user_exists(ctx, requested_author) {
                Ok(true) => {}
                Ok(false) => return CallOutcome::Fault(IxrError::new(404, "Invalid author ID.")),
                Err(e) => return CallOutcome::Unsupported(e),
            }
            post_author = requested_author;
        }
    }

    let post_title = content_struct
        .get(&key("title"))
        .map(|v| wp_unslash(v.clone()).to_string_bytes())
        .unwrap_or_default();
    let mut post_content = content_struct
        .get(&key("description"))
        .map(|v| wp_unslash(v.clone()).to_string_bytes())
        .unwrap_or_default();

    let mut post_status = if publish {
        b"publish".to_vec()
    } else {
        b"draft".to_vec()
    };
    let status_key = format!("{post_type}_status");
    if let Some(st_val) = content_struct.get(&key(&status_key)) {
        let st = st_val.to_string_bytes();
        if matches!(
            st.as_slice(),
            b"draft" | b"pending" | b"private" | b"publish"
        ) {
            post_status = st;
        }
    }

    let post_excerpt = content_struct
        .get(&key("mt_excerpt"))
        .map(|v| wp_unslash(v.clone()).to_string_bytes())
        .unwrap_or_default();
    if let Some(more_val) = content_struct.get(&key("mt_text_more")) {
        let more_unslashed = wp_unslash(more_val.clone());
        if !php_empty_val(&more_unslashed) {
            post_content.extend_from_slice(b"<!--more-->");
            post_content.extend_from_slice(&more_unslashed.to_string_bytes());
        }
    }

    let tags_input = match content_struct.get(&key("mt_keywords")) {
        Some(v) => unslash_tags_input(v),
        None => Value::Array(PhpArray::new()),
    };

    let comment_status = match content_struct.get(&key("mt_allow_comments")) {
        Some(v) => match parse_allow_comments(ctx, v, post_type) {
            Ok(s) => s,
            Err(e) => return CallOutcome::Unsupported(e),
        },
        None => match get_default_comment_status(ctx, post_type, "comment") {
            Ok(s) => s,
            Err(e) => return CallOutcome::Unsupported(e),
        },
    };
    let ping_status = match content_struct.get(&key("mt_allow_pings")) {
        Some(v) => match parse_allow_pings(ctx, v, post_type) {
            Ok(s) => s,
            Err(e) => return CallOutcome::Unsupported(e),
        },
        None => match get_default_comment_status(ctx, post_type, "pingback") {
            Ok(s) => s,
            Err(e) => return CallOutcome::Unsupported(e),
        },
    };

    let to_ping = match content_struct.get(&key("mt_tb_ping_urls")) {
        Some(Value::Array(arr)) => {
            let parts: Vec<Vec<u8>> = arr
                .iter()
                .map(|(_, v)| wp_unslash(v.clone()).to_string_bytes())
                .collect();
            parts.join(&b' ')
        }
        Some(v) => wp_unslash(v.clone()).to_string_bytes(),
        None => Vec::new(),
    };

    let dates = match resolve_mw_dates(ctx, &content_struct) {
        Ok(d) => d,
        Err(e) => return CallOutcome::Unsupported(e),
    };

    let mut post_category = PhpArray::new();
    if let Some(Value::Array(cats)) = content_struct.get(&key("categories")) {
        for (idx, (_, cat_val)) in (0_i64..).zip(cats.iter()) {
            let cid = match get_cat_id(ctx, cat_val) {
                Ok(id) => id,
                Err(e) => return CallOutcome::Unsupported(e),
            };
            post_category.insert(Key::Int(idx), Value::Int(cid));
        }
    }

    let post_id = match wprs_runtime::admin::dashboard::insert_auto_draft(ctx, user_id, post_type) {
        Ok(id) => id,
        Err(e) => return CallOutcome::Unsupported(e),
    };

    if post_type == "post"
        && let Some(sticky_val) = content_struct.get(&key("sticky"))
    {
        match toggle_sticky(
            ctx,
            &post_type_obj,
            post_id,
            &post_status,
            &post_password,
            Some(sticky_val),
            false,
        ) {
            Ok(Some(err)) => return CallOutcome::Fault(err),
            Ok(None) => {}
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }

    if let Some(cf) = content_struct.get(&key("custom_fields"))
        && let Err(e) = set_custom_fields(ctx, post_id, cf)
    {
        return CallOutcome::Unsupported(e);
    }

    if let Some(thumb_val) = content_struct.get(&key("wp_post_thumbnail")) {
        match set_post_thumbnail_xmlrpc(ctx, post_id, thumb_val) {
            Ok(true) => {}
            Ok(false) => return CallOutcome::Fault(IxrError::new(404, "Invalid attachment ID.")),
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }

    if let Some(enc) = content_struct.get(&key("enclosure"))
        && let Err(e) = add_enclosure_if_new(ctx, post_id, enc)
    {
        return CallOutcome::Unsupported(e);
    }

    if let Err(e) = attach_uploads(ctx, post_id, &post_content) {
        return CallOutcome::Unsupported(e);
    }

    if let Some(fmt) = post_format
        && let Err(e) = set_post_format(ctx, post_id, &fmt)
    {
        return CallOutcome::Unsupported(format!("{e:?}"));
    }

    let mut save_arr = PhpArray::new();
    save_arr.insert(key("ID"), Value::Int(post_id));
    save_arr.insert(key("post_author"), Value::Int(post_author));
    save_arr.insert(key("post_content"), Value::String(post_content));
    save_arr.insert(key("post_title"), Value::String(post_title));
    save_arr.insert(key("post_category"), Value::Array(post_category));
    save_arr.insert(key("post_status"), Value::String(post_status));
    save_arr.insert(key("post_excerpt"), Value::String(post_excerpt));
    save_arr.insert(key("comment_status"), Value::String(comment_status));
    save_arr.insert(key("ping_status"), Value::String(ping_status));
    save_arr.insert(key("to_ping"), Value::String(to_ping));
    save_arr.insert(key("post_type"), text(post_type));
    if let Some(name) = post_name {
        save_arr.insert(key("post_name"), Value::String(name));
    }
    save_arr.insert(key("post_password"), Value::String(post_password));
    save_arr.insert(key("post_parent"), Value::Int(post_parent));
    save_arr.insert(key("menu_order"), Value::Int(menu_order));
    save_arr.insert(key("tags_input"), tags_input);
    if let Some((local_dt, gmt_dt)) = dates {
        save_arr.insert(key("post_date"), local_dt);
        save_arr.insert(key("post_date_gmt"), gmt_dt);
        save_arr.insert(key("edit_date"), Value::Bool(true));
    } else {
        save_arr.insert(key("post_date"), text(""));
        save_arr.insert(key("post_date_gmt"), text(""));
    }

    let custom_template = if !page_template.is_empty() {
        if page_template == b"default" {
            save_arr.insert(key("page_template"), Value::String(page_template));
            None
        } else {
            Some(page_template)
        }
    } else {
        None
    };

    let saved_id = match wp_save_post_array(ctx, &save_arr, false) {
        Ok(Ok(id)) if id > 0 => id,
        Ok(Ok(_)) => {
            return CallOutcome::Fault(IxrError::new(500, "Sorry, the post could not be created."));
        }
        Ok(Err(msg)) => return CallOutcome::Fault(IxrError::new(500, msg)),
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if let Some(tpl) = custom_template {
        match is_valid_page_template(ctx, &tpl) {
            Ok(true) => {
                if let Err(e) =
                    update_post_meta_value(ctx, saved_id, b"_wp_page_template", Value::String(tpl))
                {
                    return CallOutcome::Unsupported(format!("{e:?}"));
                }
            }
            Ok(false) => {
                return CallOutcome::Fault(IxrError::new(500, "Invalid page template."));
            }
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }

    do_action(
        ctx,
        "xmlrpc_call_success_mw_newPost",
        &[Value::Int(saved_id), args],
    );

    CallOutcome::Value(Value::String(saved_id.to_string().into_bytes()))
}

/// `wp_xmlrpc_server::mw_editPost( $args )`.
pub fn mw_edit_post(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (post_id, content_struct, publish) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(0)).map_or(0, Value::to_int),
            match arr.get(&Key::Int(3)) {
                Some(Value::Array(map)) => map.clone(),
                _ => PhpArray::new(),
            },
            arr.get(&Key::Int(4)).is_some_and(Value::to_bool),
        ),
        _ => (0, PhpArray::new(), false),
    };

    let user_id = match server.login(ctx, &username, &password) {
        Ok(id) => id,
        Err(fail) => return fail.into_outcome(),
    };

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("metaWeblog.editPost"), args.clone()],
    );

    let postdata = match get_post_row(ctx, post_id) {
        Ok(Some(row)) if row_int(&row, "ID") > 0 => row,
        Ok(_) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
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

    let existing_type = row_field(&postdata, "post_type");
    if existing_type != b"post" && existing_type != b"page" {
        return CallOutcome::Fault(IxrError::new(401, "Invalid post type."));
    }
    let post_type = if existing_type == b"page" {
        "page"
    } else {
        "post"
    };

    if let Some(pt_val) = content_struct.get(&key("post_type"))
        && !php_empty_val(pt_val)
        && pt_val.to_string_bytes() != existing_type
    {
        return CallOutcome::Fault(IxrError::new(401, "The post type may not be changed."));
    }

    let post_format: Option<Vec<u8>> =
        if let Some(fmt_val) = content_struct.get(&key("wp_post_format")) {
            let sanitized = sanitize_key(ctx, &fmt_val.to_string_bytes()).to_string_bytes();
            let formats = get_post_format_strings();
            if formats.get(&Key::from_bytes(sanitized.clone())).is_none() {
                return CallOutcome::Fault(IxrError::new(404, "Invalid post format."));
            }
            Some(sanitized)
        } else {
            None
        };

    let post_id = row_int(&postdata, "ID");
    let mut post_content = row_field(&postdata, "post_content");
    let mut post_title = row_field(&postdata, "post_title");
    let mut post_excerpt = row_field(&postdata, "post_excerpt");
    let mut post_password = row_field(&postdata, "post_password");
    let mut post_parent = row_int(&postdata, "post_parent");
    let mut menu_order = row_int(&postdata, "menu_order");
    let mut ping_status = row_field(&postdata, "ping_status");
    let mut comment_status = row_field(&postdata, "comment_status");
    let mut post_name = row_field(&postdata, "post_name");
    let mut post_author = row_int(&postdata, "post_author");

    if let Some(v) = content_struct.get(&key("wp_slug")) {
        post_name = wp_unslash(v.clone()).to_string_bytes();
    }
    if let Some(v) = content_struct.get(&key("wp_password")) {
        post_password = wp_unslash(v.clone()).to_string_bytes();
    }
    if let Some(v) = content_struct.get(&key("wp_page_parent_id")) {
        post_parent = v.to_int();
    }
    if let Some(v) = content_struct.get(&key("wp_page_order")) {
        menu_order = v.to_int();
    }

    let mut page_template = Vec::new();
    if post_type == "page"
        && let Some(v) = content_struct.get(&key("wp_page_template"))
        && !php_empty_val(v)
    {
        page_template = wp_unslash(v.clone()).to_string_bytes();
    }

    if let Some(author_val) = content_struct.get(&key("wp_author_id")) {
        let req_author = author_val.to_int();
        if user_id as i64 != req_author || user_id as i64 != post_author {
            let (other_cap, other_msg) = match post_type {
                "post" => (
                    b"edit_others_posts".as_slice(),
                    "Sorry, you are not allowed to change the post author as this user.",
                ),
                "page" => (
                    b"edit_others_pages".as_slice(),
                    "Sorry, you are not allowed to change the page author as this user.",
                ),
                _ => return CallOutcome::Fault(IxrError::new(401, "Invalid post type.")),
            };
            match current_user_can(ctx, other_cap, &[]) {
                Ok(true) => {}
                Ok(false) => return CallOutcome::Fault(IxrError::new(401, other_msg)),
                Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
            }
            post_author = req_author;
        }
    }

    if let Some(v) = content_struct.get(&key("mt_allow_comments")) {
        comment_status = match parse_allow_comments(ctx, v, post_type) {
            Ok(s) => s,
            Err(e) => return CallOutcome::Unsupported(e),
        };
    }
    if let Some(v) = content_struct.get(&key("mt_allow_pings")) {
        ping_status = match parse_allow_pings(ctx, v, post_type) {
            Ok(s) => s,
            Err(e) => return CallOutcome::Unsupported(e),
        };
    }
    if let Some(v) = content_struct.get(&key("title")) {
        post_title = wp_unslash(v.clone()).to_string_bytes();
    }
    if let Some(v) = content_struct.get(&key("description")) {
        post_content = wp_unslash(v.clone()).to_string_bytes();
    }

    let mut post_category = PhpArray::new();
    if let Some(Value::Array(cats)) = content_struct.get(&key("categories")) {
        for (idx, (_, cat_val)) in (0_i64..).zip(cats.iter()) {
            let cid = match get_cat_id(ctx, cat_val) {
                Ok(id) => id,
                Err(e) => return CallOutcome::Unsupported(e),
            };
            post_category.insert(Key::Int(idx), Value::Int(cid));
        }
    }

    if let Some(v) = content_struct.get(&key("mt_excerpt")) {
        post_excerpt = wp_unslash(v.clone()).to_string_bytes();
    }
    let post_more = content_struct
        .get(&key("mt_text_more"))
        .map(|v| wp_unslash(v.clone()))
        .unwrap_or_else(|| text(""));

    let mut post_status = if publish {
        b"publish".to_vec()
    } else {
        b"draft".to_vec()
    };
    let status_key = format!("{post_type}_status");
    if let Some(st_val) = content_struct.get(&key(&status_key)) {
        let st = st_val.to_string_bytes();
        if matches!(
            st.as_slice(),
            b"draft" | b"pending" | b"private" | b"publish"
        ) {
            post_status = st;
        }
    }

    let tags_input = match content_struct.get(&key("mt_keywords")) {
        Some(v) => unslash_tags_input(v),
        None => Value::Array(PhpArray::new()),
    };

    if post_status == b"publish" || post_status == b"private" {
        if post_type == "page"
            && !match current_user_can(ctx, b"publish_pages", &[]) {
                Ok(v) => v,
                Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
            }
        {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to publish this page.",
            ));
        } else if !match current_user_can(ctx, b"publish_posts", &[]) {
            Ok(v) => v,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        } {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to publish this post.",
            ));
        }
    }

    if !php_empty_val(&post_more) {
        post_content.extend_from_slice(b"<!--more-->");
        post_content.extend_from_slice(&post_more.to_string_bytes());
    }

    let to_ping = match content_struct.get(&key("mt_tb_ping_urls")) {
        Some(Value::Array(arr)) => {
            let parts: Vec<Vec<u8>> = arr
                .iter()
                .map(|(_, v)| wp_unslash(v.clone()).to_string_bytes())
                .collect();
            parts.join(&b' ')
        }
        Some(v) => wp_unslash(v.clone()).to_string_bytes(),
        None => Vec::new(),
    };

    let (post_date, post_date_gmt, edit_date) = match resolve_mw_dates(ctx, &content_struct) {
        Ok(Some((local_dt, gmt_dt))) => (local_dt, gmt_dt, true),
        Ok(None) => (
            Value::String(row_field(&postdata, "post_date")),
            Value::String(row_field(&postdata, "post_date_gmt")),
            false,
        ),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    let mut save_arr = PhpArray::new();
    save_arr.insert(key("ID"), Value::Int(post_id));
    save_arr.insert(key("post_content"), Value::String(post_content.clone()));
    save_arr.insert(key("post_title"), Value::String(post_title));
    // wp_update_post() overwrites categories only when post_category is non-empty.
    if !post_category.is_empty() {
        save_arr.insert(key("post_category"), Value::Array(post_category));
    }
    save_arr.insert(key("post_status"), Value::String(post_status.clone()));
    save_arr.insert(key("post_excerpt"), Value::String(post_excerpt));
    save_arr.insert(key("comment_status"), Value::String(comment_status));
    save_arr.insert(key("ping_status"), Value::String(ping_status));
    save_arr.insert(key("edit_date"), Value::Bool(edit_date));
    save_arr.insert(key("post_date"), post_date);
    save_arr.insert(key("post_date_gmt"), post_date_gmt);
    save_arr.insert(key("to_ping"), Value::String(to_ping));
    save_arr.insert(key("post_name"), Value::String(post_name));
    save_arr.insert(key("post_password"), Value::String(post_password.clone()));
    save_arr.insert(key("post_parent"), Value::Int(post_parent));
    save_arr.insert(key("menu_order"), Value::Int(menu_order));
    save_arr.insert(key("post_author"), Value::Int(post_author));
    save_arr.insert(key("tags_input"), tags_input);

    let custom_template = if !page_template.is_empty() {
        if page_template == b"default" {
            save_arr.insert(key("page_template"), Value::String(page_template));
            None
        } else {
            Some(page_template)
        }
    } else {
        None
    };

    match wp_save_post_array(ctx, &save_arr, true) {
        Ok(Ok(id)) if id > 0 => {}
        Ok(Ok(_)) => {
            return CallOutcome::Fault(IxrError::new(500, "Sorry, the post could not be updated."));
        }
        Ok(Err(msg)) => return CallOutcome::Fault(IxrError::new(500, msg)),
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    if let Some(tpl) = custom_template {
        match is_valid_page_template(ctx, &tpl) {
            Ok(true) => {
                if let Err(e) =
                    update_post_meta_value(ctx, post_id, b"_wp_page_template", Value::String(tpl))
                {
                    return CallOutcome::Unsupported(format!("{e:?}"));
                }
            }
            Ok(false) => {
                return CallOutcome::Fault(IxrError::new(500, "Invalid page template."));
            }
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }

    if post_type == "post"
        && let Some(sticky_val) = content_struct.get(&key("sticky"))
    {
        let post_type_obj = match wprs_rest::post_type_object(ctx, "post") {
            Ok(Some(obj)) => obj,
            Ok(None) => return CallOutcome::Fault(IxrError::new(401, "Invalid post type.")),
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        };
        match toggle_sticky(
            ctx,
            &post_type_obj,
            post_id,
            &post_status,
            &post_password,
            Some(sticky_val),
            true,
        ) {
            Ok(Some(err)) => return CallOutcome::Fault(err),
            Ok(None) => {}
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }

    if let Some(cf) = content_struct.get(&key("custom_fields"))
        && let Err(e) = set_custom_fields(ctx, post_id, cf)
    {
        return CallOutcome::Unsupported(e);
    }

    if let Some(thumb_val) = content_struct.get(&key("wp_post_thumbnail")) {
        if php_empty_val(thumb_val) {
            if let Err(e) = delete_post_thumbnail_xmlrpc(ctx, post_id) {
                return CallOutcome::Unsupported(e);
            }
        } else {
            match set_post_thumbnail_xmlrpc(ctx, post_id, thumb_val) {
                Ok(true) => {}
                Ok(false) => {
                    return CallOutcome::Fault(IxrError::new(404, "Invalid attachment ID."));
                }
                Err(e) => return CallOutcome::Unsupported(e),
            }
        }
    }

    if let Some(enc) = content_struct.get(&key("enclosure"))
        && let Err(e) = add_enclosure_if_new(ctx, post_id, enc)
    {
        return CallOutcome::Unsupported(e);
    }

    if let Err(e) = attach_uploads(ctx, post_id, &post_content) {
        return CallOutcome::Unsupported(e);
    }

    if let Some(fmt) = post_format
        && let Err(e) = set_post_format(ctx, post_id, &fmt)
    {
        return CallOutcome::Unsupported(format!("{e:?}"));
    }

    do_action(
        ctx,
        "xmlrpc_call_success_mw_editPost",
        &[Value::Int(post_id), args],
    );

    CallOutcome::Value(Value::Bool(true))
}

/// Build the response struct shared by `mw_getPost` (`recent = false`) and `mw_getRecentPosts` (`recent = true`).
fn build_mw_post_struct(ctx: &mut Ctx, row: &Row, recent: bool) -> Result<Value, String> {
    let post_id = row_int(row, "ID");
    let post_date_raw = row_field(row, "post_date");
    let post_date_gmt_raw = row_field(row, "post_date_gmt");
    let post_modified_raw = row_field(row, "post_modified");
    let post_modified_gmt_raw = row_field(row, "post_modified_gmt");

    let post_date = convert_date(ctx, &post_date_raw)?;
    let post_date_gmt = convert_date_gmt(ctx, &post_date_gmt_raw, &post_date_raw)?;
    let post_modified = convert_date(ctx, &post_modified_raw)?;
    let post_modified_gmt = convert_date_gmt(ctx, &post_modified_gmt_raw, &post_modified_raw)?;

    let cat_ids = get_post_category_ids(ctx, post_id)?;
    let mut categories = PhpArray::new();
    for (idx, cid) in (0_i64..).zip(cat_ids) {
        let name = get_cat_name(ctx, cid)?;
        categories.insert(Key::Int(idx), Value::String(name));
    }

    let tag_names = get_post_tag_names(ctx, post_id)?;
    let tagnames_str = if !tag_names.is_empty() {
        tag_names.join(&b", "[..])
    } else {
        Vec::new()
    };

    let post_content = row_field(row, "post_content");
    let extended = get_extended(&post_content);
    let main_text = extended
        .get(&key("main"))
        .cloned()
        .unwrap_or_else(|| text(""));
    let ext_text = extended
        .get(&key("extended"))
        .cloned()
        .unwrap_or_else(|| text(""));
    let more_text = extended
        .get(&key("more_text"))
        .cloned()
        .unwrap_or_else(|| text(""));

    let link = get_permalink(ctx, row).map_err(|e| e.to_string())?;
    let (author_id_str, author_display) = author_info(ctx, row_int(row, "post_author"))?;

    let allow_comments = if row_field(row, "comment_status") == b"open" {
        1
    } else {
        0
    };
    let allow_pings = if row_field(row, "ping_status") == b"open" {
        1
    } else {
        0
    };

    let mut post_status = row_field(row, "post_status");
    if post_status == b"future" {
        post_status = b"publish".to_vec();
    }

    let mut post_format = post_format_slug(ctx, post_id)?;
    if php_empty_bytes(&post_format) {
        post_format = b"standard".to_vec();
    }

    let sticky = if recent {
        row_field(row, "post_type") == b"post" && is_sticky_post(ctx, post_id)?
    } else {
        is_sticky_post(ctx, post_id)?
    };

    let thumb_id = get_post_thumbnail_id_for(ctx, post_id).map_err(|e| format!("{e:?}"))?;

    let mut resp = PhpArray::new();
    resp.insert(key("dateCreated"), post_date);
    resp.insert(key("userid"), Value::String(row_field(row, "post_author")));
    if recent {
        resp.insert(
            key("postid"),
            Value::String(post_id.to_string().into_bytes()),
        );
    } else {
        resp.insert(key("postid"), Value::Int(post_id));
    }
    resp.insert(key("description"), main_text);
    resp.insert(key("title"), Value::String(row_field(row, "post_title")));
    resp.insert(key("link"), Value::String(link.clone()));
    resp.insert(key("permaLink"), Value::String(link));
    resp.insert(key("categories"), Value::Array(categories));
    resp.insert(
        key("mt_excerpt"),
        Value::String(row_field(row, "post_excerpt")),
    );
    resp.insert(key("mt_text_more"), ext_text);
    resp.insert(key("wp_more_text"), more_text);
    resp.insert(key("mt_allow_comments"), Value::Int(allow_comments));
    resp.insert(key("mt_allow_pings"), Value::Int(allow_pings));
    resp.insert(key("mt_keywords"), Value::String(tagnames_str));
    resp.insert(key("wp_slug"), Value::String(row_field(row, "post_name")));
    resp.insert(
        key("wp_password"),
        Value::String(row_field(row, "post_password")),
    );
    resp.insert(key("wp_author_id"), Value::String(author_id_str));
    resp.insert(key("wp_author_display_name"), Value::String(author_display));
    resp.insert(key("date_created_gmt"), post_date_gmt);
    resp.insert(key("post_status"), Value::String(post_status));
    resp.insert(key("custom_fields"), get_custom_fields(ctx, post_id)?);
    resp.insert(key("wp_post_format"), Value::String(post_format));

    if recent {
        resp.insert(key("date_modified"), post_modified);
        resp.insert(key("date_modified_gmt"), post_modified_gmt);
        resp.insert(key("sticky"), Value::Bool(sticky));
        resp.insert(key("wp_post_thumbnail"), Value::Int(thumb_id));
    } else {
        resp.insert(key("sticky"), Value::Bool(sticky));
        resp.insert(key("date_modified"), post_modified);
        resp.insert(key("date_modified_gmt"), post_modified_gmt);

        let enclosures = get_post_meta_values(ctx, post_id, "enclosure")?;
        if let Some(first) = enclosures.first() {
            let mut parts = first.split(|&b| b == b'\n');
            let url = parts.next().unwrap_or_default();
            let length = parts.next().unwrap_or_default();
            let mime = parts.next().unwrap_or_default();
            let mut enc = PhpArray::new();
            enc.insert(
                key("url"),
                Value::String(php_trim_bytes(&htmlspecialchars(url)).to_vec()),
            );
            enc.insert(
                key("length"),
                Value::Int(Value::String(php_trim_bytes(length).to_vec()).to_int()),
            );
            enc.insert(key("type"), Value::String(php_trim_bytes(mime).to_vec()));
            resp.insert(key("enclosure"), Value::Array(enc));
        }
        resp.insert(key("wp_post_thumbnail"), Value::Int(thumb_id));
    }

    Ok(Value::Array(resp))
}

/// `wp_xmlrpc_server::mw_getPost( $args )`.
pub fn mw_get_post(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let post_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(0)).map_or(0, Value::to_int),
        _ => 0,
    };
    let (username, password) = extract_credentials(&args, 1, 2);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    let postdata = match get_post_row(ctx, post_id) {
        Ok(Some(row)) => row,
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

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("metaWeblog.getPost"), args.clone()],
    );

    if row_field(&postdata, "post_date").is_empty() {
        return CallOutcome::Fault(IxrError::new(404, "Sorry, no such post."));
    }

    match build_mw_post_struct(ctx, &postdata, false) {
        Ok(v) => CallOutcome::Value(v),
        Err(e) => CallOutcome::Unsupported(e),
    }
}

/// `wp_xmlrpc_server::mw_getRecentPosts( $args )`.
pub fn mw_get_recent_posts(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let mut query = PhpArray::new();
    if let Value::Array(arr) = &args
        && let Some(num) = arr.get(&Key::Int(3))
    {
        query.insert(
            key("numberposts"),
            Value::Int(num.to_int().saturating_abs()),
        );
    }

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match current_user_can(ctx, b"edit_posts", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to edit posts.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("metaWeblog.getRecentPosts"), args.clone()],
    );

    let posts_list = match wp_get_recent_posts(ctx, &Value::Array(query), true) {
        Ok(Value::Array(arr)) => arr,
        Ok(_) => PhpArray::new(),
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if posts_list.is_empty() {
        return CallOutcome::Value(Value::Array(PhpArray::new()));
    }

    let mut recent_posts = PhpArray::new();
    let mut out_idx = 0_i64;
    for (_, entry) in posts_list.iter() {
        let entry_id = match entry {
            Value::Array(map)
            | Value::Object {
                properties: map, ..
            } => map.get(&key("ID")).map_or(0, Value::to_int),
            _ => 0,
        };
        if entry_id <= 0 {
            continue;
        }
        match current_user_can(ctx, b"edit_post", &[Value::Int(entry_id)]) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        }
        let Some(row) = (match get_post_row(ctx, entry_id) {
            Ok(r) => r,
            Err(e) => return CallOutcome::Unsupported(e),
        }) else {
            continue;
        };
        match build_mw_post_struct(ctx, &row, true) {
            Ok(item) => {
                recent_posts.insert(Key::Int(out_idx), item);
                out_idx += 1;
            }
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }

    CallOutcome::Value(Value::Array(recent_posts))
}

/// Build the 4-key Blogger post struct shared by `blogger.getPost` and `blogger.getRecentPosts`.
fn build_blogger_post_struct(ctx: &mut Ctx, row: &Row) -> Result<Value, String> {
    let post_id = row_int(row, "ID");
    let cat_ids = get_post_category_ids(ctx, post_id)?;
    let categories: Vec<String> = cat_ids.iter().map(i64::to_string).collect();
    let categories_str = categories.join(",");

    let title = wp_unslash(Value::String(row_field(row, "post_title"))).to_string_bytes();
    let body = wp_unslash(Value::String(row_field(row, "post_content"))).to_string_bytes();
    let mut content = Vec::with_capacity(title.len() + categories_str.len() + body.len() + 40);
    content.extend_from_slice(b"<title>");
    content.extend_from_slice(&title);
    content.extend_from_slice(b"</title><category>");
    content.extend_from_slice(categories_str.as_bytes());
    content.extend_from_slice(b"</category>");
    content.extend_from_slice(&body);

    let date_created = convert_date(ctx, &row_field(row, "post_date"))?;

    let mut out = PhpArray::new();
    out.insert(key("userid"), Value::String(row_field(row, "post_author")));
    out.insert(key("dateCreated"), date_created);
    out.insert(key("content"), Value::String(content));
    out.insert(
        key("postid"),
        Value::String(post_id.to_string().into_bytes()),
    );
    Ok(Value::Array(out))
}

/// `wp_xmlrpc_server::blogger_getPost( $args )`.
pub fn blogger_get_post(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let post_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(1)).map_or(0, Value::to_int),
        _ => 0,
    };
    let (username, password) = extract_credentials(&args, 2, 3);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    let post_data = match get_post_row(ctx, post_id) {
        Ok(Some(row)) => row,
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

    do_action(ctx, "xmlrpc_call", &[text("blogger.getPost"), args.clone()]);

    match build_blogger_post_struct(ctx, &post_data) {
        Ok(v) => CallOutcome::Value(v),
        Err(e) => CallOutcome::Unsupported(e),
    }
}

/// `wp_xmlrpc_server::blogger_getRecentPosts( $args )`.
pub fn blogger_get_recent_posts(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 2, 3);
    let mut query = PhpArray::new();
    if let Value::Array(arr) = &args
        && let Some(num) = arr.get(&Key::Int(4))
    {
        query.insert(
            key("numberposts"),
            Value::Int(num.to_int().saturating_abs()),
        );
    }

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match current_user_can(ctx, b"edit_posts", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to edit posts.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("blogger.getRecentPosts"), args.clone()],
    );

    let posts_list = match wp_get_recent_posts(ctx, &Value::Array(query), true) {
        Ok(Value::Array(arr)) => arr,
        Ok(_) => PhpArray::new(),
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if posts_list.is_empty() {
        let err = IxrError::new(
            500,
            "No posts found or an error occurred while retrieving posts.",
        );
        server.error = Some(err.clone());
        return CallOutcome::Fault(err);
    }

    let mut recent_posts = PhpArray::new();
    let mut out_idx = 0_i64;
    for (_, entry) in posts_list.iter() {
        let entry_id = match entry {
            Value::Array(map)
            | Value::Object {
                properties: map, ..
            } => map.get(&key("ID")).map_or(0, Value::to_int),
            _ => 0,
        };
        if entry_id <= 0 {
            continue;
        }
        match current_user_can(ctx, b"edit_post", &[Value::Int(entry_id)]) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        }
        let Some(row) = (match get_post_row(ctx, entry_id) {
            Ok(r) => r,
            Err(e) => return CallOutcome::Unsupported(e),
        }) else {
            continue;
        };
        match build_blogger_post_struct(ctx, &row) {
            Ok(item) => {
                recent_posts.insert(Key::Int(out_idx), item);
                out_idx += 1;
            }
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }

    CallOutcome::Value(Value::Array(recent_posts))
}

/// `wp_xmlrpc_server::blogger_getTemplate( $args )` (deprecated 3.5.0).
#[allow(dead_code)]
pub fn blogger_get_template(_args: &Value) -> IxrError {
    IxrError::new(403, "Sorry, this method is not supported.")
}

/// `wp_xmlrpc_server::blogger_setTemplate( $args )` (deprecated 3.5.0).
#[allow(dead_code)]
pub fn blogger_set_template(_args: &Value) -> IxrError {
    IxrError::new(403, "Sorry, this method is not supported.")
}

/// `wp_xmlrpc_server::blogger_newPost( $args )`.
pub fn blogger_new_post(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 2, 3);
    let (content, publish) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(4))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
            arr.get(&Key::Int(5)).is_some_and(Value::to_bool),
        ),
        _ => (Vec::new(), false),
    };

    let user_id = match server.login(ctx, &username, &password) {
        Ok(id) => id,
        Err(fail) => return fail.into_outcome(),
    };

    do_action(ctx, "xmlrpc_call", &[text("blogger.newPost"), args.clone()]);

    let post_type_obj = match wprs_rest::post_type_object(ctx, "post") {
        Ok(Some(obj)) => obj,
        Ok(None) => return CallOutcome::Fault(IxrError::new(401, "Invalid post type.")),
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    let create_cap = types::post_type_cap_bytes(&post_type_obj, "create_posts");
    let cap = if publish {
        b"publish_posts".as_slice()
    } else {
        b"edit_posts".as_slice()
    };
    let can_create = match current_user_can(ctx, &create_cap, &[]) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    let can_cap = match current_user_can(ctx, cap, &[]) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    if !can_create || !can_cap {
        return CallOutcome::Fault(IxrError::new(
            401,
            "Sorry, you are not allowed to post on this site.",
        ));
    }

    let post_status = if publish { "publish" } else { "draft" };
    let post_title =
        wp_unslash(Value::String(xmlrpc_getposttitle(&content, b""))).to_string_bytes();
    let post_category = xmlrpc_getpostcategory(&content, &Value::Null);
    let post_content_slashed = xmlrpc_removepostdata(&content);
    let post_content = wp_unslash(Value::String(post_content_slashed.clone())).to_string_bytes();

    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let post_date_gmt = wprs_php::date::gmdate_mysql(now).into_bytes();
    let zone = match site_zone(ctx) {
        Ok(z) => z,
        Err(e) => return CallOutcome::Unsupported(e),
    };
    let post_date = get_date_from_gmt(&post_date_gmt, "Y-m-d H:i:s", zone)
        .unwrap_or_else(|| post_date_gmt.clone());

    let mut save_arr = PhpArray::new();
    save_arr.insert(key("post_author"), Value::Int(user_id as i64));
    save_arr.insert(key("post_date"), Value::String(post_date));
    save_arr.insert(key("post_date_gmt"), Value::String(post_date_gmt));
    save_arr.insert(key("post_content"), Value::String(post_content));
    save_arr.insert(key("post_title"), Value::String(post_title));
    if let Value::Array(cats) = post_category
        && !cats.is_empty()
    {
        save_arr.insert(key("post_category"), Value::Array(cats));
    }
    save_arr.insert(key("post_status"), text(post_status));

    let post_id = match wp_save_post_array(ctx, &save_arr, false) {
        Ok(Ok(id)) if id > 0 => id,
        Ok(Ok(_)) | Ok(Err(_)) => {
            // blogger_newPost calls wp_insert_post($post_data) without $wp_error=true,
            // so empty_content / invalid_date return 0 -> 'Sorry, the post could not be created.'
            return CallOutcome::Fault(IxrError::new(500, "Sorry, the post could not be created."));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if let Err(e) = attach_uploads(ctx, post_id, &post_content_slashed) {
        return CallOutcome::Unsupported(e);
    }

    do_action(
        ctx,
        "xmlrpc_call_success_blogger_newPost",
        &[Value::Int(post_id), args],
    );

    CallOutcome::Value(Value::Int(post_id))
}

/// `wp_xmlrpc_server::blogger_editPost( $args )`.
pub fn blogger_edit_post(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 2, 3);
    let (post_id, content, publish) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(1)).map_or(0, Value::to_int),
            arr.get(&Key::Int(4))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
            arr.get(&Key::Int(5)).is_some_and(Value::to_bool),
        ),
        _ => (0, Vec::new(), false),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("blogger.editPost"), args.clone()],
    );

    let actual_post = match get_post_row(ctx, post_id) {
        Ok(Some(row)) if row_field(&row, "post_type") == b"post" => row,
        Ok(_) => return CallOutcome::Fault(IxrError::new(404, "Sorry, no such post.")),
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

    if (publish || row_field(&actual_post, "post_status") == b"publish")
        && !match current_user_can(ctx, b"publish_posts", &[]) {
            Ok(v) => v,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        }
    {
        return CallOutcome::Fault(IxrError::new(
            401,
            "Sorry, you are not allowed to publish this post.",
        ));
    }

    let actual_id = row_int(&actual_post, "ID");
    let post_content_slashed = xmlrpc_removepostdata(&content);
    let post_content = wp_unslash(Value::String(post_content_slashed.clone())).to_string_bytes();
    let post_title =
        wp_unslash(Value::String(xmlrpc_getposttitle(&content, b""))).to_string_bytes();
    let post_category = xmlrpc_getpostcategory(&content, &Value::Null);
    let post_status = if publish { "publish" } else { "draft" };

    let mut save_arr = PhpArray::new();
    save_arr.insert(key("ID"), Value::Int(actual_id));
    save_arr.insert(key("post_content"), Value::String(post_content));
    save_arr.insert(key("post_title"), Value::String(post_title));
    if let Value::Array(cats) = post_category
        && !cats.is_empty()
    {
        save_arr.insert(key("post_category"), Value::Array(cats));
    }
    save_arr.insert(
        key("post_excerpt"),
        Value::String(row_field(&actual_post, "post_excerpt")),
    );
    save_arr.insert(key("post_status"), text(post_status));

    match wp_save_post_array(ctx, &save_arr, true) {
        Ok(Ok(id)) if id > 0 => {}
        Ok(Ok(_)) | Ok(Err(_)) => {
            return CallOutcome::Fault(IxrError::new(500, "Sorry, the post could not be updated."));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    if let Err(e) = attach_uploads(ctx, actual_id, &post_content_slashed) {
        return CallOutcome::Unsupported(e);
    }

    do_action(
        ctx,
        "xmlrpc_call_success_blogger_editPost",
        &[Value::Int(post_id), args],
    );

    CallOutcome::Value(Value::Bool(true))
}

/// `wp_xmlrpc_server::blogger_deletePost( $args )` (also `metaWeblog.deletePost`).
pub fn blogger_delete_post(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let post_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(1)).map_or(0, Value::to_int),
        _ => 0,
    };
    let (username, password) = extract_credentials(&args, 2, 3);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("blogger.deletePost"), args.clone()],
    );

    match get_post_row(ctx, post_id) {
        Ok(Some(row)) if row_field(&row, "post_type") == b"post" => {}
        Ok(_) => return CallOutcome::Fault(IxrError::new(404, "Sorry, no such post.")),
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
        Ok(true) => {
            do_action(
                ctx,
                "xmlrpc_call_success_blogger_deletePost",
                &[Value::Int(post_id), args],
            );
            CallOutcome::Value(Value::Bool(true))
        }
        Ok(false) => {
            CallOutcome::Fault(IxrError::new(500, "Sorry, the post could not be deleted."))
        }
        Err(e) => CallOutcome::Unsupported(format!("{e:?}")),
    }
}

/// `wp_xmlrpc_server::mt_getRecentPostTitles( $args )`.
pub fn mt_get_recent_post_titles(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let mut query = PhpArray::new();
    if let Value::Array(arr) = &args
        && let Some(num) = arr.get(&Key::Int(3))
    {
        query.insert(
            key("numberposts"),
            Value::Int(num.to_int().saturating_abs()),
        );
    }

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("mt.getRecentPostTitles"), args.clone()],
    );

    let posts_list = match wp_get_recent_posts(ctx, &Value::Array(query), true) {
        Ok(Value::Array(arr)) => arr,
        Ok(_) => PhpArray::new(),
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if posts_list.is_empty() {
        let err = IxrError::new(
            500,
            "No posts found or an error occurred while retrieving posts.",
        );
        server.error = Some(err.clone());
        return CallOutcome::Fault(err);
    }

    let mut recent_posts = PhpArray::new();
    let mut out_idx = 0_i64;
    for (_, entry) in posts_list.iter() {
        let entry_id = match entry {
            Value::Array(map)
            | Value::Object {
                properties: map, ..
            } => map.get(&key("ID")).map_or(0, Value::to_int),
            _ => 0,
        };
        if entry_id <= 0 {
            continue;
        }
        match current_user_can(ctx, b"edit_post", &[Value::Int(entry_id)]) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        }
        let Some(row) = (match get_post_row(ctx, entry_id) {
            Ok(r) => r,
            Err(e) => return CallOutcome::Unsupported(e),
        }) else {
            continue;
        };

        let post_date_raw = row_field(&row, "post_date");
        let post_date_gmt_raw = row_field(&row, "post_date_gmt");
        let post_date = match convert_date(ctx, &post_date_raw) {
            Ok(d) => d,
            Err(e) => return CallOutcome::Unsupported(e),
        };
        let post_date_gmt = match convert_date_gmt(ctx, &post_date_gmt_raw, &post_date_raw) {
            Ok(d) => d,
            Err(e) => return CallOutcome::Unsupported(e),
        };

        let mut item = PhpArray::new();
        item.insert(key("dateCreated"), post_date);
        item.insert(key("userid"), Value::String(row_field(&row, "post_author")));
        item.insert(
            key("postid"),
            Value::String(entry_id.to_string().into_bytes()),
        );
        item.insert(key("title"), Value::String(row_field(&row, "post_title")));
        item.insert(
            key("post_status"),
            Value::String(row_field(&row, "post_status")),
        );
        item.insert(key("date_created_gmt"), post_date_gmt);

        recent_posts.insert(Key::Int(out_idx), Value::Array(item));
        out_idx += 1;
    }

    CallOutcome::Value(Value::Array(recent_posts))
}

/// `wp_xmlrpc_server::mt_getPostCategories( $args )`.
pub fn mt_get_post_categories(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let post_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(0)).map_or(0, Value::to_int),
        _ => 0,
    };
    let (username, password) = extract_credentials(&args, 1, 2);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match get_post_row(ctx, post_id) {
        Ok(Some(_)) => {}
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    }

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

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("mt.getPostCategories"), args.clone()],
    );

    let cat_ids = match get_post_category_ids(ctx, post_id) {
        Ok(ids) => ids,
        Err(e) => return CallOutcome::Unsupported(e),
    };

    let mut categories = PhpArray::new();
    let mut is_primary = true;
    for (idx, cid) in (0_i64..).zip(cat_ids) {
        let name = match get_cat_name(ctx, cid) {
            Ok(n) => n,
            Err(e) => return CallOutcome::Unsupported(e),
        };
        let mut item = PhpArray::new();
        item.insert(key("categoryName"), Value::String(name));
        item.insert(
            key("categoryId"),
            Value::String(cid.to_string().into_bytes()),
        );
        item.insert(key("isPrimary"), Value::Bool(is_primary));
        is_primary = false;
        categories.insert(Key::Int(idx), Value::Array(item));
    }

    CallOutcome::Value(Value::Array(categories))
}

/// `wp_xmlrpc_server::mt_setPostCategories( $args )`.
pub fn mt_set_post_categories(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (post_id, categories_val) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(0)).map_or(0, Value::to_int),
            arr.get(&Key::Int(3))
                .cloned()
                .unwrap_or_else(|| Value::Array(PhpArray::new())),
        ),
        _ => (0, Value::Array(PhpArray::new())),
    };
    let (username, password) = extract_credentials(&args, 1, 2);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("mt.setPostCategories"), args.clone()],
    );

    match get_post_row(ctx, post_id) {
        Ok(Some(_)) => {}
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    }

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

    let mut cat_ids = PhpArray::new();
    if let Value::Array(list) = categories_val {
        for (idx, (_, cat)) in (0_i64..).zip(list.iter()) {
            if let Value::Array(map) = cat
                && let Some(cid) = map.get(&key("categoryId"))
            {
                cat_ids.insert(Key::Int(idx), cid.clone());
            }
        }
    }

    if let Err(e) = wp_set_post_categories(ctx, &Value::Int(post_id), &Value::Array(cat_ids), false)
    {
        return CallOutcome::Unsupported(format!("{e:?}"));
    }

    CallOutcome::Value(Value::Bool(true))
}

/// `wp_xmlrpc_server::mt_getTrackbackPings( $post_id )`.
pub fn mt_get_trackback_pings(
    _server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    args: Value,
) -> CallOutcome {
    do_action(
        ctx,
        "xmlrpc_call",
        &[text("mt.getTrackbackPings"), args.clone()],
    );

    let post_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(0)).map_or(0, Value::to_int),
        other => other.to_int(),
    };

    let post_row = match get_post_row(ctx, post_id) {
        Ok(Some(row)) => row,
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Sorry, no such post.")),
        Err(e) => return CallOutcome::Unsupported(e),
    };
    if row_field(&post_row, "post_status") != b"publish"
        || !row_field(&post_row, "post_password").is_empty()
    {
        return CallOutcome::Fault(IxrError::new(404, "Sorry, no such post."));
    }

    let prefix = ctx.table_prefix();
    let comments = match ctx.query_rows(&format!(
        "SELECT comment_author_url, comment_content, comment_author_IP, comment_type \
         FROM {prefix}comments WHERE comment_post_ID = {post_id} AND comment_approved = '1'"
    )) {
        Ok(rows) => rows,
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    };

    let mut trackback_pings = PhpArray::new();
    let mut out_idx = 0_i64;
    for comment in comments {
        if row_field(&comment, "comment_type") != b"trackback" {
            continue;
        }
        let content = row_field(&comment, "comment_content");
        let title = extract_trackback_title(&content);
        let mut item = PhpArray::new();
        item.insert(key("pingTitle"), Value::String(title));
        item.insert(
            key("pingURL"),
            Value::String(row_field(&comment, "comment_author_url")),
        );
        item.insert(
            key("pingIP"),
            Value::String(row_field(&comment, "comment_author_IP")),
        );
        trackback_pings.insert(Key::Int(out_idx), Value::Array(item));
        out_idx += 1;
    }

    CallOutcome::Value(Value::Array(trackback_pings))
}

/// `wp_xmlrpc_server::mt_publishPost( $args )`.
pub fn mt_publish_post(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let post_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(0)).map_or(0, Value::to_int),
        _ => 0,
    };
    let (username, password) = extract_credentials(&args, 1, 2);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("mt.publishPost"), args.clone()]);

    match get_post_row(ctx, post_id) {
        Ok(Some(_)) => {}
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    }

    let can_publish = match current_user_can(ctx, b"publish_posts", &[]) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    let can_edit = match current_user_can(ctx, b"edit_post", &[Value::Int(post_id)]) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    if !can_publish || !can_edit {
        return CallOutcome::Fault(IxrError::new(
            401,
            "Sorry, you are not allowed to publish this post.",
        ));
    }

    let cat_ids = match get_post_category_ids(ctx, post_id) {
        Ok(ids) => ids,
        Err(e) => return CallOutcome::Unsupported(e),
    };

    let mut save_arr = PhpArray::new();
    save_arr.insert(key("ID"), Value::Int(post_id));
    save_arr.insert(key("post_status"), text("publish"));
    if !cat_ids.is_empty() {
        let mut cat_arr = PhpArray::new();
        for (idx, cid) in (0_i64..).zip(cat_ids) {
            cat_arr.insert(Key::Int(idx), Value::Int(cid));
        }
        save_arr.insert(key("post_category"), Value::Array(cat_arr));
    }

    match wp_save_post_array(ctx, &save_arr, true) {
        Ok(Ok(id)) => CallOutcome::Value(Value::Int(id)),
        Ok(Err(_)) => CallOutcome::Value(Value::Int(0)),
        Err(e) => CallOutcome::Unsupported(format!("{e:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deprecated_blogger_templates_return_403() {
        let empty = Value::Array(PhpArray::new());
        let get_err = blogger_get_template(&empty);
        assert_eq!(get_err.code, 403);
        assert_eq!(get_err.message, b"Sorry, this method is not supported.");
        let set_err = blogger_set_template(&empty);
        assert_eq!(set_err.code, 403);
        assert_eq!(set_err.message, b"Sorry, this method is not supported.");
    }

    #[test]
    fn trackback_title_extraction_matches_php_substr() {
        assert_eq!(
            extract_trackback_title(b"<strong>Hello Trackback</strong>\n\nExcerpt here."),
            b"Hello Trackback"
        );
        assert_eq!(extract_trackback_title(b"short"), b"");
        assert_eq!(
            extract_trackback_title(b"<strong>No closing tag here!"),
            b"No closing t"
        );
    }

    #[test]
    fn php_is_numeric_handles_common_inputs() {
        assert!(php_is_numeric(&Value::Int(1)));
        assert!(php_is_numeric(&Value::Float(1.5)));
        assert!(php_is_numeric(&text("0")));
        assert!(php_is_numeric(&text(" 1 ")));
        assert!(php_is_numeric(&text("-2.5e3")));
        assert!(!php_is_numeric(&text("open")));
        assert!(!php_is_numeric(&text("closed")));
        assert!(!php_is_numeric(&text("")));
    }
}
