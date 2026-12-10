//! wp-comments-post.php: wp_handle_comment_submission, wp_new_comment with its
//! duplicate, flood, moderation and disallowed-key checks, wp_insert_comment
//! with the comment count update, the commenter cookies and the redirect.
//!
//! The default callbacks on the comment hooks run natively in their pinned
//! order. Extra callbacks on hooks whose arguments are arrays or objects are
//! refused. The default notification emails are sent after the insert
//! (comment_notify.rs); their unported branches refuse before any write.
use crate::{Ctx, login};
use wprs_auth::capabilities::{current_user_can, user_can};
use wprs_auth::cookie::{AuthContext, CookieNames};
use wprs_feeds::Response;
use wprs_formatting::comment::{
    addslashes, convert_invalid_entities, pre_comment_author_email, pre_comment_author_name,
    pre_comment_author_url, stripslashes, wp_filter_kses,
};
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_model::{Field, RowContext};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{QueryContext, Row};

type Result<T> = std::result::Result<T, String>;

fn unsupported<T>(part: &str) -> Result<T> {
    Err(format!(
        "wp-comments-post.php behavior is not implemented: {part}"
    ))
}
fn k(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}
fn s(text: &[u8]) -> Value {
    Value::String(text.to_vec())
}
fn lossy(value: &[u8]) -> String {
    String::from_utf8_lossy(value).into_owned()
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
fn option(ctx: &mut Ctx, name: &str) -> Result<Value> {
    wprs_options::get(ctx, name, None).map_err(|e| e.to_string())
}
fn option_text(ctx: &mut Ctx, name: &str) -> Result<Vec<u8>> {
    Ok(match option(ctx, name)? {
        Value::String(bytes) => bytes,
        Value::Bool(false) | Value::Null => Vec::new(),
        Value::Bool(true) => b"1".to_vec(),
        Value::Int(n) => n.to_string().into_bytes(),
        Value::Float(f) => f.to_string().into_bytes(),
        _ => Vec::new(),
    })
}
fn require_unhooked(ctx: &mut Ctx, hooks: &[&str]) -> Result<()> {
    for hook in hooks {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return unsupported(&format!("callbacks on {hook}"));
        }
    }
    Ok(())
}
fn escape(error: impl std::fmt::Debug) -> String {
    format!("wp-comments-post.php formatting failure: {error:?}")
}
fn sql_text(value: &[u8]) -> Result<String> {
    String::from_utf8(wprs_db::esc_sql(value)).map_err(|_| "non-UTF-8 comment SQL value".into())
}
fn can(ctx: &mut Ctx, cap: &[u8], args: &[Value]) -> Result<bool> {
    current_user_can(ctx, cap, args).map_err(|e| e.to_string())
}
fn theme(error: wprs_theme::ThemeError) -> String {
    error.to_string()
}

/// Hooks with array/object arguments or results whose extra callbacks are
/// not ported. Their core defaults (if any) run natively below.
const OBJECT_HOOKS: &[&str] = &[
    "preprocess_comment",
    "duplicate_comment_id",
    "comment_duplicate_trigger",
    "check_comment_flood",
    "wp_is_comment_flood",
    "comment_flood_filter",
    "pre_comment_approved",
    "comment_max_links_url",
    "wp_blacklist_check",
    "wp_check_comment_disallowed_list",
    "allow_empty_comment",
    "wp_get_comment_fields_max_lengths",
    "pre_user_id",
    "pre_comment_user_agent",
    "pre_comment_content",
    "pre_comment_user_ip",
    "wp_insert_comment",
    "clean_comment_cache",
    "pre_wp_update_comment_count_now",
    "wp_update_comment_count",
    "edit_post",
    "clean_post_cache",
    "comment_post",
    "notify_moderator",
    "notify_post_author",
    "comment_notification_recipients",
    "comment_notification_notify_author",
    "set_comment_cookies",
    "comment_cookie_lifetime",
    "comment_post_redirect",
    "get_comment",
    "wp_die_handler",
    "sanitize_comment_cookies",
    "wp_get_current_commenter",
    "use_balanceTags",
];

/// A WP_Error from the submission: code, message and (int) error data.
struct Failure {
    code: &'static str,
    message: Vec<u8>,
    status: i64,
}
fn failure<T>(
    code: &'static str,
    message: &[u8],
    status: i64,
) -> Result<std::result::Result<T, Failure>> {
    Ok(Err(Failure {
        code,
        message: message.to_vec(),
        status,
    }))
}

#[derive(Clone, PartialEq, Debug)]
enum Approved {
    Int(i64),
    Trash,
}
impl Approved {
    fn stored(&self) -> Vec<u8> {
        match self {
            Approved::Int(n) => n.to_string().into_bytes(),
            Approved::Trash => b"trash".to_vec(),
        }
    }
}

/// $commentdata inside wp_new_comment: every string field is slashed.
#[derive(Clone)]
struct CommentData {
    post_id: i64,
    author: Vec<u8>,
    email: Vec<u8>,
    url: Vec<u8>,
    content: Vec<u8>,
    kind: Vec<u8>,
    parent: i64,
    user_id: i64,
    ip: Vec<u8>,
    agent: Vec<u8>,
    date: Vec<u8>,
    date_gmt: Vec<u8>,
}

/// wp-comments-post.php.
pub fn serve(ctx: &mut Ctx) -> Result<Option<Response>> {
    if ctx.method != "POST" {
        return Ok(Some(Response {
            status: 405,
            headers: vec![
                ("Allow".into(), "POST".into()),
                ("Content-Type".into(), "text/plain;charset=UTF-8".into()),
            ],
            body: Vec::new(),
        }));
    }
    if let Some(constant) = ctx.unported_login_constant {
        return unsupported(&format!("the {constant} constant"));
    }
    let content_type = ctx
        .rest_body
        .1
        .as_ref()
        .and_then(|v| {
            v.split(|b| *b == b';')
                .next()
                .map(|v| v.trim_ascii().to_ascii_lowercase())
        })
        .unwrap_or_default();
    let raw_post = if content_type == b"application/x-www-form-urlencoded"
        || (content_type.is_empty() && !ctx.rest_body.0.is_empty())
    {
        login::parse_form_urlencoded_flat(&ctx.rest_body.0)
    } else if content_type.starts_with(b"multipart/") {
        login::parse_multipart_form_fields(&ctx.rest_body.0, ctx.rest_body.1.as_deref())
    } else {
        PhpArray::new()
    };
    // Keep only string fields (extra/array fields injected by browser
    // extensions are ignored) and normalize any invalid UTF-8 bytes lossily.
    let mut post = PhpArray::new();
    for (key, value) in raw_post.iter() {
        if let Value::String(v) = value {
            let normalized = if std::str::from_utf8(v).is_ok() {
                v.clone()
            } else {
                String::from_utf8_lossy(v).into_owned().into_bytes()
            };
            post.insert(key.clone(), Value::String(normalized));
        }
    }
    require_unhooked(ctx, OBJECT_HOOKS)?;
    // wp_get_current_user() for the front end: the logged-in cookie.
    let site = option_text(ctx, "siteurl")?;
    let names = CookieNames::new(&site);
    let siteurl = option_text(ctx, "siteurl")?;
    let is_https = ctx.is_ssl() || siteurl.starts_with(b"https://");
    let find_cookie = |name: &str| {
        ctx.cookies
            .iter()
            .find(|(n, _)| *n == name.as_bytes())
            .map(|(_, v)| v.clone())
    };
    let logged = find_cookie(&names.logged_in);
    let (auth, auth_scheme) = if is_https {
        if let Some(sec) = find_cookie(&names.secure_auth) {
            (Some(sec), "secure_auth")
        } else {
            (find_cookie(&names.auth), "auth")
        }
    } else {
        (find_cookie(&names.auth), "auth")
    };
    ctx.current_user = wprs_auth::cookie::determine_current_user_grace_scheme(
        ctx,
        auth.as_deref(),
        auth_scheme,
        logged.as_deref(),
        false,
        false,
    )
    .map_err(|e| e.to_string())?
    .0;
    let token = if ctx.current_user == 0 {
        Vec::new()
    } else {
        wprs_auth::cookie::session_token(logged.as_deref())
    };
    let mut headers: Vec<(String, String)> = vec![
        ("Content-Type".into(), "text/html; charset=UTF-8".into()),
        ("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()),
        (
            "Cache-Control".into(),
            "no-cache, must-revalidate, max-age=0, no-store, private".into(),
        ),
    ];
    let comment = match handle_submission(ctx, &post, &token)? {
        Ok(comment) => comment,
        Err(error) => {
            if error.status == 0 {
                // exit; after nocache_headers().
                return Ok(Some(Response {
                    status: 200,
                    headers,
                    body: Vec::new(),
                }));
            }
            let _ = error.code;
            let message = [b"<p>".as_slice(), &error.message, b"</p>"].concat();
            return wp_die(ctx, &message, error.status, headers).map(Some);
        }
    };
    let consent = post.get(&k("wp-comment-cookies-consent")).is_some();
    // set_comment_cookies -> wp_set_comment_cookies.
    if ctx.current_user == 0 {
        set_comment_cookies(ctx, &comment, consent, &mut headers)?;
    }
    let id = field(&comment, "comment_ID");
    let redirect_to = match post.get(&k("redirect_to")) {
        Some(Value::String(v)) => v.clone(),
        _ => Vec::new(),
    };
    let mut location = if redirect_to.is_empty() || redirect_to == b"0" {
        wprs_theme::comments::comment_link(ctx, &comment).map_err(theme)?
    } else {
        [redirect_to.as_slice(), b"#comment-", &id].concat()
    };
    let email = field(&comment, "comment_author_email");
    if !consent && field(&comment, "comment_approved") == b"0" && !email.is_empty() && email != b"0"
    {
        let hash = wprs_auth::cookie::wp_hash(ctx, &field(&comment, "comment_date_gmt"), "auth")
            .map_err(|e| e.to_string())?;
        location = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[
                (b"unapproved".to_vec(), Value::String(id.clone())),
                (
                    b"moderation-hash".to_vec(),
                    Value::String(hash.into_bytes()),
                ),
            ],
            &location,
        )
        .map_err(escape)?;
    }
    let admin = login::admin_url(ctx, "", "admin")?;
    let location = crate::login_post::safe_redirect(ctx, &location, &admin)?;
    login::redirect(ctx, headers, location, 302).map(Some)
}

/// comment.php::wp_set_comment_cookies for a visitor without an account.
fn set_comment_cookies(
    ctx: &mut Ctx,
    comment: &Row,
    consent: bool,
    headers: &mut Vec<(String, String)>,
) -> Result<()> {
    let site = option_text(ctx, "siteurl")?;
    let hash = CookieNames::new(&site).hash;
    let home = option_text(ctx, "home")?;
    let path = if let Some(rest) = home
        .strip_prefix(b"https://")
        .or_else(|| home.strip_prefix(b"http://"))
    {
        let at = rest.iter().position(|b| *b == b'/').unwrap_or(rest.len());
        let tail = &rest[at..];
        if tail.ends_with(b"/") {
            tail.to_vec()
        } else {
            [tail, b"/"].concat()
        }
    } else {
        b"/".to_vec()
    };
    let now = ctx.now();
    let names = [
        format!("comment_author_{hash}"),
        format!("comment_author_email_{hash}"),
        format!("comment_author_url_{hash}"),
    ];
    if !consent {
        let past = now - 31_536_000;
        for name in &names {
            headers.push((
                "Set-Cookie".into(),
                format!(
                    "{name}=%20; expires={}; Max-Age=0; path={}",
                    http_date(past)?,
                    lossy(&path)
                ),
            ));
        }
        return Ok(());
    }
    let lifetime = now + 31_536_000;
    let url =
        wprs_feeds::content::esc_url(ctx, &field(comment, "comment_author_url")).map_err(escape)?;
    let values = [
        field(comment, "comment_author"),
        field(comment, "comment_author_email"),
        url,
    ];
    for (name, value) in names.iter().zip(values) {
        if value.is_empty() {
            // setcookie() with an empty value sends a deletion cookie.
            headers.push((
                "Set-Cookie".into(),
                format!(
                    "{name}=deleted; expires=Thu, 01 Jan 1970 00:00:01 GMT; Max-Age=0; path={}",
                    lossy(&path)
                ),
            ));
            continue;
        }
        // setcookie() encodes the value with rawurlencode.
        let encoded = rawurlencode(&value);
        headers.push((
            "Set-Cookie".into(),
            format!(
                "{name}={encoded}; expires={}; Max-Age={}; path={}",
                http_date(lifetime)?,
                lifetime - now,
                lossy(&path)
            ),
        ));
    }
    Ok(())
}

fn http_date(timestamp: i64) -> Result<String> {
    let time = std::time::UNIX_EPOCH
        .checked_add(std::time::Duration::from_secs(
            u64::try_from(timestamp).map_err(|_| "cookie time before the epoch".to_string())?,
        ))
        .ok_or("cookie time overflow")?;
    Ok(httpdate::fmt_http_date(time))
}

fn rawurlencode(value: &[u8]) -> String {
    let mut out = String::new();
    for &byte in value {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// wp_die( $message, __( 'Comment Submission Failure' ), array( 'response'
/// => $status, 'back_link' => true ) ) through _default_wp_die_handler,
/// _json_wp_die_handler, or _xml_wp_die_handler depending on Accept/Content-Type.
fn wp_die(
    ctx: &mut Ctx,
    message: &[u8],
    status: i64,
    mut headers: Vec<(String, String)>,
) -> Result<Response> {
    let accept = ctx.accept.clone().unwrap_or_default();
    let accept_lower = lossy(&accept).to_ascii_lowercase();
    let content_type = ctx.rest_body.1.clone().unwrap_or_default();
    let ct_lower = lossy(&content_type).to_ascii_lowercase();
    let wants_html = accept_lower.contains("text/html");
    let xml = [
        "text/xml",
        "application/rss+xml",
        "application/atom+xml",
        "application/rdf+xml",
        "text/xml+oembed",
        "application/xml+oembed",
    ];
    let http_status = u16::try_from(status).unwrap_or(500);
    if !wants_html && (accept_lower.contains("json") || ct_lower.contains("json")) {
        headers.retain(|(name, _)| !name.eq_ignore_ascii_case("Content-Type"));
        headers.push((
            "Content-Type".into(),
            "application/json; charset=UTF-8".into(),
        ));
        let payload = serde_json::json!({
            "code": "wp_die",
            "message": lossy(message),
            "data": { "status": http_status },
            "additional_errors": [],
        });
        return Ok(Response {
            status: http_status,
            headers,
            body: payload.to_string().into_bytes(),
        });
    }
    if !wants_html
        && (xml.iter().any(|t| accept_lower.contains(t)) || xml.iter().any(|t| ct_lower == *t))
    {
        headers.retain(|(name, _)| !name.eq_ignore_ascii_case("Content-Type"));
        headers.push(("Content-Type".into(), "text/xml; charset=UTF-8".into()));
        let escaped = lossy(message)
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let xml_body = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<wp_die>\n\t<message>{escaped}</message>\n</wp_die>\n"
        );
        return Ok(Response {
            status: http_status,
            headers,
            body: xml_body.into_bytes(),
        });
    }
    let body = [
        b"<div class=\"wp-die-message\">".as_slice(),
        message,
        b"</div>\n<p><a href='javascript:history.back()'>&laquo; Back</a></p>",
    ]
    .concat();
    login::die_page(ctx, b"Comment Submission Failure", &body, status, headers)
}

/// Checks whether a password-protected post still requires a password after
/// consulting the visitor's `wp-postpass_<COOKIEHASH>` cookie.
fn post_password_required_for_comment(ctx: &mut Ctx, post: &Row) -> Result<bool> {
    let post_password = field(post, "post_password");
    if post_password.is_empty() {
        return Ok(false);
    }
    let site = option_text(ctx, "siteurl")?;
    let cookie_name = format!("wp-postpass_{}", CookieNames::new(&site).hash);
    if let Some((_, cookie_val)) = ctx
        .cookies
        .iter()
        .find(|(n, _)| *n == cookie_name.as_bytes())
        && wprs_auth::pluggable::check_post_password_cookie(&post_password, cookie_val)
    {
        return Ok(false);
    }
    Ok(wprs_feeds::content::post_password_required(ctx, post))
}

/// The visitor's user row for wp_get_current_user().
fn current_user_row(ctx: &mut Ctx) -> Result<Option<Row>> {
    let id = ctx.current_user;
    if id == 0 {
        return Ok(None);
    }
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!(
            "SELECT * FROM {prefix}users WHERE ID = {id} LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

fn get_post(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    wprs_query::cache::get_post(ctx, id).map_err(|e| e.to_string())
}

fn get_comment(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    wprs_theme::comments::get_comment(ctx, id).map_err(theme)
}

/// comment.php::wp_handle_comment_submission.
fn handle_submission(
    ctx: &mut Ctx,
    data: &PhpArray,
    token: &[u8],
) -> Result<std::result::Result<Row, Failure>> {
    let get = |name: &str| match data.get(&k(name)) {
        Some(Value::String(v)) => Some(v.clone()),
        _ => None,
    };
    let trim = |v: &[u8]| wprs_auth::pluggable::php_trim(v).to_vec();
    let mut post_id = data.get(&k("comment_post_ID")).map_or(0, Value::to_int);
    let mut author = get("author")
        .map(|v| trim(&wprs_php::tags::strip_tags(&v)))
        .unwrap_or_default();
    let mut email = get("email").map(|v| trim(&v)).unwrap_or_default();
    let mut url = get("url").map(|v| trim(&v)).unwrap_or_default();
    let content = get("comment").map(|v| trim(&v)).unwrap_or_default();
    let mut parent = 0;
    if let Some(value) = data.get(&k("comment_parent")) {
        parent = wprs_php::absint(value).to_int();
        let parent_comment = get_comment(ctx, parent)?;
        if parent != 0
            && parent_comment
                .as_ref()
                .is_none_or(|c| int(&field(c, "comment_approved")) == 0)
        {
            do_action(
                ctx,
                "comment_reply_to_unapproved_comment",
                &[Value::Int(post_id), Value::Int(parent)],
            );
            return failure(
                "comment_reply_to_unapproved_comment",
                b"Sorry, replies to unapproved comments are not allowed.",
                403,
            );
        }
    }
    let Some(post) = get_post(ctx, post_id)? else {
        do_action(ctx, "comment_id_not_found", &[Value::Int(post_id)]);
        return failure("comment_id_not_found", b"", 0);
    };
    if field(&post, "comment_status").is_empty() || field(&post, "comment_status") == b"0" {
        do_action(ctx, "comment_id_not_found", &[Value::Int(post_id)]);
        return failure("comment_id_not_found", b"", 0);
    }
    post_id = int(&field(&post, "ID"));
    let mut status = field(&post, "post_status");
    if status == b"inherit" {
        let parent_id = int(&field(&post, "post_parent"));
        status = if parent_id > 0 {
            get_post(ctx, parent_id)?
                .map(|p| field(&p, "post_status"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| b"publish".to_vec())
        } else {
            b"publish".to_vec()
        };
    }
    if status == b"private" && !can(ctx, b"read_post", &[Value::Int(post_id)])? {
        return failure("comment_id_not_found", b"", 0);
    }
    let (public, private) = match status.as_slice() {
        b"publish" => (true, false),
        b"private" => (false, true),
        _ => (false, false),
    };
    let open = apply_filters(
        ctx,
        "comments_open",
        Value::Bool(field(&post, "comment_status") == b"open"),
        &[Value::Int(post_id)],
    )
    .to_bool();
    if !open {
        do_action(ctx, "comment_closed", &[Value::Int(post_id)]);
        return failure(
            "comment_closed",
            b"Sorry, comments are closed for this item.",
            403,
        );
    } else if status == b"trash" {
        do_action(ctx, "comment_on_trash", &[Value::Int(post_id)]);
        return failure("comment_on_trash", b"", 0);
    } else if !public && !private {
        do_action(ctx, "comment_on_draft", &[Value::Int(post_id)]);
        if can(ctx, b"read_post", &[Value::Int(post_id)])? {
            return failure(
                "comment_on_draft",
                b"Sorry, comments are not allowed for this item.",
                403,
            );
        }
        return failure("comment_on_draft", b"", 0);
    } else if post_password_required_for_comment(ctx, &post)? {
        do_action(ctx, "comment_on_password_protected", &[Value::Int(post_id)]);
        return failure("comment_on_password_protected", b"", 0);
    }
    do_action(ctx, "pre_comment_on_post", &[Value::Int(post_id)]);

    let mut user_id = 0;
    let user = current_user_row(ctx)?;
    // Whether pre_comment_content carries wp_filter_kses (kses_init).
    let mut kses = !can(ctx, b"unfiltered_html", &[])?;
    if let Some(user) = &user {
        let mut display = field(user, "display_name");
        if display.is_empty() || display == b"0" {
            display = field(user, "user_login");
        }
        author = display;
        email = field(user, "user_email");
        url = field(user, "user_url");
        user_id = int(&field(user, "ID"));
        if !kses {
            let action = s(format!("unfiltered-html-comment_{post_id}").as_bytes());
            let valid = match data.get(&k("_wp_unfiltered_html_comment")) {
                Some(Value::String(nonce)) => {
                    wprs_auth::cookie::wp_verify_nonce(ctx, nonce, &action, ctx.current_user, token)
                        .map_err(|e| e.to_string())?
                        .is_some()
                }
                _ => false,
            };
            if !valid {
                kses = true;
            }
        }
    } else if option(ctx, "comment_registration")?.to_bool() {
        return failure(
            "not_logged_in",
            b"Sorry, you must be logged in to comment.",
            403,
        );
    }
    if option(ctx, "require_name_email")?.to_bool() && user.is_none() {
        if email.is_empty() || author.is_empty() {
            return failure(
                "require_name_email",
                b"<strong>Error:</strong> Please fill the required fields.",
                200,
            );
        } else if !wprs_formatting::email::is_email(ctx, &email).to_bool() {
            return failure(
                "require_valid_email",
                b"<strong>Error:</strong> Please enter a valid email address.",
                200,
            );
        }
    }
    if content.is_empty() {
        return failure(
            "require_valid_comment",
            b"<strong>Error:</strong> Please type your comment text.",
            200,
        );
    }
    // wp_check_comment_data_max_lengths with the core column lengths.
    if author.len() > 245 {
        return failure(
            "comment_author_column_length",
            b"<strong>Error:</strong> Your name is too long.",
            200,
        );
    }
    if email.len() > 100 {
        return failure(
            "comment_author_email_column_length",
            b"<strong>Error:</strong> Your email address is too long.",
            200,
        );
    }
    if url.len() > 200 {
        return failure(
            "comment_author_url_column_length",
            b"<strong>Error:</strong> Your URL is too long.",
            200,
        );
    }
    if content.len() > 65525 {
        return failure(
            "comment_content_column_length",
            b"<strong>Error:</strong> Your comment is too long.",
            200,
        );
    }
    let data = CommentData {
        post_id,
        author: addslashes(&author),
        email: addslashes(&email),
        url: addslashes(&url),
        content: addslashes(&content),
        kind: b"comment".to_vec(),
        parent,
        user_id,
        ip: Vec::new(),
        agent: Vec::new(),
        date: Vec::new(),
        date_gmt: Vec::new(),
    };
    let id = match new_comment(ctx, data, kses)? {
        Ok(id) => id,
        Err(error) => return Ok(Err(error)),
    };
    match get_comment(ctx, id)? {
        Some(comment) => Ok(Ok(comment)),
        None => failure(
            "comment_save_error",
            b"<strong>Error:</strong> The comment could not be saved. Please try again later.",
            500,
        ),
    }
}

/// comment.php::wp_new_comment( $commentdata, true ).
fn new_comment(
    ctx: &mut Ctx,
    mut data: CommentData,
    kses: bool,
) -> Result<std::result::Result<i64, Failure>> {
    // $_SERVER values are not slashed; wp_insert_comment unslashes them anyway.
    data.ip = ctx.request_ip.clone().unwrap_or_default().into_bytes();
    data.agent = match ctx.user_agent.as_deref() {
        Some(ua) if std::str::from_utf8(ua).is_ok() => ua.to_vec(),
        Some(ua) => String::from_utf8_lossy(ua).into_owned().into_bytes(),
        None => Vec::new(),
    };
    if data.parent > 0 {
        let status = get_comment(ctx, data.parent)?
            .map(|c| field(&c, "comment_approved"))
            .unwrap_or_default();
        if status != b"1" && status != b"0" {
            data.parent = 0;
        }
    }
    data.ip
        .retain(|b| b.is_ascii_hexdigit() || b":., ".contains(b));
    data.agent.truncate(254);
    data.date = wprs_theme::date::current_time_mysql(ctx, false)
        .map_err(theme)?
        .into_bytes();
    data.date_gmt = wprs_theme::date::current_time_mysql(ctx, true)
        .map_err(theme)?
        .into_bytes();
    let approved = match allow_comment(ctx, &data)? {
        Ok(approved) => approved,
        Err(error) => return Ok(Err(error)),
    };
    let data = filter_comment(ctx, data, kses)?;
    let approved = if approved == Approved::Trash {
        approved
    } else {
        check_comment_data(ctx, &data)?
    };
    // Refuse unported notification branches before the first write.
    crate::comment_notify::check(ctx, data.post_id, &approved.stored())?;
    let id = insert_comment(ctx, &data, &approved)?;
    // do_action( 'comment_post' ): the default notification callbacks.
    crate::comment_notify::comment_post(ctx, id)?;
    Ok(Ok(id))
}

/// comment.php::wp_allow_comment( $commentdata, true ).
fn allow_comment(
    ctx: &mut Ctx,
    data: &CommentData,
) -> Result<std::result::Result<Approved, Failure>> {
    let prefix = ctx.table_prefix();
    let mut dupe = format!(
        "SELECT comment_ID FROM {prefix}comments WHERE comment_post_ID = {} AND comment_parent = '{}' AND comment_approved != 'trash' AND ( comment_author = '{}' ",
        data.post_id,
        data.parent,
        sql_text(&stripslashes(&data.author))?
    );
    if !data.email.is_empty() && data.email != b"0" {
        dupe.push_str(&format!(
            "AND comment_author_email = '{}' ",
            sql_text(&stripslashes(&data.email))?
        ));
    }
    dupe.push_str(&format!(
        ") AND comment_content = '{}' LIMIT 1",
        sql_text(&stripslashes(&data.content))?
    ));
    let duplicate = ctx.query_column(&dupe).map_err(|e| e.to_string())?;
    if duplicate
        .first()
        .is_some_and(|id| !id.is_empty() && id != b"0")
    {
        let message = login::filter(
            ctx,
            "comment_duplicate_message",
            "Duplicate comment detected; it looks as though you&#8217;ve already said that!"
                .as_bytes(),
            &[],
        )?;
        return Ok(Err(Failure {
            code: "comment_duplicate",
            message,
            status: 409,
        }));
    }
    // check_comment_flood -> check_comment_flood_db adds wp_check_comment_flood
    // to wp_is_comment_flood, called with $avoid_die = true.
    if check_flood(ctx, data)? {
        let message = login::filter(
            ctx,
            "comment_flood_message",
            b"You are posting comments too quickly. Slow down.",
            &[],
        )?;
        return Ok(Err(Failure {
            code: "comment_flood",
            message,
            status: 429,
        }));
    }
    check_comment_data(ctx, data).map(Ok)
}

/// comment.php::wp_check_comment_flood( false, $ip, $email, $date, true ).
fn check_flood(ctx: &mut Ctx, data: &CommentData) -> Result<bool> {
    if can(ctx, b"manage_options", &[])? || can(ctx, b"moderate_comments", &[])? {
        return Ok(false);
    }
    let hour_ago = {
        let now = ctx.now() - 3600;
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(now.max(0) as u64);
        // gmdate( 'Y-m-d H:i:s' ).
        let secs = time
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "clock before the epoch")?
            .as_secs() as i64;
        gmdate(secs)
    };
    let (column, user) = if ctx.current_user != 0 {
        ("`user_id`", ctx.current_user.to_string().into_bytes())
    } else {
        ("`comment_author_IP`", data.ip.clone())
    };
    let prefix = ctx.table_prefix();
    let sql = format!(
        "SELECT `comment_date_gmt` FROM `{prefix}comments` WHERE `comment_date_gmt` >= '{hour_ago}' AND ( {column} = '{}' OR `comment_author_email` = '{}' ) ORDER BY `comment_date_gmt` DESC LIMIT 1",
        sql_text(&user)?,
        sql_text(&data.email)?
    );
    let last = ctx.query_column(&sql).map_err(|e| e.to_string())?;
    let Some(last) = last.into_iter().next().filter(|v| !v.is_empty()) else {
        return Ok(false);
    };
    let last = wprs_theme::date::mysql_to_unix(ctx, &last).map_err(theme)?;
    let new = wprs_theme::date::mysql_to_unix(ctx, &data.date_gmt).map_err(theme)?;
    // comment_flood_filter: wp_throttle_comment_flood.
    if new - last < 15 {
        do_action(
            ctx,
            "comment_flood_trigger",
            &[Value::Int(last), Value::Int(new)],
        );
        return Ok(true);
    }
    Ok(false)
}

fn gmdate(timestamp: i64) -> String {
    let days = timestamp.div_euclid(86_400);
    let secs = timestamp.rem_euclid(86_400);
    // Civil-from-days (proleptic Gregorian).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// comment.php::wp_check_comment_data on slashed comment data.
fn check_comment_data(ctx: &mut Ctx, data: &CommentData) -> Result<Approved> {
    if data.user_id != 0 {
        let prefix = ctx.table_prefix();
        let author = ctx
            .query_column(&format!(
                "SELECT post_author FROM {prefix}posts WHERE ID = {} LIMIT 1",
                data.post_id
            ))
            .map_err(|e| e.to_string())?
            .first()
            .map_or(0, |v| int(v));
        if data.user_id == author
            || user_can(ctx, data.user_id, b"moderate_comments", &[]).map_err(|e| e.to_string())?
        {
            return Ok(Approved::Int(1));
        }
    }
    let mut approved = Approved::Int(i64::from(check_comment(ctx, data)?));
    if disallowed(ctx, data)? {
        approved = Approved::Trash;
    }
    Ok(approved)
}

fn matches_word(word: &[u8], subjects: &[&[u8]]) -> Result<bool> {
    let quoted = wprs_php::pcre::preg_quote(word, Some(b'#'));
    let pattern = [b"#".as_slice(), &quoted, b"#iu"].concat();
    for subject in subjects {
        let normalized: std::borrow::Cow<'_, [u8]> = if std::str::from_utf8(subject).is_ok() {
            std::borrow::Cow::Borrowed(subject)
        } else {
            std::borrow::Cow::Owned(String::from_utf8_lossy(subject).into_owned().into_bytes())
        };
        if wprs_php::pcre::preg_match(&pattern, normalized.as_ref())
            .map_err(|e| e.to_string())?
            .is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn key_words(list: &[u8]) -> Vec<Vec<u8>> {
    list.split(|b| *b == b'\n')
        .map(|w| wprs_formatting::protocols::trim(w).to_vec())
        .filter(|w| !w.is_empty() && w != b"0")
        .collect()
}

/// comment.php::check_comment.
fn check_comment(ctx: &mut Ctx, data: &CommentData) -> Result<bool> {
    if option_text(ctx, "comment_moderation")? == b"1" {
        return Ok(false);
    }
    let comment =
        wprs_feeds::content::comment_text(ctx, &data.content, Value::Null).map_err(escape)?;
    let max_links = option(ctx, "comment_max_links")?;
    if max_links.to_bool() {
        let links = wprs_php::pcre::preg_match_all(b"/<a [^>]*href/i", &comment)
            .map_err(|e| e.to_string())?
            .len() as i64;
        if links >= max_links.to_int() {
            return Ok(false);
        }
    }
    let mod_keys = wprs_formatting::protocols::trim(&option_text(ctx, "moderation_keys")?).to_vec();
    if !mod_keys.is_empty() && mod_keys != b"0" {
        for word in key_words(&mod_keys) {
            if matches_word(
                &word,
                &[
                    &data.author,
                    &data.email,
                    &data.url,
                    &comment,
                    &data.ip,
                    &data.agent,
                ],
            )? {
                return Ok(false);
            }
        }
    }
    if option_text(ctx, "comment_previously_approved")? == b"1" {
        if data.kind != b"trackback"
            && data.kind != b"pingback"
            && !data.author.is_empty()
            && !data.email.is_empty()
        {
            let prefix = ctx.table_prefix();
            let unslashed = stripslashes(&data.email);
            let user = ctx
                .query_column(&format!(
                    "SELECT ID FROM {prefix}users WHERE user_email = '{}' LIMIT 1",
                    sql_text(&unslashed)?
                ))
                .map_err(|e| e.to_string())?
                .into_iter()
                .next();
            let ok = match user {
                Some(id) => ctx
                    .query_column(&format!(
                        "SELECT comment_approved FROM {prefix}comments WHERE user_id = {} AND comment_approved = '1' LIMIT 1",
                        int(&id)
                    ))
                    .map_err(|e| e.to_string())?,
                None => ctx
                    .query_column(&format!(
                        "SELECT comment_approved FROM {prefix}comments WHERE comment_author = '{}' AND comment_author_email = '{}' AND comment_approved = '1' LIMIT 1",
                        sql_text(&data.author)?,
                        sql_text(&data.email)?
                    ))
                    .map_err(|e| e.to_string())?,
            };
            let contains = !mod_keys.is_empty()
                && data
                    .email
                    .windows(mod_keys.len())
                    .any(|w| w == mod_keys.as_slice());
            return Ok(ok.first().is_some_and(|v| v == b"1")
                && (mod_keys.is_empty() || mod_keys == b"0" || !contains));
        }
        return Ok(false);
    }
    Ok(true)
}

/// comment.php::wp_check_comment_disallowed_list.
fn disallowed(ctx: &mut Ctx, data: &CommentData) -> Result<bool> {
    let keys = wprs_formatting::protocols::trim(&option_text(ctx, "disallowed_keys")?).to_vec();
    if keys.is_empty() {
        return Ok(false);
    }
    let without_html = wprs_formatting::text::strip_all_tags::<String>(
        &Value::String(data.content.clone()),
        false,
    )
    .map_err(escape)?;
    for word in key_words(&keys) {
        if matches_word(
            &word,
            &[
                &data.author,
                &data.email,
                &data.url,
                &data.content,
                &without_html,
                &data.ip,
                &data.agent,
            ],
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// comment.php::wp_filter_comment with the core save filters.
fn filter_comment(ctx: &mut Ctx, mut data: CommentData, kses: bool) -> Result<CommentData> {
    data.author = pre_comment_author_name(ctx, &data.author).map_err(escape)?;
    data.content = pre_comment_content(ctx, &data.content, kses)?;
    data.url = pre_comment_author_url(ctx, &data.url).map_err(escape)?;
    data.email = pre_comment_author_email(ctx, &data.email).map_err(escape)?;
    Ok(data)
}

/// wp_filter_comment's core string filters for `wp comment update`: the
/// slashed author, email, URL and content after their pre_comment_* filters.
pub fn filter_comment_strings(
    ctx: &mut Ctx,
    author: Vec<u8>,
    email: Vec<u8>,
    url: Vec<u8>,
    content: Vec<u8>,
    kses: bool,
) -> Result<[Vec<u8>; 4]> {
    let data = CommentData {
        post_id: 0,
        author,
        email,
        url,
        content,
        kind: Vec::new(),
        parent: 0,
        user_id: 0,
        ip: Vec::new(),
        agent: Vec::new(),
        date: Vec::new(),
        date_gmt: Vec::new(),
    };
    let data = filter_comment(ctx, data, kses)?;
    Ok([data.author, data.email, data.url, data.content])
}

/// Refuses extra callbacks on the comment object hooks (see OBJECT_HOOKS).
pub fn require_object_hooks_unhooked(ctx: &mut Ctx, extra: &[&str]) -> Result<()> {
    require_unhooked(ctx, OBJECT_HOOKS)?;
    require_unhooked(ctx, extra)
}

/// apply_filters( 'pre_comment_content', $content ): convert_invalid_entities,
/// wp_filter_kses (kses_init), _wp_kses_sanitize_note_mention_classes (11),
/// wp_rel_ugc (15), balanceTags (50).
pub(crate) fn pre_comment_content(ctx: &mut Ctx, slashed: &[u8], kses: bool) -> Result<Vec<u8>> {
    let mut text = convert_invalid_entities(slashed);
    if kses {
        text = wp_filter_kses(ctx, &text, b"pre_comment_content").map_err(escape)?;
        // _wp_kses_sanitize_note_mention_classes.
        let mut processor = wprs_html::tag_processor::TagProcessor::new(stripslashes(&text));
        let query = wprs_html::tag_processor::Query {
            tag_name: Some(b"SPAN".to_vec()),
            ..Default::default()
        };
        while processor.next_tag(Some(&query)) {
            for token in processor.class_list() {
                let mention = token == b"wp-note-mention"
                    || (token.starts_with(b"user-")
                        && token.len() > 5
                        && token[5] != b'0'
                        && token[5..].iter().all(u8::is_ascii_digit));
                if !mention {
                    processor.remove_class(&token);
                }
            }
        }
        text = addslashes(&processor.get_updated_html());
    }
    text = rel_ugc(ctx, &text)?;
    if option(ctx, "use_balanceTags")?.to_int() == 1 {
        text = wprs_formatting::balance::force_balance_tags(&text).map_err(|e| e.to_string())?;
    }
    Ok(text)
}

/// formatting.php::wp_rel_ugc.
fn rel_ugc(ctx: &mut Ctx, slashed: &[u8]) -> Result<Vec<u8>> {
    let text = stripslashes(slashed);
    let matches =
        wprs_php::pcre::preg_match_all(b"|<a (.+?)>|i", &text).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(text.len());
    let mut last = 0;
    for groups in matches {
        let (start, end) = groups[0].ok_or("rel_ugc match")?;
        let (inner_start, inner_end) = groups[1].ok_or("rel_ugc group")?;
        out.extend_from_slice(&text[last..start]);
        out.extend(rel_callback(
            ctx,
            &text[inner_start..inner_end],
            "nofollow ugc",
        )?);
        last = end;
    }
    out.extend_from_slice(&text[last..]);
    Ok(addslashes(&out))
}

/// formatting.php::wp_rel_callback.
fn rel_callback(ctx: &mut Ctx, inner: &[u8], rel: &str) -> Result<Vec<u8>> {
    let mut text = inner.to_vec();
    let protocols =
        wprs_formatting::protocols::allowed_protocols(ctx).map_err(|e| e.to_string())?;
    let atts = wprs_formatting::kses::hair(ctx, inner, &protocols).map_err(|e| e.to_string())?;
    let attr = |name: &str| -> Option<PhpArray> {
        match atts.get(&k(name)) {
            Some(Value::Array(a)) => Some(a.clone()),
            _ => None,
        }
    };
    let value = |a: &PhpArray| match a.get(&k("value")) {
        Some(Value::String(v)) => v.clone(),
        _ => Vec::new(),
    };
    let mut rel = rel.as_bytes().to_vec();
    if let Some(href) = attr("href").filter(|a| !a.is_empty()) {
        let link = value(&href);
        if wprs_feeds::clickable::is_internal_link(ctx, &link).map_err(escape)? {
            let replaced = String::from_utf8_lossy(&rel).replace("nofollow", "");
            rel = wprs_formatting::protocols::trim(replaced.as_bytes()).to_vec();
        }
    }
    if let Some(existing) = attr("rel").filter(|a| !a.is_empty()) {
        let mut parts: Vec<Vec<u8>> = value(&existing)
            .split(|b| *b == b' ')
            .map(|p| wprs_formatting::protocols::trim(p).to_vec())
            .collect();
        for part in rel.split(|b| *b == b' ') {
            parts.push(wprs_formatting::protocols::trim(part).to_vec());
        }
        let mut unique: Vec<Vec<u8>> = Vec::new();
        for part in parts {
            if !unique.contains(&part) {
                unique.push(part);
            }
        }
        rel = unique.join(&b' ');
        let mut html = Vec::new();
        for (name, value_array) in atts.iter() {
            if *name == k("rel") {
                continue;
            }
            let Value::Array(a) = value_array else {
                continue;
            };
            let name = match name {
                Key::String(n) => n.clone(),
                Key::Int(n) => n.to_string().into_bytes(),
            };
            if matches!(a.get(&k("vless")), Some(Value::String(v)) if v == b"y") {
                html.extend_from_slice(&name);
                html.push(b' ');
            } else {
                let escaped = wprs_feeds::content::esc_attr(ctx, &value(a)).map_err(escape)?;
                html.extend_from_slice(&name);
                html.extend_from_slice(b"=\"");
                html.extend(escaped);
                html.extend_from_slice(b"\" ");
            }
        }
        text = wprs_formatting::protocols::trim(&html).to_vec();
    }
    let rel_attr = if rel.is_empty() || rel == b"0" {
        Vec::new()
    } else {
        let escaped = wprs_feeds::content::esc_attr(ctx, &rel).map_err(escape)?;
        [b" rel=\"".as_slice(), &escaped, b"\""].concat()
    };
    Ok([b"<a ".as_slice(), &text, &rel_attr, b">"].concat())
}

/// comment.php::wp_insert_comment, wp_update_comment_count_now and the
/// request cache invalidation; the row and the count update share one
/// transaction.
fn insert_comment(ctx: &mut Ctx, data: &CommentData, approved: &Approved) -> Result<i64> {
    let fields: Vec<(&str, Field)> = vec![
        ("comment_post_ID", Field::Int(data.post_id)),
        ("comment_author_IP", Field::text(stripslashes(&data.ip))),
        ("comment_author", Field::text(stripslashes(&data.author))),
        (
            "comment_author_email",
            Field::text(stripslashes(&data.email)),
        ),
        ("comment_author_url", Field::text(stripslashes(&data.url))),
        ("comment_date", Field::text(stripslashes(&data.date))),
        (
            "comment_date_gmt",
            Field::text(stripslashes(&data.date_gmt)),
        ),
        ("comment_content", Field::text(stripslashes(&data.content))),
        ("comment_karma", Field::Int(0)),
        ("comment_approved", Field::text(approved.stored())),
        ("comment_agent", Field::text(stripslashes(&data.agent))),
        ("comment_type", Field::text(stripslashes(&data.kind))),
        ("comment_parent", Field::Int(data.parent)),
        ("user_id", Field::Int(data.user_id)),
    ];
    ctx.query_rows("START TRANSACTION")
        .map_err(|e| e.to_string())?;
    let result = (|| -> Result<i64> {
        let id = ctx
            .insert_row("comments", &fields)
            .map_err(|e| e.to_string())? as i64;
        if *approved == Approved::Int(1) {
            update_comment_count(ctx, data.post_id)?;
        }
        Ok(id)
    })();
    match result {
        Ok(id) => {
            ctx.query_rows("COMMIT").map_err(|e| e.to_string())?;
            // clean_comment_cache / clean_post_cache: the request object cache.
            ctx.cache.flush();
            Ok(id)
        }
        Err(error) => {
            let _ = ctx.query_rows("ROLLBACK");
            Err(error)
        }
    }
}

/// comment.php::wp_update_comment_count_now.
fn update_comment_count(ctx: &mut Ctx, post_id: i64) -> Result<()> {
    let prefix = ctx.table_prefix();
    let Some(post) = get_post(ctx, post_id)? else {
        return Ok(());
    };
    let kind = String::from_utf8_lossy(&field(&post, "post_type")).into_owned();
    require_unhooked(ctx, &[&format!("edit_post_{kind}")])?;
    let count = ctx
        .query_column(&format!(
            "SELECT COUNT(*) FROM {prefix}comments WHERE comment_post_ID = {post_id} AND comment_approved = '1' AND comment_type NOT IN ( 'note', 'reaction' )"
        ))
        .map_err(|e| e.to_string())?
        .first()
        .map_or(0, |v| int(v));
    ctx.update_rows(
        "posts",
        &[("comment_count", Field::Int(count))],
        &[("ID", Field::Int(post_id))],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// prepare_item_for_database's comment_author_IP without `author_ip`:
/// REMOTE_ADDR when rest_is_ip_address accepts it, else 127.0.0.1.
fn rest_remote_ip(ctx: &Ctx) -> Vec<u8> {
    ctx.request_ip
        .clone()
        .filter(|ip| ip.parse::<std::net::IpAddr>().is_ok())
        .unwrap_or_else(|| "127.0.0.1".into())
        .into_bytes()
}

/// WP_REST_Comments_Controller::create_item's write: wp_allow_comment on
/// the unslashed comment, then wp_filter_comment( wp_slash( ... ) ) and
/// wp_insert_comment. No comment_post action runs, so no notification.
pub(crate) fn insert_rest_comment(
    ctx: &mut Ctx,
    comment: &wprs_rest::NewRestComment,
) -> Result<wprs_rest::CommentInsert> {
    require_unhooked(ctx, OBJECT_HOOKS)?;
    let ip = match &comment.ip {
        Some(ip) => ip.clone(),
        None => rest_remote_ip(ctx),
    };
    let date = match &comment.date {
        Some(date) => date.clone(),
        None => wprs_theme::date::current_time_mysql(ctx, false)
            .map_err(theme)?
            .into_bytes(),
    };
    let data = CommentData {
        post_id: comment.post_id,
        author: comment.author.clone(),
        email: comment.email.clone(),
        url: comment.url.clone(),
        content: comment.content.clone(),
        kind: if comment.note {
            b"note".to_vec()
        } else {
            b"comment".to_vec()
        },
        parent: comment.parent,
        user_id: comment.user_id,
        ip,
        // $request->get_header( 'user_agent' ).
        agent: if comment.agent.is_empty() {
            ctx.user_agent.clone().unwrap_or_default()
        } else {
            comment.agent.clone()
        },
        date,
        date_gmt: comment.date_gmt.clone(),
    };
    // Notes skip the duplicate and flood checks: comment_approved is '1'.
    let approved = if comment.note {
        Approved::Int(1)
    } else {
        match allow_comment(ctx, &data)? {
            Ok(approved) => approved,
            Err(failure) => {
                return Ok(wprs_rest::CommentInsert::Refused {
                    code: failure.code,
                    message: failure.message,
                });
            }
        }
    };
    if comment.note {
        crate::comment_notify::note_check(ctx, data.user_id, data.post_id, &data.content, true)?;
    }
    let kses = !can(ctx, b"unfiltered_html", &[])?;
    let slashed = CommentData {
        author: addslashes(&data.author),
        email: addslashes(&data.email),
        url: addslashes(&data.url),
        content: addslashes(&data.content),
        ip: addslashes(&data.ip),
        agent: addslashes(&data.agent),
        ..data
    };
    let filtered = filter_comment(ctx, slashed, kses)?;
    let id = insert_comment(ctx, &filtered, &approved)?;
    Ok(wprs_rest::CommentInsert::Inserted(id))
}

/// comment.php::wp_update_comment( wp_slash( $prepared_args ), true ) for
/// WP_REST_Comments_Controller::update_item.
pub(crate) fn update_rest_comment(
    ctx: &mut Ctx,
    update: &wprs_rest::RestCommentUpdate,
) -> Result<bool> {
    require_unhooked(ctx, OBJECT_HOOKS)?;
    require_unhooked(
        ctx,
        &[
            "comment_save_pre",
            "wp_update_comment_data",
            "edit_comment",
            "transition_comment_status",
        ],
    )?;
    let Some(old) = get_comment(ctx, update.id)? else {
        return Ok(false);
    };
    let stored_user = int(&field(&old, "user_id"));
    let user_id = update.user_id.unwrap_or(stored_user);
    // kses_init already filters for users without unfiltered_html; else
    // wp_update_comment adds wp_filter_kses when the comment's author lacks it.
    let kses = !can(ctx, b"unfiltered_html", &[])?
        || !user_can(ctx, stored_user, b"unfiltered_html", &[]).map_err(|e| e.to_string())?;
    let ip = match &update.ip {
        Some(ip) => ip.clone(),
        None => rest_remote_ip(ctx),
    };
    let agent = update
        .agent
        .clone()
        .or_else(|| ctx.user_agent.clone().filter(|a| !a.is_empty()));
    // array_merge( wp_slash( $comment ), wp_slash( $prepared_args ) ).
    let slashed = |v: Vec<u8>| addslashes(&v);
    let data = CommentData {
        post_id: update
            .post_id
            .unwrap_or_else(|| int(&field(&old, "comment_post_ID"))),
        author: slashed(
            update
                .author
                .clone()
                .unwrap_or_else(|| field(&old, "comment_author")),
        ),
        email: slashed(
            update
                .email
                .clone()
                .unwrap_or_else(|| field(&old, "comment_author_email")),
        ),
        url: slashed(
            update
                .url
                .clone()
                .unwrap_or_else(|| field(&old, "comment_author_url")),
        ),
        content: slashed(
            update
                .content
                .clone()
                .unwrap_or_else(|| field(&old, "comment_content")),
        ),
        kind: slashed(field(&old, "comment_type")),
        parent: update
            .parent
            .unwrap_or_else(|| int(&field(&old, "comment_parent"))),
        user_id,
        ip: slashed(ip),
        agent: slashed(agent.unwrap_or_else(|| field(&old, "comment_agent"))),
        date: slashed(
            update
                .date
                .clone()
                .unwrap_or_else(|| field(&old, "comment_date")),
        ),
        date_gmt: slashed(field(&old, "comment_date_gmt")),
    };
    let data = filter_comment(ctx, data, kses)?;
    // wp_unslash, then comment_save_pre's core convert_invalid_entities
    // (and balanceTags with use_balanceTags).
    let mut content = convert_invalid_entities(&stripslashes(&data.content));
    if option(ctx, "use_balanceTags")?.to_int() == 1 {
        content =
            wprs_formatting::balance::force_balance_tags(&content).map_err(|e| e.to_string())?;
    }
    let date = stripslashes(&data.date);
    let date_gmt = wprs_rest::gmt_from_date(ctx, &date).map_err(|e| e.to_string())?;
    if field(&old, "comment_type") == b"note" {
        crate::comment_notify::note_check(ctx, data.user_id, data.post_id, &content, false)?;
    }
    let fields: Vec<(&str, Field)> = vec![
        ("comment_post_ID", Field::Int(data.post_id)),
        ("comment_author", Field::text(stripslashes(&data.author))),
        (
            "comment_author_email",
            Field::text(stripslashes(&data.email)),
        ),
        ("comment_author_url", Field::text(stripslashes(&data.url))),
        ("comment_author_IP", Field::text(stripslashes(&data.ip))),
        ("comment_date", Field::text(date)),
        ("comment_date_gmt", Field::text(date_gmt)),
        ("comment_content", Field::text(content)),
        ("comment_karma", Field::text(field(&old, "comment_karma"))),
        (
            "comment_approved",
            Field::text(field(&old, "comment_approved")),
        ),
        ("comment_agent", Field::text(stripslashes(&data.agent))),
        ("comment_type", Field::text(stripslashes(&data.kind))),
        ("comment_parent", Field::Int(data.parent)),
        ("user_id", Field::Int(data.user_id)),
    ];
    ctx.update_rows(
        "comments",
        &fields,
        &[("comment_ID", Field::Int(update.id))],
    )
    .map_err(|e| e.to_string())?;
    // clean_comment_cache, then wp_update_comment_count.
    ctx.cache.flush();
    update_comment_count(ctx, data.post_id)?;
    // wp_transition_comment_status always fires comment_{status}_{type}.
    let old_approved_raw = field(&old, "comment_approved");
    let status: std::borrow::Cow<'_, str> = match old_approved_raw.as_slice() {
        b"1" => std::borrow::Cow::Borrowed("approved"),
        b"0" => std::borrow::Cow::Borrowed("unapproved"),
        b"spam" => std::borrow::Cow::Borrowed("spam"),
        b"trash" => std::borrow::Cow::Borrowed("trash"),
        other => std::borrow::Cow::Owned(lossy(other)),
    };
    let kind = lossy(&field(&old, "comment_type"));
    require_unhooked(ctx, &[&format!("comment_{status}_{kind}")])?;
    Ok(true)
}

/// wp_new_comment( $commentdata ) for wp_ajax_replyto_comment().
/// Returns `Ok(Ok(id))` on insert, or `Ok(Err((message, status)))` on a
/// WP_Error / wp_die failure (e.g. duplicate or flood).
#[allow(clippy::too_many_arguments)]
pub fn insert_admin_reply(
    ctx: &mut Ctx,
    post_id: i64,
    author: Vec<u8>,
    email: Vec<u8>,
    url: Vec<u8>,
    content: Vec<u8>,
    kind: Vec<u8>,
    parent: i64,
    user_id: i64,
    kses: bool,
) -> Result<std::result::Result<i64, (Vec<u8>, u16)>> {
    require_unhooked(ctx, OBJECT_HOOKS)?;
    let data = CommentData {
        post_id,
        author: addslashes(&author),
        email: addslashes(&email),
        url: addslashes(&url),
        content,
        kind,
        parent,
        user_id,
        ip: Vec::new(),
        agent: Vec::new(),
        date: Vec::new(),
        date_gmt: Vec::new(),
    };
    match new_comment(ctx, data, kses)? {
        Ok(id) => Ok(Ok(id)),
        Err(f) => {
            let status = u16::try_from(f.status).unwrap_or(200);
            Ok(Err((f.message, status)))
        }
    }
}

/// `wp_new_comment( $commentdata )` for `wp-trackback.php` (`$wp_error = false`).
///
/// Expects `author` (`$blog_name`), `url` (`$trackback_url`), and `content`
/// (`"<strong>$title</strong>\n\n$excerpt"`) already slashed exactly as
/// `wp-trackback.php` prepares them. Returns `Ok(Ok(id))` on insert, or
/// `Ok(Err((message, status)))` on duplicate (409) or flood (429).
pub(crate) fn insert_trackback(
    ctx: &mut Ctx,
    post_id: i64,
    author: Vec<u8>,
    url: Vec<u8>,
    content: Vec<u8>,
) -> Result<std::result::Result<i64, (Vec<u8>, i64)>> {
    require_unhooked(ctx, OBJECT_HOOKS)?;
    let data = CommentData {
        post_id,
        author,
        email: Vec::new(),
        url,
        content,
        kind: b"trackback".to_vec(),
        parent: 0,
        user_id: 0,
        ip: Vec::new(),
        agent: Vec::new(),
        date: Vec::new(),
        date_gmt: Vec::new(),
    };
    match new_comment(ctx, data, true)? {
        Ok(id) => Ok(Ok(id)),
        Err(f) => Ok(Err((f.message, f.status))),
    }
}

/// Fields for `wp_update_comment()` from `edit_comment()` (already slashed as
/// in `$_POST`).
pub struct AdminCommentUpdate {
    pub id: i64,
    pub post_id: Option<i64>,
    pub author: Option<Vec<u8>>,
    pub email: Option<Vec<u8>>,
    pub url: Option<Vec<u8>>,
    pub content: Option<Vec<u8>>,
    pub approved: Option<Vec<u8>>,
    pub parent: Option<i64>,
    pub date: Option<Vec<u8>>,
}

/// comment.php::wp_update_comment( $_POST, true ) for `edit_comment()`.
pub fn update_admin_comment(ctx: &mut Ctx, update: &AdminCommentUpdate) -> Result<bool> {
    update_admin_comment_rows(ctx, update).map(|_| true)
}

/// Same as [`update_admin_comment`], returning the number of rows updated
/// (matching `$wpdb->update` / `wp_update_comment()`).
pub fn update_admin_comment_rows(ctx: &mut Ctx, update: &AdminCommentUpdate) -> Result<u64> {
    require_unhooked(ctx, OBJECT_HOOKS)?;
    require_unhooked(
        ctx,
        &[
            "comment_save_pre",
            "wp_update_comment_data",
            "edit_comment",
            "transition_comment_status",
        ],
    )?;
    let Some(old) = get_comment(ctx, update.id)? else {
        return Ok(0);
    };
    let stored_user = int(&field(&old, "user_id"));
    let kses = !can(ctx, b"unfiltered_html", &[])?
        || !user_can(ctx, stored_user, b"unfiltered_html", &[]).map_err(|e| e.to_string())?;
    let slashed = |v: Vec<u8>| addslashes(&v);
    let data = CommentData {
        post_id: update
            .post_id
            .unwrap_or_else(|| int(&field(&old, "comment_post_ID"))),
        author: update
            .author
            .clone()
            .unwrap_or_else(|| slashed(field(&old, "comment_author"))),
        email: update
            .email
            .clone()
            .unwrap_or_else(|| slashed(field(&old, "comment_author_email"))),
        url: update
            .url
            .clone()
            .unwrap_or_else(|| slashed(field(&old, "comment_author_url"))),
        content: update
            .content
            .clone()
            .unwrap_or_else(|| slashed(field(&old, "comment_content"))),
        kind: slashed(field(&old, "comment_type")),
        parent: update
            .parent
            .unwrap_or_else(|| int(&field(&old, "comment_parent"))),
        user_id: stored_user,
        ip: slashed(field(&old, "comment_author_IP")),
        agent: slashed(field(&old, "comment_agent")),
        date: update
            .date
            .clone()
            .unwrap_or_else(|| slashed(field(&old, "comment_date"))),
        date_gmt: slashed(field(&old, "comment_date_gmt")),
    };
    let data = filter_comment(ctx, data, kses)?;
    let mut content = convert_invalid_entities(&stripslashes(&data.content));
    if option(ctx, "use_balanceTags")?.to_int() == 1 {
        content =
            wprs_formatting::balance::force_balance_tags(&content).map_err(|e| e.to_string())?;
    }
    let date = stripslashes(&data.date);
    let date_gmt = wprs_rest::gmt_from_date(ctx, &date).map_err(|e| e.to_string())?;
    let old_approved = field(&old, "comment_approved");
    let new_approved = match &update.approved {
        Some(raw) => {
            let unslashed = stripslashes(raw);
            match unslashed.as_slice() {
                b"approve" | b"1" => b"1".to_vec(),
                b"hold" | b"0" => b"0".to_vec(),
                b"spam" => b"spam".to_vec(),
                b"trash" => b"trash".to_vec(),
                _ => old_approved.clone(),
            }
        }
        None => old_approved.clone(),
    };
    let fields: Vec<(&str, Field)> = vec![
        ("comment_post_ID", Field::Int(data.post_id)),
        ("comment_author", Field::text(stripslashes(&data.author))),
        (
            "comment_author_email",
            Field::text(stripslashes(&data.email)),
        ),
        ("comment_author_url", Field::text(stripslashes(&data.url))),
        ("comment_author_IP", Field::text(stripslashes(&data.ip))),
        ("comment_date", Field::text(date)),
        ("comment_date_gmt", Field::text(date_gmt)),
        ("comment_content", Field::text(content)),
        ("comment_karma", Field::text(field(&old, "comment_karma"))),
        ("comment_approved", Field::text(new_approved.clone())),
        ("comment_agent", Field::text(stripslashes(&data.agent))),
        ("comment_type", Field::text(stripslashes(&data.kind))),
        ("comment_parent", Field::Int(data.parent)),
        ("user_id", Field::Int(data.user_id)),
    ];
    let rows = ctx
        .update_rows(
            "comments",
            &fields,
            &[("comment_ID", Field::Int(update.id))],
        )
        .map_err(|e| e.to_string())?;
    ctx.cache.flush();
    update_comment_count(ctx, data.post_id)?;
    let status: std::borrow::Cow<'_, str> = match new_approved.as_slice() {
        b"1" => std::borrow::Cow::Borrowed("approved"),
        b"0" => std::borrow::Cow::Borrowed("unapproved"),
        b"spam" => std::borrow::Cow::Borrowed("spam"),
        b"trash" => std::borrow::Cow::Borrowed("trash"),
        other => std::borrow::Cow::Owned(lossy(other)),
    };
    let kind = lossy(&field(&old, "comment_type"));
    require_unhooked(ctx, &[&format!("comment_{status}_{kind}")])?;
    Ok(rows)
}
