//! Comment Ajax actions of wp-admin/includes/ajax-actions.php:
//! `delete-comment`, `dim-comment`, `get-comments`, `replyto-comment`,
//! `edit-comment`.
use super::comments_list::single_row_ajax;
use super::dashboard::{comment_counts, dashboard_comment_row, post_comment_counts};
use super::options::Request;
use super::page::{lossy, option_bytes};
use super::terms::{ajax_die, ajax_nonce_ok, ajax_prelude, ajax_response};
use super::{Result, require_unhooked, unsupported};
use crate::Ctx;
use crate::comment_post::{AdminCommentUpdate, insert_admin_reply, update_admin_comment};
use wprs_auth::cookie::AuthContext as _;
use wprs_feeds::Response;
use wprs_php::{Key, Value};
use wprs_query::{QueryContext as _, Row};

const ACTIONS: [&str; 5] = [
    "delete-comment",
    "dim-comment",
    "get-comments",
    "replyto-comment",
    "edit-comment",
];

fn posted_action(ctx: &Ctx) -> Option<&'static str> {
    if ctx.method != "POST" {
        return None;
    }
    let post = wprs_php::functions::parse_str_arrays(&ctx.rest_body.0);
    match post.get(&Key::String(b"action".to_vec())) {
        Some(Value::String(a)) => ACTIONS.iter().copied().find(|n| n.as_bytes() == a),
        _ => None,
    }
}

/// admin-ajax.php for the comment actions; `None` leaves the request to the
/// other handlers.
pub(crate) fn serve(ctx: &mut Ctx, query: &str) -> Result<Option<Response>> {
    let Some(action) = posted_action(ctx) else {
        return Ok(None);
    };
    if !ctx.rest_body.1.as_ref().is_some_and(|v| {
        v.split(|b| *b == b';').next().is_some_and(|v| {
            v.trim_ascii()
                .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
        })
    }) {
        return unsupported("admin-ajax.php bodies outside form encoding");
    }
    let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
    let post =
        crate::login::add_magic_quotes(wprs_php::functions::parse_str_arrays(&ctx.rest_body.0));
    let request = Request { get, post };
    ajax_prelude(ctx, action)?;
    let response = match action {
        "delete-comment" => delete_comment(ctx, &request)?,
        "dim-comment" => dim_comment(ctx, &request)?,
        "get-comments" => get_comments(ctx, &request)?,
        "replyto-comment" => replyto_comment(ctx, &request)?,
        "edit-comment" => edit_comment(ctx, &request)?,
        _ => unreachable!(),
    };
    Ok(Some(response))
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

fn absint(bytes: &[u8]) -> i64 {
    int(bytes).saturating_abs()
}

fn can(ctx: &mut Ctx, cap: &str, args: &[Value]) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), args).map_err(|e| e.to_string())
}

fn posted<'a>(request: &'a Request, name: &str) -> Option<&'a Value> {
    request.post.get(&Key::String(name.as_bytes().to_vec()))
}

fn posted_text(request: &Request, name: &str) -> Result<Option<Vec<u8>>> {
    match posted(request, name) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => unsupported(&format!("array {name} field in admin-ajax.php")),
    }
}

fn request_text(request: &Request, name: &str) -> Result<Option<Vec<u8>>> {
    match request.request_value(name) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => unsupported(&format!("array {name} field in admin-ajax.php")),
    }
}

fn comment_row(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    if id <= 0 {
        return Ok(None);
    }
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!(
            "SELECT * FROM {prefix}comments WHERE comment_ID = {id}"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

fn post_row(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    if id <= 0 {
        return Ok(None);
    }
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!("SELECT * FROM {prefix}posts WHERE ID = {id}"))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

/// wp_get_comment_status().
fn comment_status_name(approved: &[u8]) -> &'static str {
    match approved {
        b"1" => "approved",
        b"0" => "unapproved",
        b"spam" => "spam",
        b"trash" => "trash",
        _ => "",
    }
}

/// number_format_i18n() for the default locale.
fn number_i18n(n: i64) -> String {
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

fn plural<'a>(n: i64, singular: &'a str, plural: &'a str) -> &'a str {
    if n == 1 { singular } else { plural }
}

fn cdata(value: &[u8]) -> Result<String> {
    if value.windows(3).any(|w| w == b"]]>") {
        return unsupported("Ajax response values containing ]]>");
    }
    Ok(format!("<![CDATA[{}]]>", lossy(value)))
}

/// WP_Ajax_Response::add() + send() for a single item.
fn ajax_xml_response(
    ctx: &mut Ctx,
    action: &str,
    what: &str,
    id: i64,
    position: &str,
    body: String,
    supplemental: &[(&str, Vec<u8>)],
) -> Result<Response> {
    let mut s = String::new();
    for (key, value) in supplemental {
        s.push_str(&format!("<{key}>{}</{key}>", cdata(value)?));
    }
    let item = format!(
        "<response action='{action}_{id}'><{what} id='{id}' position='{position}'>{body}<supplemental>{s}</supplemental></{what}></response>"
    );
    let charset = lossy(&option_bytes(ctx, "blog_charset")?);
    let xml = format!(
        "<?xml version='1.0' encoding='{charset}' standalone='yes'?><wp_ajax>{item}</wp_ajax>"
    );
    ajax_response(ctx, 200, "text/xml", xml.into_bytes())
}

fn ajax_xml_data(
    ctx: &mut Ctx,
    action: &str,
    what: &str,
    id: i64,
    position: &str,
    data: &[u8],
    supplemental: &[(&str, Vec<u8>)],
) -> Result<Response> {
    let body = format!("<response_data>{}</response_data>", cdata(data)?);
    ajax_xml_response(ctx, action, what, id, position, body, supplemental)
}

fn ajax_xml_error(
    ctx: &mut Ctx,
    action: &str,
    what: &str,
    code: &str,
    message: &str,
) -> Result<Response> {
    let body = format!(
        "<wp_error code='{code}'>{}</wp_error>",
        cdata(message.as_bytes())?
    );
    ajax_xml_response(ctx, action, what, 0, "1", body, &[])
}

/// _wp_ajax_delete_comment_response( $comment_id, $delta ).
fn delete_comment_response(
    ctx: &mut Ctx,
    request: &Request,
    action: &str,
    comment_id: i64,
    delta: i64,
) -> Result<Response> {
    let total = posted_text(request, "_total")?.map_or(0, |v| int(&v));
    let per_page = posted_text(request, "_per_page")?.map_or(0, |v| int(&v));
    let page = posted_text(request, "_page")?.map_or(0, |v| int(&v));
    let url = posted_text(request, "_url")?.unwrap_or_default();

    let now = ctx.now();
    let comment = comment_row(ctx, comment_id)?;
    let comment_status = comment
        .as_ref()
        .map(|c| field(c, "comment_approved"))
        .unwrap_or_default();
    let post_id_bytes = comment
        .as_ref()
        .map(|c| field(c, "comment_post_ID"))
        .unwrap_or_default();
    let (approved, moderated, _, _, _) = comment_counts(ctx)?;
    let i18n_comments_text = format!(
        "{} {}",
        number_i18n(approved),
        plural(approved, "Comment", "Comments")
    );
    let i18n_moderation_text = format!(
        "{} {}",
        number_i18n(moderated),
        plural(moderated, "Comment in moderation", "Comments in moderation")
    );

    if total == 0 || per_page == 0 || page == 0 || url.is_empty() {
        let comment_link = if let Some(c) = &comment
            && int(&comment_status) == 1
        {
            wprs_theme::comments::comment_link(ctx, c).map_err(|e| e.to_string())?
        } else {
            Vec::new()
        };
        let supplemental = [
            ("status", comment_status),
            ("postId", post_id_bytes),
            ("time", now.to_string().into_bytes()),
            ("in_moderation", moderated.to_string().into_bytes()),
            ("i18n_comments_text", i18n_comments_text.into_bytes()),
            ("i18n_moderation_text", i18n_moderation_text.into_bytes()),
            ("comment_link", comment_link),
        ];
        return ajax_xml_data(ctx, action, "comment", comment_id, "1", b"", &supplemental);
    }

    let mut total = (total + delta).max(0);
    if total % per_page == 0 {
        let mut post_id = 0i64;
        let mut status = "all".to_string();
        let mut comment_type = String::new();
        let url_str = lossy(&url);
        if let Some((_, q)) = url_str.split_once('?') {
            let q = q.split('#').next().unwrap_or(q);
            let parsed = wprs_php::functions::parse_str_arrays(q.as_bytes());
            if let Some(Value::String(s)) = parsed.get(&Key::String(b"comment_status".to_vec()))
                && !s.is_empty()
            {
                status = lossy(s);
            }
            if let Some(Value::String(p)) = parsed.get(&Key::String(b"p".to_vec()))
                && !p.is_empty()
            {
                post_id = int(p);
            }
            if let Some(Value::String(t)) = parsed.get(&Key::String(b"comment_type".to_vec()))
                && !t.is_empty()
            {
                comment_type = lossy(t);
            }
        }
        if comment_type.is_empty() {
            let (app, mod_, spam, trash, all) = post_comment_counts(ctx, post_id)?;
            match status.as_str() {
                "all" => total = all,
                "approved" => total = app,
                "moderated" => total = mod_,
                "spam" => total = spam,
                "trash" => total = trash,
                "total_comments" => total = app + mod_ + spam,
                _ => {}
            }
        }
    }

    let total_pages = if total == 0 {
        0
    } else {
        (total + per_page - 1) / per_page
    };
    let total_items_i18n = format!("{} {}", number_i18n(total), plural(total, "item", "items"));
    let supplemental = [
        ("status", comment_status),
        ("postId", post_id_bytes),
        ("total_items_i18n", total_items_i18n.into_bytes()),
        ("total_pages", total_pages.to_string().into_bytes()),
        ("total_pages_i18n", number_i18n(total_pages).into_bytes()),
        ("total", total.to_string().into_bytes()),
        ("time", now.to_string().into_bytes()),
        ("in_moderation", moderated.to_string().into_bytes()),
        ("i18n_moderation_text", i18n_moderation_text.into_bytes()),
    ];
    ajax_xml_data(ctx, action, "comment", comment_id, "1", b"", &supplemental)
}

/// wp_ajax_delete_comment().
fn delete_comment(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    let id = posted_text(request, "id")?.map_or(0, |v| int(&v));
    let Some(comment) = comment_row(ctx, id)? else {
        return ajax_die(ctx, 200, &ctx.now().to_string());
    };
    let comment_id = int(&field(&comment, "comment_ID"));
    if !can(ctx, "edit_comment", &[Value::Int(comment_id)])? {
        return ajax_die(ctx, 200, "-1");
    }
    if !ajax_nonce_ok(ctx, request, &format!("delete-comment_{id}"), "")? {
        return ajax_die(ctx, 403, "-1");
    }
    let status = comment_status_name(&field(&comment, "comment_approved"));
    let mut delta = -1i64;
    let is_one =
        |name: &str| -> Result<bool> { Ok(posted_text(request, name)?.is_some_and(|v| v == b"1")) };
    let rest = |e: wprs_rest::RestError| e.to_string();
    let result = if is_one("trash")? {
        if status == "trash" {
            return ajax_die(ctx, 200, &ctx.now().to_string());
        }
        wprs_rest::trash_comment(ctx, comment_id).map_err(rest)?
    } else if is_one("untrash")? {
        if status != "trash" {
            return ajax_die(ctx, 200, &ctx.now().to_string());
        }
        let ok = wprs_rest::untrash_comment(ctx, comment_id).map_err(rest)?;
        if posted_text(request, "comment_status")?.as_deref() != Some(b"trash") {
            delta = 1;
        }
        ok
    } else if is_one("spam")? {
        if status == "spam" {
            return ajax_die(ctx, 200, &ctx.now().to_string());
        }
        wprs_rest::spam_comment(ctx, comment_id).map_err(rest)?
    } else if is_one("unspam")? {
        if status != "spam" {
            return ajax_die(ctx, 200, &ctx.now().to_string());
        }
        let ok = wprs_rest::unspam_comment(ctx, comment_id).map_err(rest)?;
        if posted_text(request, "comment_status")?.as_deref() != Some(b"spam") {
            delta = 1;
        }
        ok
    } else if is_one("delete")? {
        wprs_rest::delete_or_trash_comment(ctx, comment_id).map_err(rest)?
    } else {
        return ajax_die(ctx, 200, "-1");
    };
    if result {
        return delete_comment_response(ctx, request, "delete-comment", comment_id, delta);
    }
    ajax_die(ctx, 200, "0")
}

/// wp_ajax_dim_comment().
fn dim_comment(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    let id = posted_text(request, "id")?.map_or(0, |v| int(&v));
    let Some(comment) = comment_row(ctx, id)? else {
        return ajax_xml_error(
            ctx,
            "dim-comment",
            "comment",
            "invalid_comment",
            &format!("Comment {id} does not exist"),
        );
    };
    let comment_id = int(&field(&comment, "comment_ID"));
    if !can(ctx, "edit_comment", &[Value::Int(comment_id)])? && !can(ctx, "moderate_comments", &[])?
    {
        return ajax_die(ctx, 200, "-1");
    }
    let current = comment_status_name(&field(&comment, "comment_approved"));
    if let Some(new_status) = posted_text(request, "new")?
        && new_status == current.as_bytes()
    {
        return ajax_die(ctx, 200, &ctx.now().to_string());
    }
    if !ajax_nonce_ok(ctx, request, &format!("approve-comment_{id}"), "")? {
        return ajax_die(ctx, 403, "-1");
    }
    let target = if matches!(current, "unapproved" | "spam") {
        b"1".as_slice()
    } else {
        b"0".as_slice()
    };
    let rest = |e: wprs_rest::RestError| e.to_string();
    let _ = wprs_rest::set_comment_status(ctx, comment_id, target).map_err(rest)?;
    delete_comment_response(ctx, request, "dim-comment", comment_id, -1)
}

/// wp_ajax_get_comments().
fn get_comments(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(ctx, request, "get-comments", "")? {
        return ajax_die(ctx, 403, "-1");
    }
    let post_id = request_text(request, "p")?.map_or(0, |v| absint(&v));
    if post_id == 0 {
        return ajax_die(ctx, 200, "-1");
    }
    if !can(ctx, "edit_post", &[Value::Int(post_id)])? {
        return ajax_die(ctx, 200, "-1");
    }
    require_unhooked(ctx, "comments_list_table_query_args")?;
    if request_text(request, "s")?.is_some_and(|v| !v.is_empty())
        || request_text(request, "orderby")?.is_some_and(|v| !v.is_empty())
        || request_text(request, "order")?.is_some_and(|v| !v.is_empty())
        || request_text(request, "comment_type")?
            .is_some_and(|v| !v.is_empty() && v != b"note" && v != b"reaction")
        || request_text(request, "user_id")?.is_some_and(|v| !v.is_empty())
    {
        return unsupported("get-comments with search/order/type/user filters");
    }
    let status = match request_text(request, "comment_status")?.as_deref() {
        Some(b"mine") => "mine",
        Some(b"moderated") => "moderated",
        Some(b"approved") => "approved",
        Some(b"spam") => "spam",
        Some(b"trash") => "trash",
        _ => "all",
    };
    let comments_per_page: i64 = 10;
    let number = match request_text(request, "number")? {
        Some(v) => int(&v),
        None => comments_per_page + comments_per_page.min(8),
    };
    let paged = request_text(request, "paged")?
        .map_or(1, |v| int(&v))
        .max(1);
    let mut start = match request_text(request, "start")? {
        Some(v) => int(&v),
        None => (paged - 1) * comments_per_page,
    };
    if let Some(offset) = request_text(request, "offset")? {
        start += int(&offset);
    }
    start = start.max(0);

    let where_status = match status {
        "moderated" => "comment_approved = '0'",
        "approved" => "comment_approved = '1'",
        "spam" => "comment_approved = 'spam'",
        "trash" => "comment_approved = 'trash'",
        _ => "( comment_approved = '0' OR comment_approved = '1' )",
    };
    let limit = if number > 0 {
        format!(" LIMIT {start}, {number}")
    } else {
        String::new()
    };
    let prefix = ctx.table_prefix();
    let comments = ctx
        .query_rows(&format!(
            "SELECT * FROM {prefix}comments WHERE {where_status} AND comment_post_ID = {post_id} AND comment_type NOT IN ('note', 'reaction') ORDER BY comment_date_gmt DESC, comment_ID DESC{limit}"
        ))
        .map_err(|e| e.to_string())?;
    let items: &[Row] = &comments[..comments.len().min(comments_per_page as usize)];
    if items.is_empty() {
        return ajax_die(ctx, 200, "1");
    }
    let mut html = String::new();
    for comment in items {
        html.push_str(&single_row_ajax(ctx, comment, true, status)?);
    }
    ajax_xml_data(
        ctx,
        "get-comments",
        "comments",
        0,
        "1",
        html.as_bytes(),
        &[],
    )
}

/// wp_ajax_replyto_comment().
fn replyto_comment(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(
        ctx,
        request,
        "replyto-comment",
        "_ajax_nonce-replyto-comment",
    )? {
        return ajax_die(ctx, 403, "-1");
    }
    let comment_post_id = posted_text(request, "comment_post_ID")?.map_or(0, |v| int(&v));
    let Some(post) = post_row(ctx, comment_post_id)? else {
        return ajax_die(ctx, 200, "-1");
    };
    if !can(ctx, "edit_post", &[Value::Int(comment_post_id)])? {
        return ajax_die(ctx, 200, "-1");
    }
    let post_status = field(&post, "post_status");
    if post_status.is_empty() {
        return ajax_die(ctx, 200, "1");
    }
    if matches!(post_status.as_slice(), b"draft" | b"pending" | b"trash") {
        return ajax_die(ctx, 200, "You cannot reply to a comment on a draft post.");
    }
    let prefix = ctx.table_prefix();
    let uid = ctx.current_user;
    let Some(user) = ctx
        .query_rows(&format!(
            "SELECT * FROM {prefix}users WHERE ID = {uid} LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
    else {
        return ajax_die(
            ctx,
            200,
            "Sorry, you must be logged in to reply to a comment.",
        );
    };
    let kses = if can(ctx, "unfiltered_html", &[])? {
        !ajax_nonce_ok(
            ctx,
            request,
            "unfiltered-html-comment",
            "_wp_unfiltered_html_comment",
        )?
    } else {
        true
    };
    let raw_content = posted_text(request, "content")?.unwrap_or_default();
    let trimmed_content = raw_content.trim_ascii().to_vec();
    if trimmed_content.is_empty() {
        return ajax_die(ctx, 200, "Please type your comment text.");
    }
    let comment_type = match posted_text(request, "comment_type")? {
        Some(v) => v.trim_ascii().to_vec(),
        None => b"comment".to_vec(),
    };
    let comment_parent = posted_text(request, "comment_ID")?.map_or(0, |v| absint(&v));
    let mut comment_auto_approved = false;
    if let Some(approve) = posted_text(request, "approve_parent")?
        && !approve.is_empty()
        && approve != b"0"
        && let Some(parent) = comment_row(ctx, comment_parent)?
    {
        let parent_id = int(&field(&parent, "comment_ID"));
        let parent_post_id = int(&field(&parent, "comment_post_ID"));
        if field(&parent, "comment_approved") == b"0" && parent_post_id == comment_post_id {
            if !can(ctx, "edit_comment", &[Value::Int(parent_id)])? {
                return ajax_die(ctx, 200, "-1");
            }
            if wprs_rest::set_comment_status(ctx, parent_id, b"1").map_err(|e| e.to_string())? {
                comment_auto_approved = true;
            }
        }
    }
    let comment_id = match insert_admin_reply(
        ctx,
        comment_post_id,
        field(&user, "display_name"),
        field(&user, "user_email"),
        field(&user, "user_url"),
        trimmed_content,
        comment_type,
        comment_parent,
        uid as i64,
        kses,
    )? {
        Ok(id) => id,
        Err((msg, status)) => {
            return ajax_die(ctx, status, &lossy(&msg));
        }
    };
    let Some(comment) = comment_row(ctx, comment_id)? else {
        return ajax_die(ctx, 200, "1");
    };
    let position_int = posted_text(request, "position")?.map_or(0, |v| int(&v));
    let position = if position_int != 0 {
        position_int.to_string()
    } else {
        "-1".to_string()
    };
    let mode = request_text(request, "mode")?.unwrap_or_default();
    let html = match mode.as_slice() {
        b"dashboard" => dashboard_comment_row(ctx, &comment, 0)?,
        b"single" => single_row_ajax(ctx, &comment, true, "all")?,
        _ => single_row_ajax(ctx, &comment, false, "all")?,
    };
    let (approved, moderated, _, _, _) = comment_counts(ctx)?;
    let i18n_comments_text = format!(
        "{} {}",
        number_i18n(approved),
        plural(approved, "Comment", "Comments")
    );
    let i18n_moderation_text = format!(
        "{} {}",
        number_i18n(moderated),
        plural(moderated, "Comment in moderation", "Comments in moderation")
    );
    let mut supplemental = vec![
        ("in_moderation", moderated.to_string().into_bytes()),
        ("i18n_comments_text", i18n_comments_text.into_bytes()),
        ("i18n_moderation_text", i18n_moderation_text.into_bytes()),
    ];
    if comment_auto_approved {
        supplemental.push(("parent_approved", comment_parent.to_string().into_bytes()));
        supplemental.push(("parent_post_id", comment_post_id.to_string().into_bytes()));
    }
    ajax_xml_data(
        ctx,
        "replyto-comment",
        "comment",
        comment_id,
        &position,
        html.as_bytes(),
        &supplemental,
    )
}

/// wp_ajax_edit_comment().
fn edit_comment(ctx: &mut Ctx, request: &Request) -> Result<Response> {
    if !ajax_nonce_ok(
        ctx,
        request,
        "replyto-comment",
        "_ajax_nonce-replyto-comment",
    )? {
        return ajax_die(ctx, 403, "-1");
    }
    let comment_id = posted_text(request, "comment_ID")?.map_or(0, |v| int(&v));
    if !can(ctx, "edit_comment", &[Value::Int(comment_id)])? {
        return ajax_die(ctx, 200, "-1");
    }
    let content = posted_text(request, "content")?.unwrap_or_default();
    if content.is_empty() {
        return ajax_die(ctx, 200, "Please type your comment text.");
    }
    if posted_text(request, "comment_parent")?.is_some()
        || posted_text(request, "edit_date")?.is_some()
    {
        return unsupported("edit-comment with comment_parent or edit_date");
    }
    let author = match posted_text(request, "newcomment_author")? {
        Some(v) => Some(v),
        None => posted_text(request, "comment_author")?,
    };
    let email = match posted_text(request, "newcomment_author_email")? {
        Some(v) => Some(v),
        None => posted_text(request, "comment_author_email")?,
    };
    let url = match posted_text(request, "newcomment_author_url")? {
        Some(v) => Some(v),
        None => posted_text(request, "comment_author_url")?,
    };
    let approved = match posted_text(request, "status")? {
        Some(v) => Some(v),
        None => posted_text(request, "comment_status")?,
    };
    let _ = update_admin_comment(
        ctx,
        &AdminCommentUpdate {
            id: comment_id,
            post_id: None,
            author,
            email,
            url,
            content: Some(content),
            approved,
            parent: None,
            date: None,
        },
    )?;
    let position_int = posted_text(request, "position")?.map_or(0, |v| int(&v));
    let position = if position_int != 0 {
        position_int.to_string()
    } else {
        "-1".to_string()
    };
    let checkbox = posted_text(request, "checkbox")?.is_some_and(|v| v == b"1");
    let Some(comment) = comment_row(ctx, comment_id)? else {
        return ajax_die(ctx, 200, "-1");
    };
    let html = single_row_ajax(ctx, &comment, !checkbox, "all")?;
    ajax_xml_data(
        ctx,
        "edit-comment",
        "edit_comment",
        comment_id,
        &position,
        html.as_bytes(),
        &[],
    )
}
