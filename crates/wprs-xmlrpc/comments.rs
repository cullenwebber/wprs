//! XML-RPC comment methods:
//! `_prepare_comment`, `wp_getComment`, `wp_getComments`, `wp_deleteComment`,
//! `wp_editComment`, `wp_newComment`, `wp_getCommentCount`.

use super::ixr_server::{CallOutcome, IxrError, convert_date_gmt, key, site_zone, text};
use super::server::{WpXmlrpcServer, extract_credentials};
use super::types;
use wprs_auth::capabilities::current_user_can;
use wprs_feeds::content::{get_the_title, post_password_required};
use wprs_feeds::rss2::comments_open;
use wprs_formatting::deep::wp_unslash;
use wprs_formatting::email::is_email;
use wprs_formatting::time::get_date_from_gmt;
use wprs_hooks::{apply_filters, do_action};
use wprs_http_client::ixr_classes::date_get_iso;
use wprs_model::comment_api::get_comment_statuses;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{QueryContext, Row};
use wprs_rest::delete_or_trash_comment;
use wprs_rest::oembed::url_to_postid;
use wprs_runtime::Ctx;
use wprs_runtime::comment_post::{
    AdminCommentUpdate, insert_admin_reply, update_admin_comment_rows,
};
use wprs_theme::comment_tags::get_comment_count;
use wprs_theme::comments::comment_link;

fn row_field(row: &Row, col: &str) -> Vec<u8> {
    row.iter()
        .find(|(k, _)| k == col)
        .and_then(|(_, v)| v.clone())
        .unwrap_or_default()
}

fn row_int(row: &Row, col: &str) -> i64 {
    Value::String(row_field(row, col)).to_int()
}

fn php_trim_bytes(bytes: &[u8]) -> &[u8] {
    wprs_auth::pluggable::php_trim(bytes)
}

fn rtrim_byte(bytes: &[u8], ch: u8) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == ch {
        end -= 1;
    }
    &bytes[..end]
}

fn php_empty_val(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) | Value::Int(0) => true,
        Value::Float(f) => *f == 0.0,
        Value::String(s) => s.is_empty() || s == b"0",
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

fn get_comment_row(ctx: &mut Ctx, comment_id: i64) -> Result<Option<Row>, String> {
    if comment_id <= 0 {
        return Ok(None);
    }
    wprs_query::cache::get_comment(ctx, comment_id).map_err(|e| format!("{e:?}"))
}

fn get_post_row(ctx: &mut Ctx, post_id: i64) -> Result<Option<Row>, String> {
    if post_id <= 0 {
        return Ok(None);
    }
    wprs_query::cache::get_post(ctx, post_id).map_err(|e| format!("{e:?}"))
}

/// `wp_xmlrpc_server::_prepare_comment( $comment )`.
pub fn prepare_comment(ctx: &mut Ctx, comment: &Row) -> Result<Value, String> {
    let comment_date = row_field(comment, "comment_date");
    let comment_date_gmt = row_field(comment, "comment_date_gmt");
    let date_gmt = convert_date_gmt(ctx, &comment_date_gmt, &comment_date)?;

    let approved = row_field(comment, "comment_approved");
    let comment_status = match approved.as_slice() {
        b"0" => b"hold".to_vec(),
        b"spam" => b"spam".to_vec(),
        b"1" => b"approve".to_vec(),
        _ => approved,
    };

    let link = comment_link(ctx, comment).map_err(|e| format!("{e:?}"))?;
    let post_id = row_int(comment, "comment_post_ID");
    let post_title = match get_post_row(ctx, post_id)? {
        Some(post) => get_the_title(ctx, &post).map_err(|e| e.to_string())?,
        None => Vec::new(),
    };

    let mut out = PhpArray::new();
    out.insert(key("date_created_gmt"), date_gmt);
    out.insert(key("user_id"), Value::String(row_field(comment, "user_id")));
    out.insert(
        key("comment_id"),
        Value::String(row_field(comment, "comment_ID")),
    );
    out.insert(
        key("parent"),
        Value::String(row_field(comment, "comment_parent")),
    );
    out.insert(key("status"), Value::String(comment_status));
    out.insert(
        key("content"),
        Value::String(row_field(comment, "comment_content")),
    );
    out.insert(key("link"), Value::String(link));
    out.insert(
        key("post_id"),
        Value::String(row_field(comment, "comment_post_ID")),
    );
    out.insert(key("post_title"), Value::String(post_title));
    out.insert(
        key("author"),
        Value::String(row_field(comment, "comment_author")),
    );
    out.insert(
        key("author_url"),
        Value::String(row_field(comment, "comment_author_url")),
    );
    let can_moderate =
        current_user_can(ctx, b"moderate_comments", &[]).map_err(|e| format!("{e:?}"))?;
    out.insert(
        key("author_email"),
        Value::String(if can_moderate {
            row_field(comment, "comment_author_email")
        } else {
            Vec::new()
        }),
    );
    out.insert(
        key("author_ip"),
        Value::String(if can_moderate {
            row_field(comment, "comment_author_IP")
        } else {
            Vec::new()
        }),
    );
    out.insert(
        key("type"),
        Value::String(row_field(comment, "comment_type")),
    );
    let mut comment_arr = PhpArray::new();
    for (k, v) in comment {
        comment_arr.insert(key(k), Value::String(v.clone().unwrap_or_default()));
    }
    Ok(apply_filters(
        ctx,
        "xmlrpc_prepare_comment",
        Value::Array(out),
        &[Value::Array(comment_arr)],
    ))
}

/// `wp_xmlrpc_server::wp_getComment( $args )`.
pub fn wp_get_comment(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let comment_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(3)).map_or(0, Value::to_int),
        _ => 0,
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.getComment"), args.clone()]);

    let comment = match get_comment_row(ctx, comment_id) {
        Ok(Some(c)) => c,
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid comment ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    match current_user_can(ctx, b"edit_comment", &[Value::Int(comment_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, you are not allowed to moderate or edit this comment.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    match prepare_comment(ctx, &comment) {
        Ok(val) => CallOutcome::Value(val),
        Err(e) => CallOutcome::Unsupported(e),
    }
}

fn check_get_comments_access<C: wprs_auth::capabilities::CapabilityContext>(
    ctx: &mut C,
) -> Result<(), IxrError> {
    match current_user_can(ctx, b"edit_posts", &[]) {
        Ok(true) => Ok(()),
        Ok(false) => Err(IxrError::new(
            401,
            "Sorry, you are not allowed to view comments.",
        )),
        Err(_) => Err(IxrError::new(
            401,
            "Sorry, you are not allowed to view comments.",
        )),
    }
}

fn can_read_comment_for_list<C: wprs_auth::capabilities::CapabilityContext>(
    ctx: &mut C,
    comment_id: i64,
    post_id: i64,
    post_exists: bool,
    post_has_password: bool,
    can_moderate: bool,
) -> Result<bool, String> {
    if current_user_can(ctx, b"edit_comment", &[Value::Int(comment_id)])
        .map_err(|e| format!("{e:?}"))?
    {
        return Ok(true);
    }
    if post_id <= 0 {
        return Ok(can_moderate);
    }
    if !post_exists {
        return Ok(false);
    }
    if post_has_password {
        current_user_can(ctx, b"edit_post", &[Value::Int(post_id)]).map_err(|e| format!("{e:?}"))
    } else {
        current_user_can(ctx, b"read_post", &[Value::Int(post_id)]).map_err(|e| format!("{e:?}"))
    }
}

/// `wp_xmlrpc_server::wp_getComments( $args )`.
pub fn wp_get_comments(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let struct_arr = match &args {
        Value::Array(arr) => match arr.get(&Key::Int(3)) {
            Some(Value::Array(m)) => m.clone(),
            _ => PhpArray::new(),
        },
        _ => PhpArray::new(),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.getComments"), args.clone()]);

    if let Err(err) = check_get_comments_access(ctx) {
        return CallOutcome::Fault(err);
    }

    let status = struct_arr
        .get(&key("status"))
        .filter(|v| !matches!(v, Value::Null))
        .map(Value::to_string_bytes)
        .unwrap_or_default();

    let can_moderate = match current_user_can(ctx, b"moderate_comments", &[]) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    if !can_moderate && status != b"approve" {
        return CallOutcome::Fault(IxrError::new(401, "Invalid comment status."));
    }

    let post_id = struct_arr
        .get(&key("post_id"))
        .filter(|v| !matches!(v, Value::Null))
        .map(|v| v.to_int().saturating_abs());

    let post_type = if let Some(pt_val) = struct_arr
        .get(&key("post_type"))
        .filter(|v| !matches!(v, Value::Null))
    {
        let pt_bytes = pt_val.to_string_bytes();
        let pt_name = String::from_utf8_lossy(&pt_bytes).into_owned();
        let exists = match wprs_rest::post_type_object(ctx, &pt_name) {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        };
        let supports = if exists {
            match types::post_type_supports_feature(ctx, &pt_name, "comments") {
                Ok(v) => v,
                Err(e) => return CallOutcome::Unsupported(e),
            }
        } else {
            false
        };
        if !exists || !supports {
            return CallOutcome::Fault(IxrError::new(404, "Invalid post type."));
        }
        Some(pt_name)
    } else {
        None
    };

    let offset = struct_arr
        .get(&key("offset"))
        .filter(|v| !matches!(v, Value::Null))
        .map_or(0, |v| v.to_int().saturating_abs());
    let number = struct_arr
        .get(&key("number"))
        .filter(|v| !matches!(v, Value::Null))
        .map_or(10, |v| v.to_int().saturating_abs());

    // Build WP_Comment_Query SQL matching get_comments().
    let prefix = ctx.table_prefix();
    let c_tbl = format!("{prefix}comments");
    let p_tbl = format!("{prefix}posts");

    let mut join = String::new();
    let mut clauses: Vec<String> = Vec::new();

    match status.as_slice() {
        b"any" => {}
        b"hold" => clauses.push(format!("{c_tbl}.comment_approved = '0'")),
        b"approve" => clauses.push(format!("{c_tbl}.comment_approved = '1'")),
        b"all" | b"" => clauses.push(format!(
            "( {c_tbl}.comment_approved = '0' OR {c_tbl}.comment_approved = '1' )"
        )),
        other => {
            let esc = String::from_utf8_lossy(&wprs_db::esc_sql(other)).into_owned();
            clauses.push(format!("{c_tbl}.comment_approved = '{esc}'"));
        }
    }

    // WP_Comment_Query excludes 'note' unless explicitly requested.
    clauses.push(format!("{c_tbl}.comment_type != 'note'"));

    if let Some(pid) = post_id
        && pid != 0
    {
        clauses.push(format!("{c_tbl}.comment_post_ID = {pid}"));
    }

    if let Some(pt) = &post_type {
        join = format!("JOIN {p_tbl} ON {p_tbl}.ID = {c_tbl}.comment_post_ID");
        let esc = String::from_utf8_lossy(&wprs_db::esc_sql(pt.as_bytes())).into_owned();
        clauses.push(format!("{p_tbl}.post_type = '{esc}'"));
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };

    let limit_sql = if number > 0 {
        format!("LIMIT {offset},{number}")
    } else {
        String::new()
    };

    let sql = format!(
        "SELECT {c_tbl}.* FROM {c_tbl} {join} {where_sql} \
         ORDER BY {c_tbl}.comment_date_gmt DESC {limit_sql}"
    );
    let rows = match ctx.query_rows(&sql) {
        Ok(r) => r,
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    };

    let mut out = PhpArray::new();
    let mut out_idx = 0i64;
    for row in rows {
        let cid = row_int(&row, "comment_ID");
        let cid_post_id = row_int(&row, "comment_post_ID");
        let (post_exists, post_has_password) = if cid_post_id > 0 {
            match get_post_row(ctx, cid_post_id) {
                Ok(Some(post)) => (true, !row_field(&post, "post_password").is_empty()),
                Ok(None) => (false, false),
                Err(e) => return CallOutcome::Unsupported(e),
            }
        } else {
            (false, false)
        };
        match can_read_comment_for_list(
            ctx,
            cid,
            cid_post_id,
            post_exists,
            post_has_password,
            can_moderate,
        ) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => return CallOutcome::Unsupported(e),
        }
        match prepare_comment(ctx, &row) {
            Ok(prepared) => {
                out.insert(Key::Int(out_idx), prepared);
                out_idx += 1;
            }
            Err(e) => return CallOutcome::Unsupported(e),
        }
    }
    CallOutcome::Value(Value::Array(out))
}

/// `wp_xmlrpc_server::wp_deleteComment( $args )`.
pub fn wp_delete_comment(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let comment_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(3)).map_or(0, Value::to_int),
        _ => 0,
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match get_comment_row(ctx, comment_id) {
        Ok(Some(_)) => {}
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid comment ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    }

    match current_user_can(ctx, b"edit_comment", &[Value::Int(comment_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, you are not allowed to delete this comment.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("wp.deleteComment"), args.clone()],
    );

    match delete_or_trash_comment(ctx, comment_id) {
        Ok(true) => {
            do_action(
                ctx,
                "xmlrpc_call_success_wp_deleteComment",
                &[Value::Int(comment_id), args],
            );
            CallOutcome::Value(Value::Bool(true))
        }
        Ok(false) => CallOutcome::Value(Value::Bool(false)),
        Err(e) => CallOutcome::Unsupported(format!("{e:?}")),
    }
}

/// `wp_xmlrpc_server::wp_editComment( $args )`.
pub fn wp_edit_comment(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (comment_id, content_struct) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(3)).map_or(0, Value::to_int),
            match arr.get(&Key::Int(4)) {
                Some(Value::Array(m)) => m.clone(),
                _ => PhpArray::new(),
            },
        ),
        _ => (0, PhpArray::new()),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match get_comment_row(ctx, comment_id) {
        Ok(Some(_)) => {}
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid comment ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    }

    match current_user_can(ctx, b"edit_comment", &[Value::Int(comment_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, you are not allowed to moderate or edit this comment.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.editComment"), args.clone()]);

    let mut update = AdminCommentUpdate {
        id: comment_id,
        post_id: None,
        author: None,
        email: None,
        url: None,
        content: None,
        approved: None,
        parent: None,
        date: None,
    };

    if let Some(status_val) = content_struct.get(&key("status"))
        && !matches!(status_val, Value::Null)
    {
        let status_bytes = status_val.to_string_bytes();
        let valid_statuses = get_comment_statuses();
        let ok = valid_statuses.iter().any(|(k, _)| match k {
            Key::String(s) => s.as_slice() == status_bytes.as_slice(),
            _ => false,
        });
        if !ok {
            return CallOutcome::Fault(IxrError::new(401, "Invalid comment status."));
        }
        update.approved = Some(status_bytes);
    }

    if let Some(date_val) = content_struct.get(&key("date_created_gmt"))
        && !php_empty_val(date_val)
    {
        let iso = date_get_iso(date_val);
        let mut date_created = rtrim_byte(&iso, b'Z').to_vec();
        date_created.push(b'Z');
        let zone = match site_zone(ctx) {
            Ok(z) => z,
            Err(e) => return CallOutcome::Unsupported(e),
        };
        let local_date = get_date_from_gmt(&date_created, "Y-m-d H:i:s", zone).unwrap_or_default();
        update.date = Some(local_date);
    }

    if let Some(v) = content_struct.get(&key("content"))
        && !matches!(v, Value::Null)
    {
        update.content = Some(v.to_string_bytes());
    }
    if let Some(v) = content_struct.get(&key("author"))
        && !matches!(v, Value::Null)
    {
        update.author = Some(v.to_string_bytes());
    }
    if let Some(v) = content_struct.get(&key("author_url"))
        && !matches!(v, Value::Null)
    {
        update.url = Some(v.to_string_bytes());
    }
    if let Some(v) = content_struct.get(&key("author_email"))
        && !matches!(v, Value::Null)
    {
        update.email = Some(v.to_string_bytes());
    }

    match update_admin_comment_rows(ctx, &update) {
        Ok(0) => CallOutcome::Fault(IxrError::new(
            500,
            "Sorry, the comment could not be updated.",
        )),
        Ok(_) => {
            do_action(
                ctx,
                "xmlrpc_call_success_wp_editComment",
                &[Value::Int(comment_id), args],
            );
            CallOutcome::Value(Value::Bool(true))
        }
        Err(e) => CallOutcome::Unsupported(e),
    }
}

/// `wp_xmlrpc_server::wp_newComment( $args )`.
pub fn wp_new_comment(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (post_arg, content_struct) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(3)).cloned().unwrap_or(Value::Null),
            match arr.get(&Key::Int(4)) {
                Some(Value::Array(m)) => m.clone(),
                _ => PhpArray::new(),
            },
        ),
        _ => (Value::Null, PhpArray::new()),
    };

    let allow_anon = apply_filters(
        ctx,
        "xmlrpc_allow_anonymous_comments",
        Value::Bool(false),
        &[],
    )
    .to_bool();

    let logged_in_uid = match server.login(ctx, &username, &password) {
        Ok(uid) => Some(uid),
        Err(super::server::LoginFailure::Unsupported(e)) => return CallOutcome::Unsupported(e),
        Err(super::server::LoginFailure::Fault(err)) => {
            let reg_required = match wprs_options::get(ctx, "comment_registration", None) {
                Ok(v) => v.to_bool(),
                Err(e) => return CallOutcome::Unsupported(e.to_string()),
            };
            if allow_anon && reg_required {
                return CallOutcome::Fault(IxrError::new(
                    403,
                    "Sorry, you must be logged in to comment.",
                ));
            } else if !allow_anon {
                return CallOutcome::Fault(err);
            }
            None
        }
    };

    let post_id = if post_arg.numeric_value().is_some() {
        post_arg.to_int().saturating_abs()
    } else {
        let url_bytes = wp_unslash(post_arg).to_string_bytes();
        match url_to_postid(ctx, &url_bytes) {
            Ok(id) => id,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        }
    };

    if post_id == 0 {
        return CallOutcome::Fault(IxrError::new(404, "Invalid post ID."));
    }

    let post_row = match get_post_row(ctx, post_id) {
        Ok(Some(p)) => p,
        Ok(None) => return CallOutcome::Fault(IxrError::new(404, "Invalid post ID.")),
        Err(e) => return CallOutcome::Unsupported(e),
    };

    match comments_open(ctx, &post_row) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, comments are closed for this item.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(e.to_string()),
    }

    let post_status = row_field(&post_row, "post_status");
    if post_status == b"publish" {
        let can_edit = match current_user_can(ctx, b"edit_post", &[Value::Int(post_id)]) {
            Ok(v) => v,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        };
        if !can_edit && post_password_required(ctx, &post_row) {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, you are not allowed to comment on this post.",
            ));
        }
    } else if post_status == b"private" {
        let can_read = match current_user_can(ctx, b"read_post", &[Value::Int(post_id)]) {
            Ok(v) => v,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        };
        if !can_read {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, you are not allowed to comment on this post.",
            ));
        }
    } else {
        // Reject commenting on draft, pending, future, auto-draft, or trashed posts.
        return CallOutcome::Fault(IxrError::new(
            403,
            "Sorry, you are not allowed to comment on this post.",
        ));
    }

    let content_raw = content_struct
        .get(&key("content"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let comment_content = php_trim_bytes(&content_raw).to_vec();

    let (author, author_email, author_url, comment_user_id) = if let Some(uid) = logged_in_uid {
        let prefix = ctx.table_prefix();
        let user_row = match ctx.query_rows(&format!(
            "SELECT ID, display_name, user_email, user_url FROM {prefix}users WHERE ID = {uid} LIMIT 1"
        )) {
            Ok(rows) => rows.into_iter().next(),
            Err(e) => return CallOutcome::Unsupported(e.to_string()),
        };
        let Some(ur) = user_row else {
            return CallOutcome::Unsupported("logged-in user missing from users table".into());
        };
        (
            row_field(&ur, "display_name"),
            row_field(&ur, "user_email"),
            row_field(&ur, "user_url"),
            uid as i64,
        )
    } else {
        let a = content_struct
            .get(&key("author"))
            .filter(|v| !matches!(v, Value::Null))
            .map(|v| wp_unslash(v.clone()).to_string_bytes())
            .unwrap_or_default();
        let e = content_struct
            .get(&key("author_email"))
            .filter(|v| !matches!(v, Value::Null))
            .map(|v| wp_unslash(v.clone()).to_string_bytes())
            .unwrap_or_default();
        let u = content_struct
            .get(&key("author_url"))
            .filter(|v| !matches!(v, Value::Null))
            .map(|v| wp_unslash(v.clone()).to_string_bytes())
            .unwrap_or_default();

        let req_name_email = match wprs_options::get(ctx, "require_name_email", None) {
            Ok(v) => v.to_bool(),
            Err(err) => return CallOutcome::Unsupported(err.to_string()),
        };
        if req_name_email {
            if e.len() < 6 || a.is_empty() {
                return CallOutcome::Fault(IxrError::new(
                    403,
                    "Comment author name and email are required.",
                ));
            }
            if !is_email(ctx, &e).to_bool() {
                return CallOutcome::Fault(IxrError::new(
                    403,
                    "A valid email address is required.",
                ));
            }
        }
        (a, e, u, 0)
    };

    let comment_parent = content_struct
        .get(&key("comment_parent"))
        .filter(|v| !matches!(v, Value::Null))
        .map_or(0, |v| v.to_int().saturating_abs());

    let allow_empty = apply_filters(ctx, "allow_empty_comment", Value::Bool(false), &[]).to_bool();
    if !allow_empty && comment_content.is_empty() {
        return CallOutcome::Fault(IxrError::new(403, "Comment is required."));
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.newComment"), args.clone()]);

    let kses = match current_user_can(ctx, b"unfiltered_html", &[]) {
        Ok(can) => !can,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    match insert_admin_reply(
        ctx,
        post_id,
        author,
        author_email,
        author_url,
        comment_content,
        b"comment".to_vec(),
        comment_parent,
        comment_user_id,
        kses,
    ) {
        Ok(Ok(comment_id)) => {
            if comment_id <= 0 {
                return CallOutcome::Fault(IxrError::new(
                    403,
                    "An error occurred while processing your comment. Please ensure all fields are filled correctly and try again.",
                ));
            }
            do_action(
                ctx,
                "xmlrpc_call_success_wp_newComment",
                &[Value::Int(comment_id), args],
            );
            CallOutcome::Value(Value::Int(comment_id))
        }
        Ok(Err((msg, _))) => CallOutcome::Fault(IxrError::new(403, msg)),
        Err(e) => CallOutcome::Unsupported(e),
    }
}

/// `wp_xmlrpc_server::wp_getCommentCount( $args )`.
pub fn wp_get_comment_count(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let post_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(3)).map_or(0, Value::to_int),
        _ => 0,
    };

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
                403,
                "Sorry, you are not allowed to access details of this post.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("wp.getCommentCount"), args.clone()],
    );

    let counts = match get_comment_count(ctx, post_id) {
        Ok(c) => c,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    let find = |name: &str| -> i64 {
        counts
            .iter()
            .find(|(k, _)| *k == name)
            .map_or(0, |(_, v)| *v)
    };

    let mut out = PhpArray::new();
    out.insert(key("approved"), Value::Int(find("approved")));
    out.insert(
        key("awaiting_moderation"),
        Value::Int(find("awaiting_moderation")),
    );
    out.insert(key("spam"), Value::Int(find("spam")));
    out.insert(key("total_comments"), Value::Int(find("total_comments")));
    CallOutcome::Value(Value::Array(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use wprs_auth::capabilities::{
        CapConstants, CapError, CapPost, CapState, CapTerm, CapabilityContext, MetaKind,
    };
    use wprs_auth::roles::{RoleContext, RoleState};
    use wprs_cache::ObjectCache;
    use wprs_hooks::{HookContext, Hooks};
    use wprs_options::{Flags, OptionError, OptionsContext, Rows};

    struct CommentCapCtx {
        hooks: Hooks<Self>,
        cache: ObjectCache,
        roles: RoleState,
        caps: CapState,
        options: HashMap<Vec<u8>, Vec<u8>>,
        user_meta: HashMap<(u64, Vec<u8>), Value>,
        posts: HashMap<u64, CapPost>,
        comment_posts: HashMap<i64, Vec<u8>>,
        current_user: u64,
    }

    impl HookContext for CommentCapCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    impl OptionsContext for CommentCapCtx {
        fn cache(&mut self) -> &mut ObjectCache {
            &mut self.cache
        }
        fn option_flags(&self) -> Flags {
            Flags::default()
        }
        fn option_rows(&mut self, _: Option<&[Vec<u8>]>) -> Result<Rows, OptionError> {
            Ok(self
                .options
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect())
        }
        fn option_rows_named(&mut self, names: &[Vec<u8>]) -> Result<Rows, OptionError> {
            Ok(names
                .iter()
                .filter_map(|n| self.options.get(n).map(|v| (n.clone(), v.clone())))
                .collect())
        }
        fn option_value(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
            Ok(self.options.get(name).cloned())
        }
    }

    impl RoleContext for CommentCapCtx {
        fn role_state(&mut self) -> &mut RoleState {
            &mut self.roles
        }
        fn role_key(&self) -> String {
            "wp_user_roles".into()
        }
    }

    impl CapabilityContext for CommentCapCtx {
        fn cap_state(&mut self) -> &mut CapState {
            &mut self.caps
        }
        fn cap_constants(&self) -> CapConstants {
            CapConstants::default()
        }
        fn current_user_id(&self) -> u64 {
            self.current_user
        }
        fn cap_key(&self) -> String {
            "wp_capabilities".into()
        }
        fn cap_post(&mut self, id: u64) -> Result<Option<CapPost>, CapError> {
            Ok(self.posts.get(&id).cloned())
        }
        fn cap_comment_post_id(&mut self, id: i64) -> Result<Option<Vec<u8>>, CapError> {
            Ok(self.comment_posts.get(&id).cloned())
        }
        fn cap_term_rows(&mut self, _id: i64) -> Result<Vec<CapTerm>, CapError> {
            Ok(Vec::new())
        }
        fn cap_user_exists(&mut self, id: u64) -> Result<bool, CapError> {
            Ok(id > 0)
        }
        fn cap_meta(
            &mut self,
            kind: MetaKind,
            object_id: u64,
            meta_key: &[u8],
        ) -> Result<Option<Value>, CapError> {
            if kind == MetaKind::User {
                Ok(self.user_meta.get(&(object_id, meta_key.to_vec())).cloned())
            } else {
                Ok(None)
            }
        }
    }

    fn build_roles_option() -> Vec<u8> {
        let role_entry = |name: &str, cap_names: &[&str]| {
            let mut caps = PhpArray::new();
            for c in cap_names {
                caps.insert(key(c), Value::Bool(true));
            }
            let mut entry = PhpArray::new();
            entry.insert(key("name"), text(name));
            entry.insert(key("capabilities"), Value::Array(caps));
            Value::Array(entry)
        };
        let mut roles = PhpArray::new();
        roles.insert(key("subscriber"), role_entry("Subscriber", &["read"]));
        roles.insert(
            key("contributor"),
            role_entry("Contributor", &["read", "edit_posts"]),
        );
        roles.insert(
            key("editor"),
            role_entry(
                "Editor",
                &[
                    "read",
                    "edit_posts",
                    "edit_others_posts",
                    "read_private_posts",
                    "moderate_comments",
                ],
            ),
        );
        wprs_php::encode_stored(&Value::Array(roles)).unwrap()
    }

    #[test]
    fn wp_get_comments_denies_subscriber_and_filters_private_post_comments() {
        let mut options = HashMap::new();
        options.insert(b"wp_user_roles".to_vec(), build_roles_option());

        let mut sub_caps = PhpArray::new();
        sub_caps.insert(key("subscriber"), Value::Bool(true));
        let mut contrib_caps = PhpArray::new();
        contrib_caps.insert(key("contributor"), Value::Bool(true));
        let mut editor_caps = PhpArray::new();
        editor_caps.insert(key("editor"), Value::Bool(true));

        let mut user_meta = HashMap::new();
        user_meta.insert((2, b"wp_capabilities".to_vec()), Value::Array(sub_caps));
        user_meta.insert((3, b"wp_capabilities".to_vec()), Value::Array(contrib_caps));
        user_meta.insert((4, b"wp_capabilities".to_vec()), Value::Array(editor_caps));

        let mut posts = HashMap::new();
        posts.insert(
            10,
            CapPost {
                id: 10,
                post_author: b"4".to_vec(),
                post_status: b"publish".to_vec(),
                post_type: b"post".to_vec(),
                post_parent: 0,
            },
        );
        posts.insert(
            11,
            CapPost {
                id: 11,
                post_author: b"4".to_vec(),
                post_status: b"private".to_vec(),
                post_type: b"post".to_vec(),
                post_parent: 0,
            },
        );

        let mut comment_posts = HashMap::new();
        comment_posts.insert(100, b"10".to_vec());
        comment_posts.insert(101, b"11".to_vec());

        let mut ctx = CommentCapCtx {
            hooks: Hooks::default(),
            cache: ObjectCache::default(),
            roles: RoleState::default(),
            caps: CapState::default(),
            options,
            user_meta,
            posts,
            comment_posts,
            current_user: 2,
        };

        // Subscriber (no edit_posts) receives 401 fault.
        let sub_err = check_get_comments_access(&mut ctx).unwrap_err();
        assert_eq!(sub_err.code, 401);

        // Contributor (has edit_posts, no moderate_comments or read_private_posts):
        ctx.current_user = 3;
        assert!(check_get_comments_access(&mut ctx).is_ok());
        // Can read comment on public post, denied on private post and password-protected post.
        assert!(can_read_comment_for_list(&mut ctx, 100, 10, true, false, false).unwrap());
        assert!(!can_read_comment_for_list(&mut ctx, 101, 11, true, false, false).unwrap());
        assert!(!can_read_comment_for_list(&mut ctx, 100, 10, true, true, false).unwrap());

        // Editor (has moderate_comments + read_private_posts) can read private post comment.
        ctx.current_user = 4;
        assert!(check_get_comments_access(&mut ctx).is_ok());
        assert!(can_read_comment_for_list(&mut ctx, 101, 11, true, false, true).unwrap());
    }
}
