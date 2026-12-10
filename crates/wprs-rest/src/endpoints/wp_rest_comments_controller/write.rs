//! WP_REST_Comments_Controller::create_item_permissions_check, create_item
//! and update_item for ordinary comments: `post`, `parent`, `content`,
//! `author`, `author_name`, `author_email`, `author_url`, `author_ip`,
//! `author_user_agent`, `date`, `date_gmt` and `status`, and note resolution
//! metadata. Password-protected posts still refuse.
use crate::{
    CommentInsert, NewRestComment, Outcome, RestContext, RestError, RestErrorResponse,
    RestResponse, comment_note_meta, require_unhooked, unsupported,
};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;

/// The comment write arguments validated by their handlers, not as the
/// collection's GET filters of the same names (dispatch leaves them out of
/// the generic parameter validation of a write).
pub(crate) const HANDLER_VALIDATED_ARGS: [&str; 7] = [
    "author_email",
    "author_name",
    "author_url",
    "author_ip",
    "author_user_agent",
    "post",
    "type",
];

fn field(row: &Row, name: &str) -> Vec<u8> {
    row.iter()
        .find(|(column, _)| column == name)
        .and_then(|(_, value)| value.clone())
        .unwrap_or_default()
}

fn arg<'a>(args: &'a PhpArray, name: &str) -> Option<&'a Value> {
    args.get(&Key::from_bytes(name.as_bytes().to_vec()))
}

/// The ported arguments; anything else this controller reads refuses.
fn check_args(args: &PhpArray) -> Result<(), RestError> {
    for name in ["id", "password"] {
        if arg(args, name).is_some() {
            return unsupported(format!("REST comment creation with `{name}`"));
        }
    }
    match arg(args, "type") {
        None => {}
        Some(Value::String(t)) if t == b"comment" || t == b"note" => {}
        Some(_) => return unsupported("REST comment creation with a `type`"),
    }
    for name in [
        "content",
        "author_name",
        "author_email",
        "author_url",
        "author_ip",
        "author_user_agent",
        "status",
    ] {
        match arg(args, name) {
            None | Some(Value::String(_)) => {}
            Some(_) => return unsupported(format!("REST comment `{name}` outside strings")),
        }
    }
    ip_arg(args)?;
    for name in ["post", "parent", "author"] {
        int_arg(args, name)?;
    }
    Ok(())
}

/// The `author` argument: the user's ID, display name, email and URL, or
/// rest_comment_author_invalid when no such user exists.
type AuthorFields = (i64, Vec<u8>, Vec<u8>, Vec<u8>);
fn author_arg<C: RestContext>(
    ctx: &mut C,
    args: &PhpArray,
) -> Result<Result<Option<AuthorFields>, RestErrorResponse>, RestError> {
    if arg(args, "author").is_none() {
        return Ok(Ok(None));
    }
    let id = int_arg(args, "author")?;
    let prefix = ctx.table_prefix();
    let row = if id > 0 {
        ctx.query_rows(&format!(
            "SELECT * FROM {prefix}users WHERE ID = {id} LIMIT 1"
        ))?
        .into_iter()
        .next()
    } else {
        None
    };
    let Some(row) = row else {
        return Ok(Err(RestErrorResponse {
            code: "rest_comment_author_invalid",
            message: "Invalid comment author ID.",
            status: 400,
        }));
    };
    Ok(Ok(Some((
        id,
        field(&row, "display_name"),
        field(&row, "user_email"),
        field(&row, "user_url"),
    ))))
}

/// A (site time, GMT) MySQL datetime pair.
type LocalAndGmt = (Vec<u8>, Vec<u8>);

/// prepare_item_for_database's dates: `date` (site time) wins over
/// `date_gmt`; empty values are ignored.
fn dates_arg<C: RestContext>(
    ctx: &mut C,
    args: &PhpArray,
) -> Result<Option<LocalAndGmt>, RestError> {
    for (name, utc) in [("date", false), ("date_gmt", true)] {
        if let Some(Value::String(value)) = arg(args, name)
            && !value.is_empty()
            && value != b"0"
        {
            let Some(pair) = crate::post_save::rest_date(ctx, value, utc)? else {
                return unsupported(format!("invalid REST comment {name}"));
            };
            return Ok(Some(pair));
        }
    }
    Ok(None)
}

/// `author_ip`, whose schema format is `ip`. Dotted-quad IPv4 addresses
/// pass rest_is_ip_address; other values refuse rather than mirror its
/// IPv6 checker or the rest_invalid_param details.
fn ip_arg(args: &PhpArray) -> Result<Option<Vec<u8>>, RestError> {
    let Some(Value::String(ip)) = arg(args, "author_ip") else {
        return Ok(None);
    };
    let ipv4 = std::str::from_utf8(ip)
        .ok()
        .is_some_and(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok());
    if !ipv4 {
        return unsupported("REST comment author_ip values other than IPv4 addresses");
    }
    Ok(Some(ip.clone()))
}

/// `author_user_agent` through its sanitize_text_field callback; an empty()
/// result falls back to the User-Agent header.
fn agent_arg<C: RestContext>(ctx: &mut C, args: &PhpArray) -> Result<Option<Vec<u8>>, RestError> {
    let Some(Value::String(agent)) = arg(args, "author_user_agent") else {
        return Ok(None);
    };
    match wprs_formatting::text::sanitize_text_field(ctx, Value::String(agent.clone())) {
        Ok(Value::String(agent)) if !agent.is_empty() && agent != b"0" => Ok(Some(agent)),
        Ok(Value::String(_)) => Ok(None),
        Ok(_) => unsupported("non-string sanitize_text_field result"),
        Err(e) => unsupported(format!("author_user_agent sanitization: {e:?}")),
    }
}

/// `author_name` through its sanitize_text_field callback.
fn name_arg<C: RestContext>(ctx: &mut C, args: &PhpArray) -> Result<Option<Vec<u8>>, RestError> {
    let Some(Value::String(name)) = arg(args, "author_name") else {
        return Ok(None);
    };
    match wprs_formatting::text::sanitize_text_field(ctx, Value::String(name.clone())) {
        Ok(Value::String(name)) => Ok(Some(name)),
        Ok(_) => unsupported("non-string sanitize_text_field result"),
        Err(e) => unsupported(format!("author_name sanitization: {e:?}")),
    }
}

/// `author_email` through check_comment_author_email: empty passes, a
/// valid address is kept as sent; invalid ones refuse (their 400 carries
/// rest_validate_request_arg's details).
fn email_arg<C: RestContext>(ctx: &mut C, args: &PhpArray) -> Result<Option<Vec<u8>>, RestError> {
    let Some(Value::String(email)) = arg(args, "author_email") else {
        return Ok(None);
    };
    if email.is_empty() || email == b"0" {
        return Ok(Some(email.clone()));
    }
    if !wprs_formatting::email::is_email(ctx, email).to_bool() {
        return unsupported("invalid REST comment author_email values");
    }
    Ok(Some(email.clone()))
}

/// `author_url` (format uri): esc_url_raw must be non-empty to validate,
/// then sanitizes the value.
fn url_arg<C: RestContext>(ctx: &mut C, args: &PhpArray) -> Result<Option<Vec<u8>>, RestError> {
    let Some(Value::String(url)) = arg(args, "author_url") else {
        return Ok(None);
    };
    let sanitized =
        match wprs_formatting::url::sanitize_url(ctx, Value::String(url.clone()), Value::Null) {
            Ok(Value::String(s)) => s,
            Ok(_) => return unsupported("non-string esc_url_raw results"),
            Err(e) => return unsupported(format!("esc_url_raw: {e:?}")),
        };
    if sanitized.is_empty() {
        return unsupported("invalid REST comment author_url values");
    }
    Ok(Some(sanitized))
}

/// An `integer` argument (default 0): JSON integers and integer strings.
fn int_arg(args: &PhpArray, name: &str) -> Result<i64, RestError> {
    match arg(args, name) {
        None => Ok(0),
        Some(Value::Int(n)) => Ok(*n),
        Some(Value::String(s))
            if !s.is_empty()
                && s.iter()
                    .enumerate()
                    .all(|(i, c)| c.is_ascii_digit() || (i == 0 && *c == b'-' && s.len() > 1)) =>
        {
            Ok(Value::String(s.clone()).to_int())
        }
        Some(_) => unsupported(format!("REST comment `{name}` outside integers")),
    }
}

/// 'note' === $request['type'].
fn is_note(args: &PhpArray) -> bool {
    matches!(arg(args, "type"), Some(Value::String(t)) if t == b"note")
}

/// create_item_permissions_check for a logged-in user.
pub(crate) fn create_permission<C: RestContext>(
    ctx: &mut C,
    args: &PhpArray,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    check_args(args)?;
    let moderator = crate::can(ctx, b"moderate_comments", &[])?;
    let user = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) as i64;
    for (name, code, message) in [
        (
            "author",
            "rest_comment_invalid_author",
            "Sorry, you are not allowed to edit 'author' for comments.",
        ),
        (
            "author_ip",
            "rest_comment_invalid_author_ip",
            "Sorry, you are not allowed to edit 'author_ip' for comments.",
        ),
    ] {
        let forbidden = arg(args, name).is_some()
            && !moderator
            && match name {
                "author" => int_arg(args, "author")? != user,
                // empty( $_SERVER['REMOTE_ADDR'] ) or a different string.
                "author_ip" => {
                    let remote = ctx.remote_addr().unwrap_or_default();
                    remote.is_empty()
                        || remote == b"0"
                        || ip_arg(args)?.is_some_and(|ip| ip != remote)
                }
                _ => true,
            };
        if forbidden {
            return Ok(Err(RestErrorResponse {
                code,
                message,
                status: crate::auth_required_code(ctx),
            }));
        }
    }
    let post_id = int_arg(args, "post")?;
    let note = is_note(args);
    if note
        && post_id != 0
        && let Err(error) = crate::comments::check_target_post_permission(ctx, post_id, true)?
    {
        return Ok(Err(error));
    }
    let can_status = if note {
        crate::can(ctx, b"edit_post", &[Value::Int(post_id)])?
    } else {
        moderator
    };
    if arg(args, "status").is_some() && !can_status {
        return Ok(Err(RestErrorResponse {
            code: "rest_comment_invalid_status",
            message: "Sorry, you are not allowed to edit 'status' for comments.",
            status: crate::auth_required_code(ctx),
        }));
    }
    let invalid_post = RestErrorResponse {
        code: "rest_comment_invalid_post_id",
        message: "Sorry, you are not allowed to create this comment without a post.",
        status: 403,
    };
    if post_id == 0 {
        return Ok(Err(invalid_post));
    }
    // A note's target post was checked above; drafts and closed
    // discussion do not apply to notes.
    if note {
        return Ok(Ok(()));
    }
    let Some(post) = crate::posts::get_post(ctx, post_id)? else {
        return Ok(Err(invalid_post));
    };
    let closed = |code| RestErrorResponse {
        code,
        message: "Sorry, you are not allowed to create a comment on this post.",
        status: 403,
    };
    match field(&post, "post_status").as_slice() {
        b"draft" => return Ok(Err(closed("rest_comment_draft_post"))),
        b"trash" => return Ok(Err(closed("rest_comment_trash_post"))),
        _ => {}
    }
    if !field(&post, "post_password").is_empty() {
        return unsupported("REST comments on password-protected posts");
    }
    if !crate::comments::check_read_post_permission_for(ctx, &post, false)? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_read_post",
            message: "Sorry, you are not allowed to read the post for this comment.",
            status: crate::auth_required_code(ctx),
        }));
    }
    let open = wprs_feeds::rss2::comments_open(ctx, &post)
        .map_err(|e| RestError::Unsupported(e.to_string()))?;
    if !open {
        return Ok(Err(RestErrorResponse {
            code: "rest_comment_closed",
            message: "Sorry, comments are closed for this item.",
            status: 403,
        }));
    }
    Ok(Ok(()))
}

fn bad_request(code: &'static str, message: &'static str) -> Outcome {
    Ok(Err(RestErrorResponse {
        code,
        message,
        status: 400,
    }))
}

/// PHP trim() with the default character list.
fn trim(bytes: &[u8]) -> Vec<u8> {
    let ws = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = bytes.iter().position(|c| !ws(c)).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|c| !ws(c)).map_or(start, |i| i + 1);
    bytes[start..end].to_vec()
}

/// create_item (permission already checked).
pub(crate) fn create<C: RestContext>(ctx: &mut C, args: &PhpArray) -> Outcome {
    check_args(args)?;
    let note_status = comment_note_meta::value(args);
    comment_note_meta::check_hooks(ctx, note_status)?;
    for hook in [
        "rest_preprocess_comment",
        "allow_empty_comment",
        "rest_pre_insert_comment",
        "rest_insert_comment",
        "rest_after_insert_comment",
        "wp_get_comment_fields_max_lengths",
    ] {
        require_unhooked(ctx, hook)?;
    }
    // prepare_item_for_database.
    let content = match arg(args, "content") {
        Some(Value::String(content)) => trim(content),
        _ => Vec::new(),
    };
    let mut comment = NewRestComment {
        post_id: int_arg(args, "post")?,
        parent: int_arg(args, "parent")?,
        content,
        note: is_note(args),
        ..Default::default()
    };
    match author_arg(ctx, args)? {
        Err(error) => return Ok(Err(error)),
        Ok(Some((id, name, email, url))) => {
            comment.user_id = id;
            comment.author = name;
            comment.email = email;
            comment.url = url;
        }
        Ok(None) => {}
    }
    if let Some(name) = name_arg(ctx, args)? {
        comment.author = name;
    }
    if crate::can(ctx, b"moderate_comments", &[])? {
        comment.ip = ip_arg(args)?;
    }
    if let Some(agent) = agent_arg(ctx, args)? {
        comment.agent = agent;
    }
    if let Some(email) = email_arg(ctx, args)? {
        comment.email = email;
    }
    if let Some(url) = url_arg(ctx, args)? {
        comment.url = url;
    }
    // The User-Agent header is filled in by insert_rest_comment.
    let dates = dates_arg(ctx, args)?;
    let empty = |v: &[u8]| v.is_empty() || v == b"0";
    let missing_author = comment.user_id == 0
        && empty(&comment.author)
        && empty(&comment.email)
        && empty(&comment.url);
    // check_is_comment_content_allowed (allow_empty_comment is unhooked).
    if comment.content.is_empty()
        && !(comment.note && note_status.is_some_and(comment_note_meta::is_resolution))
    {
        return bad_request("rest_comment_content_invalid", "Invalid comment content.");
    }
    match dates {
        Some((local, gmt)) => {
            comment.date = Some(local);
            comment.date_gmt = gmt;
        }
        None => {
            comment.date_gmt = wprs_theme::date::current_time_mysql(ctx, true)
                .map_err(|e| RestError::Unsupported(format!("current_time: {e:?}")))?
                .into_bytes();
        }
    }
    // A logged-in user with no author fields comments as themselves.
    let user = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx);
    if user != 0 && missing_author {
        let prefix = ctx.table_prefix();
        let Some(row) = ctx
            .query_rows(&format!(
                "SELECT * FROM {prefix}users WHERE ID = {user} LIMIT 1"
            ))?
            .into_iter()
            .next()
        else {
            return unsupported("a current user without a users row");
        };
        comment.user_id = user as i64;
        comment.author = field(&row, "display_name");
        comment.email = field(&row, "user_email");
        comment.url = field(&row, "user_url");
    }
    if wprs_options::get(ctx, "require_name_email", None)?.to_bool()
        && (comment.author.is_empty()
            || comment.author == b"0"
            || comment.email.is_empty()
            || comment.email == b"0")
    {
        return bad_request(
            "rest_comment_author_data_required",
            "Creating a comment requires valid author name and email values.",
        );
    }
    // wp_check_comment_data_max_lengths with the core column lengths.
    for (value, max, code) in [
        (&comment.author, 245, "comment_author_column_length"),
        (&comment.email, 100, "comment_author_email_column_length"),
        (&comment.url, 200, "comment_author_url_column_length"),
        (&comment.content, 65525, "comment_content_column_length"),
    ] {
        if value.len() > max {
            return bad_request(code, "Comment field exceeds maximum length allowed.");
        }
    }
    let id = match ctx
        .insert_rest_comment(&comment)
        .map_err(RestError::Unsupported)?
    {
        CommentInsert::Inserted(id) => id,
        CommentInsert::Refused { code, message } => {
            let status = match code {
                "comment_duplicate" => 409,
                "comment_flood" => 400,
                _ => return unsupported(format!("wp_allow_comment error {code}")),
            };
            let message = crate::comments::interned(String::from_utf8_lossy(&message).into_owned());
            return Ok(Err(RestErrorResponse {
                code,
                message,
                status,
            }));
        }
    };
    if let Some(Value::String(status)) = arg(args, "status") {
        handle_status_param(ctx, &sanitize_key(status), id)?;
    }
    ctx.rest_insert_comment(id, true)
        .map_err(RestError::Unsupported)?;
    if let Some(error) = comment_note_meta::update(ctx, id, note_status)? {
        return Ok(Ok(error));
    }
    let Some(row) = crate::comments::get_comment(ctx, id)? else {
        return Ok(Err(RestErrorResponse {
            code: "rest_comment_failed_create",
            message: "Creating comment failed.",
            status: 500,
        }));
    };
    let edit = crate::can(ctx, b"moderate_comments", &[])?;
    let mut response: RestResponse = crate::comments::prepare_item_in(ctx, &row, edit)?;
    response.status = 201;
    let location = crate::url::rest_url(ctx, format!("wp/v2/comments/{id}").as_bytes())?;
    response.header(
        "Location",
        String::from_utf8_lossy(&location).into_owned(),
        true,
    );
    Ok(Ok(response))
}

/// WP_REST_Comments_Controller::update_item (permission already checked)
/// for `content`, `author_name`, `parent` and `status`.
pub(crate) fn update<C: RestContext>(
    ctx: &mut C,
    matched: &crate::Matched,
    args: &PhpArray,
) -> Outcome {
    for name in ["password", "type"] {
        if arg(args, name).is_some() {
            return unsupported(format!("REST comment updates with `{name}`"));
        }
    }
    let note_status = comment_note_meta::value(args);
    comment_note_meta::check_hooks(ctx, note_status)?;
    int_arg(args, "author")?;
    for name in [
        "content",
        "author_name",
        "author_email",
        "author_url",
        "author_ip",
        "author_user_agent",
        "status",
    ] {
        match arg(args, name) {
            None | Some(Value::String(_)) => {}
            Some(_) => return unsupported(format!("REST comment `{name}` outside strings")),
        }
    }
    ip_arg(args)?;
    for hook in [
        "rest_preprocess_comment",
        "allow_empty_comment",
        "rest_insert_comment",
        "rest_after_insert_comment",
        "wp_get_comment_fields_max_lengths",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let id = Value::String(matched.param("id").unwrap_or_default().to_vec()).to_int();
    let Some(_) = crate::comments::get_comment(ctx, id)? else {
        return unsupported("an updated comment that disappeared");
    };
    let mut update = crate::RestCommentUpdate {
        id,
        ..Default::default()
    };
    if let Some(Value::String(content)) = arg(args, "content") {
        update.content = Some(trim(content));
    }
    if arg(args, "parent").is_some() {
        update.parent = Some(int_arg(args, "parent")?);
    }
    if arg(args, "post").is_some() {
        // The permission check found the post when it differs; the same
        // post exists already. empty( comment_post_ID ) skips the check.
        let post = int_arg(args, "post")?;
        if post != 0 && crate::posts::get_post(ctx, post)?.is_none() {
            return Ok(Err(RestErrorResponse {
                code: "rest_comment_invalid_post_id",
                message: "Invalid post ID.",
                status: 403,
            }));
        }
        update.post_id = Some(post);
    }
    let can_moderate = crate::can(ctx, b"moderate_comments", &[])?;
    let current_uid = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) as i64;
    if !can_moderate && arg(args, "status").is_some() {
        return Ok(Err(RestErrorResponse {
            code: "rest_comment_invalid_status",
            message: "Sorry, you are not allowed to edit comment status.",
            status: 403,
        }));
    }
    if !can_moderate && let Some(author_val) = arg(args, "author") {
        let requested_author = author_val.to_int();
        if requested_author != current_uid {
            return Ok(Err(RestErrorResponse {
                code: "rest_comment_invalid_author",
                message: "Sorry, you are not allowed to edit comment author.",
                status: 403,
            }));
        }
    }
    match author_arg(ctx, args)? {
        Err(error) => return Ok(Err(error)),
        Ok(Some((user_id, name, email, url))) => {
            update.user_id = Some(user_id);
            update.author = Some(name);
            update.email = Some(email);
            update.url = Some(url);
        }
        Ok(None) => {}
    }
    if let Some(name) = name_arg(ctx, args)? {
        update.author = Some(name);
    }
    if can_moderate {
        update.ip = ip_arg(args)?;
        update.agent = agent_arg(ctx, args)?;
    }
    if let Some(email) = email_arg(ctx, args)? {
        update.email = Some(email);
    }
    if let Some(url) = url_arg(ctx, args)? {
        update.url = Some(url);
    }
    if let Some((local, _)) = dates_arg(ctx, args)? {
        update.date = Some(local);
    }
    if update.content.as_ref().is_some_and(|c| c.is_empty()) {
        return bad_request("rest_comment_content_invalid", "Invalid comment content.");
    }
    for (value, max, code) in [
        (&update.author, 245, "comment_author_column_length"),
        (&update.email, 100, "comment_author_email_column_length"),
        (&update.url, 200, "comment_author_url_column_length"),
        (&update.content, 65525, "comment_content_column_length"),
    ] {
        if value.as_ref().is_some_and(|v| v.len() > max) {
            return bad_request(code, "Comment field exceeds maximum length allowed.");
        }
    }
    if !ctx
        .update_rest_comment(&update)
        .map_err(RestError::Unsupported)?
    {
        return Ok(Err(RestErrorResponse {
            code: "rest_comment_failed_edit",
            message: "Updating comment failed.",
            status: 500,
        }));
    }
    if let Some(Value::String(status)) = arg(args, "status") {
        handle_status_param(ctx, &sanitize_key(status), id)?;
    }
    ctx.rest_insert_comment(id, false)
        .map_err(RestError::Unsupported)?;
    if let Some(error) = comment_note_meta::update(ctx, id, note_status)? {
        return Ok(Ok(error));
    }
    let Some(row) = crate::comments::get_comment(ctx, id)? else {
        return unsupported("an updated comment that disappeared");
    };
    Ok(Ok(crate::comments::prepare_item_in(
        ctx,
        &row,
        can_moderate,
    )?))
}

/// sanitize_key: lower-case ASCII letters, digits, `_` and `-`.
pub(crate) fn sanitize_key(key: &[u8]) -> Vec<u8> {
    key.iter()
        .map(u8::to_ascii_lowercase)
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
        .collect()
}

/// WP_REST_Comments_Controller::handle_status_param.
fn handle_status_param<C: RestContext>(
    ctx: &mut C,
    status: &[u8],
    id: i64,
) -> Result<bool, RestError> {
    let Some(comment) = crate::comments::get_comment(ctx, id)? else {
        return Ok(false);
    };
    let old: &[u8] = match field(&comment, "comment_approved").as_slice() {
        b"1" => b"approved",
        b"0" => b"unapproved",
        b"spam" => b"spam",
        b"trash" => b"trash",
        _ => b"",
    };
    if status == old {
        return Ok(false);
    }
    use crate::comment_deletes as c;
    match status {
        b"approved" | b"approve" | b"1" => c::set_comment_status(ctx, id, b"approve"),
        b"hold" | b"0" => c::set_comment_status(ctx, id, b"hold"),
        b"spam" => c::spam_comment(ctx, id),
        b"unspam" => c::unspam_comment(ctx, id),
        b"trash" => c::trash_comment(ctx, id),
        b"untrash" => c::untrash_comment(ctx, id),
        _ => Ok(false),
    }
}

/// create_item_permissions_check for a logged-out request: notes and sites
/// requiring registration need a login, and anonymous comments need the
/// rest_allow_anonymous_comments filter (false by default).
pub(crate) fn anonymous_create_permission<C: RestContext>(
    ctx: &mut C,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let login = RestErrorResponse {
        code: "rest_comment_login_required",
        message: "Sorry, you must be logged in to comment.",
        status: 401,
    };
    if wprs_options::get(ctx, "comment_registration", None)?.to_bool() {
        return Ok(Err(login));
    }
    require_unhooked(ctx, "rest_allow_anonymous_comments")?;
    Ok(Err(login))
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{CREATABLE, EDITABLE, Handler};
    vec![
        Handler::new("/wp/v2/comments", CREATABLE, |ctx, c| {
            crate::comment_writes::create(ctx, c.args)
        }),
        Handler::new(r"/wp/v2/comments/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            crate::comment_writes::update(ctx, c.matched, c.args)
        }),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{CREATABLE, Permission};
    vec![
        // An anonymous comment is refused unless rest_allow_anonymous_comments
        // is filtered to true.
        Permission::new("/wp/v2/comments", CREATABLE, |ctx, c| {
            if wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) == 0 {
                anonymous_create_permission(ctx)
            } else if !c.for_allow_header || c.request_method == "POST" {
                create_permission(ctx, c.args)
            } else {
                crate::comments::create_permission_for_get(ctx, c.query, c.request_method)
            }
        }),
    ]
}
