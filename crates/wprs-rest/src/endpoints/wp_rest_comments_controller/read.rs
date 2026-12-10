//! WP_REST_Comments_Controller read permissions and responses, plus
//! get_comment_link and get_page_of_comment.
use crate::posts::{check_read_permission as check_post_read, get_post, row_object};
use crate::url::{add_query_arg, rest_url};
use crate::{
    Links, Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, add_link,
    assoc, for_collection, list, require_unhooked, string_of, text, unsupported,
};
use wprs_feeds::content;
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;
use wprs_query::wp_query::post_field;

fn field(row: &Row, name: &str) -> Vec<u8> {
    post_field(row, name).unwrap_or_default().to_vec()
}
fn int(bytes: &[u8]) -> i64 {
    Value::String(bytes.to_vec()).to_int()
}
fn quote(bytes: &[u8]) -> Result<String, RestError> {
    // Stored MySQL datetimes only; anything else is not ported.
    if !bytes
        .iter()
        .all(|c| c.is_ascii_digit() || matches!(c, b'-' | b':' | b' '))
    {
        return unsupported("non-datetime comment dates in SQL");
    }
    Ok(format!("'{}'", String::from_utf8_lossy(bytes)))
}

fn require_comment_filters_unhooked<C: RestContext>(ctx: &mut C) -> Result<(), RestError> {
    for name in [
        "get_comment",
        "pre_get_comments",
        "comments_pre_query",
        "comments_clauses",
        "the_comments",
        "found_comments_query",
        "parse_comment_query",
        "get_comment_metadata",
        "get_page_of_comment_query_args",
    ] {
        require_unhooked(ctx, name)?;
    }
    Ok(())
}

pub(crate) fn get_comment<C: RestContext>(ctx: &mut C, id: i64) -> Result<Option<Row>, RestError> {
    if id <= 0 {
        return Ok(None);
    }
    require_comment_filters_unhooked(ctx)?;
    Ok(wprs_query::cache::get_comment(ctx, id)?)
}

/// WP_REST_Posts_Controller::can_access_password_content, consulted only
/// when the request names one post or a single comment (`requested`).
fn password_access<C: RestContext>(
    ctx: &mut C,
    post: &Row,
    q: &crate::params::Query,
    requested: bool,
) -> Result<bool, RestError> {
    let password = field(post, "post_password");
    if !requested || password.is_empty() {
        return Ok(false);
    }
    let id = int(&field(post, "ID"));
    if q.edit && crate::can(ctx, b"edit_post", &[Value::Int(id)])? {
        return Ok(true);
    }
    Ok(crate::posts::request_password(q)?
        .is_some_and(|p| wprs_auth::cookie::constant_time_eq(&p, &password)))
}

/// WP_REST_Comments_Controller::check_read_post_permission; `access` is
/// password_access (the post_password_required __return_false filter).
pub(crate) fn check_read_post_permission_for<C: RestContext>(
    ctx: &mut C,
    post: &Row,
    access: bool,
) -> Result<bool, RestError> {
    if !matches!(field(post, "post_type").as_slice(), b"post" | b"page") {
        return unsupported("comment reads on other post types");
    }
    let id = int(&field(post, "ID"));
    if !access && content::post_password_required(ctx, post) {
        return crate::can(ctx, b"edit_post", &[Value::Int(id)]);
    }
    check_post_read(ctx, post)
}

/// WP_REST_Comments_Controller::check_read_permission.
fn check_read_permission<C: RestContext>(
    ctx: &mut C,
    comment: &Row,
    q: &crate::params::Query,
    requested: bool,
) -> Result<bool, RestError> {
    let post_id = int(&field(comment, "comment_post_ID"));
    if field(comment, "comment_type") != b"note"
        && post_id != 0
        && let Some(post) = get_post(ctx, post_id)?
        && {
            let access = password_access(ctx, &post, q, requested)?;
            check_read_post_permission_for(ctx, &post, access)?
        }
        && int(&field(comment, "comment_approved")) == 1
    {
        return Ok(true);
    }
    let user = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx);
    if user == 0 {
        return Ok(false);
    }
    if post_id == 0 && !crate::can(ctx, b"moderate_comments", &[])? {
        return Ok(false);
    }
    let author = int(&field(comment, "user_id"));
    if author != 0 && author as u64 == user {
        return Ok(true);
    }
    let id = int(&field(comment, "comment_ID"));
    crate::can(ctx, b"edit_comment", &[Value::Int(id)])
}

fn invalid_id() -> RestErrorResponse {
    RestErrorResponse {
        code: "rest_comment_invalid_id",
        message: "Invalid comment ID.",
        status: 404,
    }
}

/// get_comment + get_item_permissions_check.
fn controller_comment<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
) -> Result<Result<Row, RestErrorResponse>, RestError> {
    let id = int(matched.param("id").unwrap_or_default());
    let Some(comment) = get_comment(ctx, id)? else {
        return Ok(Err(invalid_id()));
    };
    let post_id = int(&field(&comment, "comment_post_ID"));
    if post_id != 0 && get_post(ctx, post_id)?.is_none() {
        return Ok(Err(RestErrorResponse {
            code: "rest_post_invalid_id",
            message: "Invalid post ID.",
            status: 404,
        }));
    }
    Ok(Ok(comment))
}

pub(crate) fn get_item_permission<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let comment = match controller_comment(ctx, matched)? {
        Ok(comment) => comment,
        Err(error) => return Ok(Err(error)),
    };
    // Note comments re-map the edit context to edit_comment.
    if q.edit {
        let id = int(&field(&comment, "comment_ID"));
        let allowed = if field(&comment, "comment_type") == b"note" {
            crate::can(ctx, b"edit_comment", &[Value::Int(id)])?
        } else {
            crate::can(ctx, b"moderate_comments", &[])?
        };
        if !allowed {
            return Ok(Err(RestErrorResponse {
                code: "rest_forbidden_context",
                message: "Sorry, you are not allowed to edit comments.",
                status: crate::auth_required_code(ctx),
            }));
        }
    }
    // A single comment: ! empty( $request['id'] ).
    if !check_read_permission(ctx, &comment, q, true)? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_read",
            message: "Sorry, you are not allowed to read this comment.",
            status: crate::auth_required_code(ctx),
        }));
    }
    let post_id = int(&field(&comment, "comment_post_ID"));
    if let Some(post) = get_post(ctx, post_id)?
        && {
            let access = password_access(ctx, &post, q, true)?;
            !check_read_post_permission_for(ctx, &post, access)?
        }
    {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_read_post",
            message: "Sorry, you are not allowed to read the post for this comment.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

fn option_int<C: RestContext>(ctx: &mut C, name: &str) -> Result<i64, RestError> {
    Ok(wprs_options::get(ctx, name, None)?.to_int())
}

/// comment.php::get_page_of_comment for a logged-out visitor without an
/// unapproved-comment cookie or moderation hash.
fn page_of_comment<C: RestContext>(
    ctx: &mut C,
    comment: &Row,
    per_page: i64,
) -> Result<i64, RestError> {
    let mut page = None;
    if per_page < 1 {
        page = Some(1);
    }
    let mut comment = comment.clone();
    if page.is_none() {
        let max_depth = if wprs_options::get(ctx, "thread_comments", None)?.to_bool() {
            option_int(ctx, "thread_comments_depth")?
        } else {
            -1
        };
        while max_depth > 1 && field(&comment, "comment_parent") != b"0" {
            let parent = int(&field(&comment, "comment_parent"));
            let Some(parent) = get_comment(ctx, parent)? else {
                return apply_page_filter(ctx, 0, parent);
            };
            comment = parent;
        }
        let prefix = ctx.table_prefix();
        let post_id = int(&field(&comment, "comment_post_ID"));
        let before = quote(&field(&comment, "comment_date_gmt"))?;
        let sql = format!(
            "SELECT COUNT(*) FROM {prefix}comments WHERE ( comment_approved = '1' ) AND comment_post_ID = {post_id} AND comment_parent = 0 AND ( {prefix}comments.comment_date_gmt < {before} ) "
        );
        let cache_key = format!("rest_page_of_comment:{sql}");
        let older = wprs_query::cache::cached_comment_count(ctx, &cache_key, &sql)?;
        page = Some(if older == 0 {
            1
        } else {
            (older + 1 + per_page - 1) / per_page
        });
    }
    apply_page_filter(ctx, page.unwrap_or(1), int(&field(&comment, "comment_ID")))
}

fn apply_page_filter<C: RestContext>(ctx: &mut C, page: i64, id: i64) -> Result<i64, RestError> {
    require_unhooked(ctx, "get_page_of_comment")?;
    let _ = id;
    Ok(page)
}

/// comment-template.php::get_comment_link with default arguments outside the
/// comment loop.
fn comment_link<C: RestContext>(ctx: &mut C, comment: &Row) -> Result<Vec<u8>, RestError> {
    let post_id = int(&field(comment, "comment_post_ID"));
    // get_permalink( $comment->comment_post_ID ) is false for a missing post
    // (post 0 would fall back to the global post).
    let (mut link, missing) = match get_post(ctx, post_id)? {
        Some(post) => (content::get_permalink(ctx, &post)?, false),
        None if post_id == 0 && ctx.feed_state().post.is_some() => {
            return unsupported("comment links for post 0 with a global post");
        }
        None => (Vec::new(), true),
    };
    let page_comments = wprs_options::get(ctx, "page_comments", None)?.to_bool();
    let per_page = if page_comments {
        option_int(ctx, "comments_per_page")?
    } else {
        0
    };
    let mut cpage = page_of_comment(ctx, comment, per_page)?;
    if wprs_options::get(ctx, "default_comments_page", None)? == text(b"oldest") && cpage == 1 {
        cpage = 0;
    }
    let using_permalinks = wprs_options::get(ctx, "permalink_structure", None)?.to_bool();
    if cpage != 0 && page_comments {
        if using_permalinks {
            // trailingslashit( $link ) . $wp_rewrite->comments_pagination_base . '-' . $cpage.
            while matches!(link.last(), Some(b'/' | b'\\')) {
                link.pop();
            }
            link.extend_from_slice(format!("/comment-page-{cpage}").as_bytes());
        } else {
            // add_query_arg( 'cpage', $cpage, false ) works on REQUEST_URI.
            if missing {
                link = wprs_feeds::FeedContext::request_uri(ctx);
            }
            link = add_query_arg(ctx, &[(b"cpage".to_vec(), Value::Int(cpage))], &link)?;
        }
    }
    if using_permalinks {
        link = wprs_feeds::permalinks::user_trailingslashit(ctx, link, "comment")?;
    }
    let id = int(&field(comment, "comment_ID"));
    link.extend_from_slice(format!("#comment-{id}").as_bytes());
    require_unhooked(ctx, "get_comment_link")?;
    Ok(link)
}

/// get_comment_type.
fn comment_type<C: RestContext>(ctx: &mut C, comment: &Row) -> Result<Vec<u8>, RestError> {
    let mut kind = field(comment, "comment_type");
    if kind.is_empty() {
        kind = b"comment".to_vec();
    }
    let value = apply_filters(
        ctx,
        "get_comment_type",
        text(&kind),
        &[
            text(&field(comment, "comment_ID")),
            row_object(comment, "WP_Comment"),
        ],
    );
    string_of(value, "get_comment_type")
}

/// The email get_avatar_data hashes for a WP_Comment.
fn avatar_email<C: RestContext>(
    ctx: &mut C,
    comment: &Row,
    kind: &[u8],
) -> Result<Option<Vec<u8>>, RestError> {
    let mut defaults = PhpArray::new();
    defaults.insert(Key::Int(0), text(b"comment"));
    defaults.insert(Key::Int(1), text(b"note"));
    let allowed = apply_filters(ctx, "get_avatar_comment_types", Value::Array(defaults), &[]);
    let is_allowed = match allowed {
        Value::Array(arr) => arr
            .iter()
            .any(|(_, v)| matches!(v, Value::String(s) if s.as_slice() == kind)),
        Value::String(s) => s.as_slice() == kind,
        _ => false,
    };
    if !is_allowed {
        return Ok(None);
    }
    let user_id = int(&field(comment, "user_id"));
    if user_id != 0
        && let Some(email) = wprs_query::cache::get_user_field(ctx, user_id, "user_email")?
    {
        return Ok(Some(email));
    }
    Ok(Some(field(comment, "comment_author_email")))
}

fn status(approved: &[u8]) -> Vec<u8> {
    match approved {
        b"hold" | b"0" => b"hold".to_vec(),
        b"approve" | b"1" => b"approved".to_vec(),
        other => other.to_vec(),
    }
}

/// prepare_item_for_response in the view or edit context (the edit context
/// adds the author email, IP and user agent and the raw content).
pub(crate) fn prepare_item_in<C: RestContext>(
    ctx: &mut C,
    comment: &Row,
    edit: bool,
) -> Result<RestResponse, RestError> {
    require_unhooked(ctx, "rest_prepare_comment")?;
    let id = int(&field(comment, "comment_ID"));
    let object = row_object(comment, "WP_Comment");
    let rendered = content::comment_text(ctx, &field(comment, "comment_content"), object)?;
    let link = comment_link(ctx, comment)?;
    let kind = comment_type(ctx, comment)?;
    let avatars = match avatar_email(ctx, comment, &kind)? {
        Some(email) => crate::users::avatar_urls(ctx, &email)?,
        None => {
            for name in [
                "rest_avatar_sizes",
                "pre_get_avatar_data",
                "get_avatar_data",
                "get_avatar_url",
            ] {
                require_unhooked(ctx, name)?;
            }
            let mut urls = PhpArray::new();
            for size in [24, 48, 96] {
                urls.insert(Key::Int(size), Value::Bool(false));
            }
            Value::Array(urls)
        }
    };
    let meta = crate::comment_note_meta::response(ctx, id)?;
    let mut fields = vec![
        ("id", Value::Int(id)),
        ("post", Value::Int(int(&field(comment, "comment_post_ID")))),
        ("parent", Value::Int(int(&field(comment, "comment_parent")))),
        ("author", Value::Int(int(&field(comment, "user_id")))),
        ("author_name", text(&field(comment, "comment_author"))),
    ];
    if edit {
        fields.push((
            "author_email",
            text(&field(comment, "comment_author_email")),
        ));
    }
    fields.push(("author_url", text(&field(comment, "comment_author_url"))));
    if edit {
        fields.push(("author_ip", text(&field(comment, "comment_author_IP"))));
        fields.push(("author_user_agent", text(&field(comment, "comment_agent"))));
    }
    let content = if edit {
        assoc(vec![
            ("rendered", text(&rendered)),
            ("raw", text(&field(comment, "comment_content"))),
        ])
    } else {
        assoc(vec![("rendered", text(&rendered))])
    };
    fields.extend([
        (
            "date",
            crate::posts::rfc3339(&field(comment, "comment_date"))?,
        ),
        (
            "date_gmt",
            crate::posts::rfc3339(&field(comment, "comment_date_gmt"))?,
        ),
        ("content", content),
        ("link", text(&link)),
        ("status", text(&status(&field(comment, "comment_approved")))),
        ("type", text(&kind)),
        ("author_avatar_urls", avatars),
        ("meta", meta),
    ]);
    let data = assoc(fields);
    let mut response = RestResponse::new(data);
    response.links = prepare_links(ctx, comment)?;
    Ok(response)
}

fn prepare_links<C: RestContext>(ctx: &mut C, comment: &Row) -> Result<Links, RestError> {
    let id = int(&field(comment, "comment_ID"));
    let mut links = Links::new();
    let href = rest_url(ctx, format!("wp/v2/comments/{id}").as_bytes())?;
    add_link(&mut links, "self", href, Vec::new());
    let href = rest_url(ctx, b"wp/v2/comments")?;
    add_link(&mut links, "collection", href, Vec::new());
    let embeddable = || ("embeddable".to_string(), Value::Bool(true));
    let user_id = int(&field(comment, "user_id"));
    if user_id != 0 {
        let href = rest_url(ctx, format!("wp/v2/users/{user_id}").as_bytes())?;
        add_link(&mut links, "author", href, vec![embeddable()]);
    }
    let post_id = int(&field(comment, "comment_post_ID"));
    if post_id != 0
        && let Some(post) = get_post(ctx, post_id)?
    {
        let post_type = field(&post, "post_type");
        let base = match post_type.as_slice() {
            b"post" => "posts",
            b"page" => "pages",
            _ => return unsupported("comment up links for other post types"),
        };
        let href = rest_url(ctx, format!("/wp/v2/{base}/{post_id}").as_bytes())?;
        add_link(
            &mut links,
            "up",
            href,
            vec![embeddable(), ("post_type".into(), text(&post_type))],
        );
    }
    let parent = int(&field(comment, "comment_parent"));
    if parent != 0 {
        let href = rest_url(ctx, format!("wp/v2/comments/{parent}").as_bytes())?;
        add_link(&mut links, "in-reply-to", href, vec![embeddable()]);
    }
    // WP_Comment::get_children(count, type all) with the default status.
    let prefix = ctx.table_prefix();
    let children = ctx
        .query_column(&format!(
            "SELECT COUNT(*) FROM {prefix}comments WHERE ( ( comment_approved = '0' OR comment_approved = '1' ) ) AND comment_parent = {id} "
        ))?
        .first()
        .map_or(0, |n| int(n));
    if children != 0 {
        let mut args = vec![(b"parent".to_vec(), Value::Int(id))];
        if field(comment, "comment_type") == b"note" {
            args.extend([
                (b"type".to_vec(), text(b"note")),
                (b"status".to_vec(), text(b"all")),
            ]);
        }
        let base = rest_url(ctx, b"wp/v2/comments")?;
        let href = add_query_arg(ctx, &args, &base)?;
        add_link(&mut links, "children", href, vec![embeddable()]);
    }
    Ok(links)
}

/// Fields the comments controller keeps in the embed context.
const EMBED: &[(&str, &[&str])] = &[
    ("id", &[]),
    ("author", &[]),
    ("author_name", &[]),
    ("author_url", &[]),
    ("content", &["rendered"]),
    ("date", &[]),
    ("link", &[]),
    ("parent", &[]),
    ("type", &[]),
    ("author_avatar_urls", &[]),
];

/// WP_REST_Comments_Controller::get_items_permissions_check for a logged-out
/// request whose only filter is `post`.
pub(crate) fn get_items_permission<C: RestContext>(
    ctx: &mut C,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let is_note = q.string("type") == Some(b"note".as_slice());
    let posts: Vec<i64> = q.post.iter().flatten().copied().collect();
    // Only a single requested post checks password access.
    let single = posts.len() == 1;
    for &post_id in &posts {
        let post = if post_id > 0 {
            get_post(ctx, post_id)?
        } else {
            None
        };
        if let Some(post) = &post {
            // Notes on an attachment: check_read_post_permission through the
            // attachments controller, then the post type lacks notes support.
            let attachment_note = is_note && field(post, "post_type") == b"attachment";
            let access = password_access(ctx, post, q, single)?;
            let readable = if attachment_note {
                check_attachment_read_permission(ctx, post, access)?
            } else {
                check_read_post_permission_for(ctx, post, access)?
            };
            if !readable {
                return Ok(Err(RestErrorResponse {
                    code: "rest_cannot_read_post",
                    message: "Sorry, you are not allowed to read the post for this comment.",
                    status: crate::auth_required_code(ctx),
                }));
            }
            // check_post_type_supports_notes: post and page declare editor
            // notes support; attachments have no editor support.
            if attachment_note {
                if crate::can(ctx, b"edit_post", &[Value::Int(post_id)])? {
                    return Ok(Err(RestErrorResponse {
                        code: "rest_comment_not_supported_post_type",
                        message: "Sorry, this post type does not support notes.",
                        status: 403,
                    }));
                }
                let forbidden = forbidden_params(q);
                let message = format!("Query parameter not permitted: {}", forbidden.join(", "));
                return Ok(Err(RestErrorResponse {
                    code: "rest_forbidden_param",
                    message: interned(message),
                    status: crate::auth_required_code(ctx),
                }));
            }
        } else if post_id == 0 && !crate::can(ctx, b"moderate_comments", &[])? {
            return Ok(Err(RestErrorResponse {
                code: "rest_cannot_read",
                message: "Sorry, you are not allowed to read comments without a post.",
                status: crate::auth_required_code(ctx),
            }));
        }
    }
    // Re-map edit context capabilities when requesting notes for a post.
    let forbidden_context = RestErrorResponse {
        code: "rest_forbidden_context",
        message: "Sorry, you are not allowed to edit comments.",
        status: crate::auth_required_code(ctx),
    };
    if q.edit && is_note && !posts.is_empty() {
        for &post_id in &posts {
            if !crate::can(ctx, b"edit_post", &[Value::Int(post_id)])? {
                return Ok(Err(forbidden_context));
            }
        }
    } else if q.edit && !crate::can(ctx, b"moderate_comments", &[])? {
        return Ok(Err(forbidden_context));
    }
    if crate::can(ctx, b"edit_posts", &[])? {
        return Ok(Ok(()));
    }
    let forbidden = forbidden_params(q);
    if !forbidden.is_empty() {
        let message = format!("Query parameter not permitted: {}", forbidden.join(", "));
        return Ok(Err(RestErrorResponse {
            code: "rest_forbidden_param",
            message: interned(message),
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

/// The protected query parameters a request sets beyond their defaults.
fn forbidden_params(q: &crate::params::Query) -> Vec<&'static str> {
    let mut forbidden = Vec::new();
    for param in ["author", "author_exclude", "author_email", "type", "status"] {
        let set = match param {
            "status" => match q.statuses.as_deref() {
                Some([only]) if only == b"approve" => false,
                None => false,
                Some(_) => true,
            },
            "type" => q.string(param).unwrap_or(b"comment") != b"comment",
            // The raw value when validation failed (rest_send_allow_header
            // re-runs this check on such requests).
            "author_email" => q
                .raw
                .get(&wprs_php::Key::from_bytes(b"author_email".to_vec()))
                .is_some_and(Value::to_bool),
            _ => q.ints(param).is_some_and(|ids| !ids.is_empty()),
        };
        if set {
            forbidden.push(param);
        }
    }
    forbidden
}

/// check_read_post_permission for an attachment: the password check, then
/// WP_REST_Attachments_Controller::check_read_permission (the posts
/// controller's).
fn check_attachment_read_permission<C: RestContext>(
    ctx: &mut C,
    post: &Row,
    access: bool,
) -> Result<bool, RestError> {
    let id = int(&field(post, "ID"));
    if !access && content::post_password_required(ctx, post) {
        return crate::can(ctx, b"edit_post", &[Value::Int(id)]);
    }
    crate::posts::check_read_permission(ctx, post)
}

pub(crate) fn get_item<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let comment = match controller_comment(ctx, matched)? {
        Ok(comment) => comment,
        Err(error) => return Ok(Err(error)),
    };
    let mut response = prepare_item_in(ctx, &comment, q.edit)?;
    if q.embed {
        response.data = crate::embed_view(response.data, EMBED);
    }
    Ok(Ok(response))
}

/// WP_REST_Comments_Controller::update_item_permissions_check and
/// delete_item_permissions_check: get_comment, then check_edit_permission.
pub(crate) fn write_permission<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    args: &wprs_php::PhpArray,
    delete: bool,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let comment = match controller_comment(ctx, matched)? {
        Ok(comment) => comment,
        Err(error) => return Ok(Err(error)),
    };
    let user = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx);
    let id = int(&field(&comment, "comment_ID"));
    let allowed = if user == 0 {
        false
    } else if field(&comment, "comment_type").eq_ignore_ascii_case(b"note") {
        crate::can(ctx, b"edit_comment", &[Value::Int(id)])?
    } else {
        crate::can(ctx, b"moderate_comments", &[])?
            || crate::can(ctx, b"edit_comment", &[Value::Int(id)])?
    };
    if !allowed {
        return Ok(Err(RestErrorResponse {
            code: if delete {
                "rest_cannot_delete"
            } else {
                "rest_cannot_edit"
            },
            message: if delete {
                "Sorry, you are not allowed to delete this comment."
            } else {
                "Sorry, you are not allowed to edit this comment."
            },
            status: crate::auth_required_code(ctx),
        }));
    }
    if !delete && let Some(target) = args.get(&wprs_php::Key::from_bytes(b"post".to_vec())) {
        let target = match target {
            Value::Int(n) => *n,
            Value::String(s)
                if !s.is_empty()
                    && s.iter().enumerate().all(|(i, c)| {
                        c.is_ascii_digit() || (i == 0 && *c == b'-' && s.len() > 1)
                    }) =>
            {
                Value::String(s.clone()).to_int()
            }
            _ => return unsupported("comment update permissions with a non-integer target post"),
        };
        if target != int(&field(&comment, "comment_post_ID")) {
            let note = field(&comment, "comment_type") == b"note";
            return check_target_post_permission(ctx, target, note);
        }
    }
    Ok(Ok(()))
}

/// WP_REST_Comments_Controller::check_target_post_permission (7.1.1): the
/// post a comment or note is moved onto must be editable by the user (or,
/// for comments, the user must moderate), and a note's post must support
/// notes, not be trashed and be readable.
pub(crate) fn check_target_post_permission<C: RestContext>(
    ctx: &mut C,
    post_id: i64,
    note: bool,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let invalid_post = RestErrorResponse {
        code: "rest_comment_invalid_post_id",
        message: "Sorry, you are not allowed to create this comment without a post.",
        status: 403,
    };
    if post_id == 0 {
        return Ok(Err(invalid_post));
    }
    let can_target = if note {
        crate::can(ctx, b"edit_post", &[Value::Int(post_id)])?
    } else {
        crate::can(ctx, b"moderate_comments", &[])?
            || crate::can(ctx, b"edit_post", &[Value::Int(post_id)])?
    };
    if !can_target {
        return Ok(Err(if note {
            RestErrorResponse {
                code: "rest_cannot_create_note",
                message: "Sorry, you are not allowed to create notes for this post.",
                status: crate::auth_required_code(ctx),
            }
        } else {
            RestErrorResponse {
                code: "rest_cannot_edit",
                message: "Sorry, you are not allowed to edit this comment.",
                status: crate::auth_required_code(ctx),
            }
        }));
    }
    let Some(post) = get_post(ctx, post_id)? else {
        return Ok(Err(invalid_post));
    };
    if !note {
        return Ok(Ok(()));
    }
    if !matches!(field(&post, "post_type").as_slice(), b"post" | b"page") {
        return unsupported("note permissions for other post types");
    }
    if field(&post, "post_status") == b"trash" {
        return Ok(Err(RestErrorResponse {
            code: "rest_comment_trash_post",
            message: "Sorry, you are not allowed to create a comment on this post.",
            status: 403,
        }));
    }
    if !check_read_post_permission_for(ctx, &post, false)? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_read_post",
            message: "Sorry, you are not allowed to read the post for this comment.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

/// WP_REST_Comments_Controller::get_items with default parameters.
/// A `&'static str` for one of the finitely many forbidden-parameter
/// messages (subsets of five parameter names), leaked once each.
/// create_item_permissions_check for a logged-in user, evaluated by
/// rest_send_allow_header on a GET request's sanitized parameters (where
/// `post` is an ID list, so `(int) $request['post']` is 1 when it is set).
/// Only note requests are ported.
pub(crate) fn create_permission_for_get<C: RestContext>(
    ctx: &mut C,
    q: &crate::params::Query,
    request_method: &str,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if request_method != "GET" {
        return unsupported("logged-in comment create permissions outside GET requests");
    }
    if q.string("type") != Some(b"note".as_slice()) {
        return create_permission_for_get_comment(ctx, q);
    }
    let has = |name: &str| {
        q.raw
            .get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec()))
            .is_some()
    };
    let moderator = crate::can(ctx, b"moderate_comments", &[])?;
    if has("author") && !moderator {
        // get_current_user_id() !== an ID list.
        return Ok(Err(RestErrorResponse {
            code: "rest_comment_invalid_author",
            message: "Sorry, you are not allowed to edit 'author' for comments.",
            status: crate::auth_required_code(ctx),
        }));
    }
    if has("author_ip") && !moderator && foreign_author_ip(ctx, q) {
        return Ok(Err(RestErrorResponse {
            code: "rest_comment_invalid_author_ip",
            message: "Sorry, you are not allowed to edit 'author_ip' for comments.",
            status: crate::auth_required_code(ctx),
        }));
    }
    let post_id = match &q.post {
        Some(ids) if !ids.is_empty() => 1,
        _ => 0,
    };
    if post_id != 0 {
        // check_target_post_permission( $post_id, $request, true ).
        if !crate::can(ctx, b"edit_post", &[Value::Int(post_id)])? {
            return Ok(Err(RestErrorResponse {
                code: "rest_cannot_create_note",
                message: "Sorry, you are not allowed to create notes for this post.",
                status: crate::auth_required_code(ctx),
            }));
        }
        let invalid_post = RestErrorResponse {
            code: "rest_comment_invalid_post_id",
            message: "Sorry, you are not allowed to create this comment without a post.",
            status: 403,
        };
        let Some(post) = get_post(ctx, post_id)? else {
            return Ok(Err(invalid_post));
        };
        if !matches!(field(&post, "post_type").as_slice(), b"post" | b"page") {
            return unsupported("note permissions for other post types");
        }
        if field(&post, "post_status") == b"trash" {
            return Ok(Err(RestErrorResponse {
                code: "rest_comment_trash_post",
                message: "Sorry, you are not allowed to create a comment on this post.",
                status: 403,
            }));
        }
        let single = q.post.as_ref().is_some_and(|ids| ids.len() == 1);
        let access = password_access(ctx, &post, q, single)?;
        if !check_read_post_permission_for(ctx, &post, access)? {
            return Ok(Err(RestErrorResponse {
                code: "rest_cannot_read_post",
                message: "Sorry, you are not allowed to read the post for this comment.",
                status: crate::auth_required_code(ctx),
            }));
        }
    }
    if has("status") && !crate::can(ctx, b"edit_post", &[Value::Int(post_id)])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_comment_invalid_status",
            message: "Sorry, you are not allowed to edit 'status' for comments.",
            status: crate::auth_required_code(ctx),
        }));
    }
    if post_id == 0 {
        return Ok(Err(RestErrorResponse {
            code: "rest_comment_invalid_post_id",
            message: "Sorry, you are not allowed to create this comment without a post.",
            status: 403,
        }));
    }
    Ok(Ok(()))
}

/// empty( $_SERVER['REMOTE_ADDR'] ) || $request['author_ip'] !== REMOTE_ADDR.
fn foreign_author_ip<C: RestContext>(ctx: &C, q: &crate::params::Query) -> bool {
    let remote = ctx.remote_addr().unwrap_or_default();
    if remote.is_empty() || remote == b"0" {
        return true;
    }
    !matches!(
        q.raw.get(&wprs_php::Key::from_bytes(b"author_ip".to_vec())),
        Some(Value::String(ip)) if *ip == remote
    )
}

/// create_item_permissions_check for a logged-in user on a GET request that
/// is not for notes. Only allowed or denied matters (the Allow header).
fn create_permission_for_get_comment<C: RestContext>(
    ctx: &mut C,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let denied = || {
        Ok(Err(RestErrorResponse {
            code: "rest_forbidden",
            message: "Sorry, you are not allowed to do that.",
            status: 403,
        }))
    };
    let has = |name: &str| {
        q.raw
            .get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec()))
            .is_some()
    };
    let moderator = crate::can(ctx, b"moderate_comments", &[])?;
    // get_current_user_id() !== the `author` ID list.
    if has("author") && !moderator {
        return denied();
    }
    if has("author_ip") && !moderator && foreign_author_ip(ctx, q) {
        return denied();
    }
    // `status` defaults to 'approve', so it is always set.
    if !moderator {
        return denied();
    }
    // (int) $request['post'] of the sanitized ID list: 1 when it is set.
    if !q.post.as_ref().is_some_and(|ids| !ids.is_empty()) {
        return denied();
    }
    let Some(post) = get_post(ctx, 1)? else {
        return denied();
    };
    if matches!(field(&post, "post_status").as_slice(), b"draft" | b"trash") {
        return denied();
    }
    let single = q.post.as_ref().is_some_and(|ids| ids.len() == 1);
    let access = password_access(ctx, &post, q, single)?;
    if !check_read_post_permission_for(ctx, &post, access)? {
        return denied();
    }
    let open = field(&post, "comment_status") == b"open";
    let open = apply_filters(ctx, "comments_open", Value::Bool(open), &[Value::Int(1)]).to_bool();
    if !open {
        return denied();
    }
    Ok(Ok(()))
}

pub(crate) fn interned(message: String) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static MESSAGES: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut map = MESSAGES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(found) = map.get(&message) {
        return found;
    }
    let leaked: &'static str = Box::leak(message.clone().into_boxed_str());
    map.insert(message, leaked);
    leaked
}

/// WP_Comment_Query::get_comment_ids' ORDER BY for one REST orderby value
/// (normalize_query_param) and order.
fn comment_orderby(prefix: &str, orderby: &[u8], order: &str, include: &[i64]) -> String {
    let comments = format!("{prefix}comments");
    let (parsed, by_id) = match orderby {
        b"id" => (format!("{comments}.comment_ID {order}"), true),
        b"include" => (
            format!(
                "FIELD( {comments}.comment_ID, {} )",
                include
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            true,
        ),
        b"post" => (format!("{comments}.comment_post_ID {order}"), false),
        b"parent" => (format!("{comments}.comment_parent {order}"), false),
        b"type" => (format!("{comments}.comment_type {order}"), false),
        b"date" => (format!("{comments}.comment_date {order}"), false),
        _ => (format!("{comments}.comment_date_gmt {order}"), false),
    };
    if by_id {
        return parsed;
    }
    // A comment_ID clause keeps the order determinate: it inherits a date
    // clause's order, else DESC (the source's str_contains( 'ASC', $clause )
    // argument order makes the fallback DESC).
    let id_order = if parsed.contains("comment_date") {
        order
    } else {
        "DESC"
    };
    format!("{parsed}, {comments}.comment_ID {id_order}")
}

/// WP_REST_Comments_Controller::get_items through WP_Comment_Query.
pub(crate) fn get_items<C: RestContext>(ctx: &mut C, q: &crate::params::Query) -> Outcome {
    require_unhooked(ctx, "rest_comment_query")?;
    require_comment_filters_unhooked(ctx)?;
    let prefix = ctx.table_prefix();
    let per_page = q.per_page;
    let offset = match q.ints("offset") {
        Some([offset]) if *offset != 0 => offset.unsigned_abs(),
        _ => per_page.saturating_mul(q.page - 1) as u64,
    };
    let ids_sql = |ids: &[i64]| {
        ids.iter()
            .map(|id| id.unsigned_abs().to_string())
            .collect::<Vec<_>>()
            .join(",")
    };
    let include: Vec<i64> = q.ints("include").unwrap_or_default().to_vec();
    // WP_Comment_Query's comment_approved clause: wp_parse_list( status ),
    // empty meaning all, `any` dropping the clause (`@since 7.2.0` multi-status).
    let default_status = [b"approve".to_vec()];
    let all_status = [b"all".to_vec()];
    let statuses: &[Vec<u8>] = match q.statuses.as_deref() {
        Some([]) => &all_status,
        Some(list) => list,
        None => &default_status,
    };
    let mut where_ = if statuses.iter().any(|s| s == b"any") {
        String::from("WHERE 1=1")
    } else {
        let mut clauses = Vec::with_capacity(statuses.len());
        for status in statuses {
            let clause = match status.as_slice() {
                b"hold" => "comment_approved = '0'".to_string(),
                b"approve" => "comment_approved = '1'".to_string(),
                b"all" | b"" => "( comment_approved = '0' OR comment_approved = '1' )".to_string(),
                other => format!(
                    "comment_approved = '{}'",
                    String::from_utf8(wprs_db::esc_sql(other))
                        .map_err(|_| RestError::Unsupported("non-UTF-8 comment status".into()))?
                ),
            };
            clauses.push(clause);
        }
        format!("WHERE ( {} )", clauses.join(" OR "))
    };
    if !include.is_empty() {
        where_ += &format!(" AND comment_ID IN ( {} )", ids_sql(&include));
    }
    if let Some(exclude) = q.ints("exclude").filter(|e| !e.is_empty()) {
        where_ += &format!(" AND comment_ID NOT IN ( {} )", ids_sql(exclude));
    }
    if let Some(ids) = q.post.as_ref().filter(|ids| !ids.is_empty()) {
        where_ += &format!(" AND comment_post_ID IN ({})", ids_sql(ids));
    }
    let kind = q.string("type").unwrap_or(b"comment");
    match kind {
        b"all" | b"" => {}
        b"comment" | b"comments" => where_ += " AND comment_type IN ('', 'comment')",
        b"pings" => where_ += " AND comment_type IN ('pingback', 'trackback')",
        other => {
            let kind = String::from_utf8(wprs_db::esc_sql(other))
                .map_err(|_| RestError::Unsupported("non-UTF-8 comment type".into()))?;
            where_ += &format!(" AND comment_type IN ('{kind}')");
        }
    }
    // Exclude 'note' and 'reaction' comment types unless 'all' or that type is requested (`@since 7.2.0`).
    if kind != b"all" {
        let mut excluded = Vec::new();
        for t in ["note", "reaction"] {
            if kind != t.as_bytes() {
                excluded.push(format!("'{t}'"));
            }
        }
        if !excluded.is_empty() {
            where_ += &format!(" AND comment_type NOT IN ({})", excluded.join(", "));
        }
    }
    for (param, column, operator) in [
        ("parent", "comment_parent", "IN"),
        ("parent_exclude", "comment_parent", "NOT IN"),
        ("author", "user_id", "IN"),
        ("author_exclude", "user_id", "NOT IN"),
    ] {
        if let Some(ids) = q.ints(param).filter(|ids| !ids.is_empty()) {
            where_ += &format!(" AND {column} {operator} ( {} )", ids_sql(ids));
        }
    }
    if let Some(email) = q.string("author_email").filter(|e| !e.is_empty()) {
        let email = String::from_utf8(wprs_db::esc_sql(email))
            .map_err(|_| RestError::Unsupported("non-UTF-8 comment author email".into()))?;
        where_ += &format!(" AND comment_author_email = '{email}'");
    }
    if let Some(search) = q.string("search").filter(|s| !s.is_empty()) {
        let mut like = Vec::new();
        for c in search {
            if matches!(c, b'_' | b'%' | b'\\') {
                like.push(b'\\');
            }
            like.push(*c);
        }
        let like = String::from_utf8(wprs_db::esc_sql(&[b"%".as_slice(), &like, b"%"].concat()))
            .map_err(|_| RestError::Unsupported("non-UTF-8 comment search".into()))?;
        let columns = [
            "comment_author",
            "comment_author_email",
            "comment_author_url",
            "comment_author_IP",
            "comment_content",
        ];
        let searches: Vec<String> = columns
            .iter()
            .map(|c| format!("{c} LIKE '{like}'"))
            .collect();
        where_ += &format!(" AND ({})", searches.join(" OR "));
    }
    // `date_query[0]` from before/after, WP_Comment_Query's date_query
    // clause (column comment_date) with its leading AND removed.
    let mut bounds = Vec::new();
    for name in ["before", "after"] {
        if let Some(value) = q.string(name) {
            bounds.push((name, text(value)));
        }
    }
    if !bounds.is_empty() {
        let date_query = crate::list(vec![crate::assoc(bounds)]);
        let sql = wprs_query::date_query::DateQuery::new(ctx, &date_query, "comment_date")?
            .get_sql(ctx)?;
        // preg_replace( '/^\s*AND\s*/', '', ... ).
        let space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r');
        let trimmed = sql.trim_start_matches(space);
        let trimmed = match trimmed.strip_prefix("AND") {
            Some(rest) => rest.trim_start_matches(space),
            None => sql.as_str(),
        };
        where_ += &format!(" AND {trimmed}");
    }
    let order = match q.string("order").unwrap_or(b"desc") {
        o if o.eq_ignore_ascii_case(b"ASC") => "ASC",
        _ => "DESC",
    };
    let orderby_value = q.string("orderby").unwrap_or(b"date_gmt");
    if orderby_value == b"include" && include.is_empty() {
        return unsupported("comment orderby=include without include (invalid SQL in PHP)");
    }
    let orderby = comment_orderby(&prefix, orderby_value, order, &include);
    let ids = ctx.query_column(&format!(
        "SELECT SQL_CALC_FOUND_ROWS {prefix}comments.comment_ID FROM {prefix}comments {where_} ORDER BY {orderby} LIMIT {offset},{per_page}"
    ))?;
    // WP_Comment_Query reads FOUND_ROWS() only when the page has comments.
    let mut total = if ids.is_empty() {
        0
    } else {
        ctx.query_column("SELECT FOUND_ROWS()")?
            .first()
            .map_or(0, |n| int(n))
    };
    if total < 1 {
        // Out of bounds: count without paging.
        total = ctx
            .query_column(&format!("SELECT COUNT(*) FROM {prefix}comments {where_} "))?
            .first()
            .map_or(0, |n| int(n));
    }
    let ids: Vec<i64> = ids.iter().map(|id| int(id)).collect();
    let mut items = Vec::new();
    if !ids.is_empty() {
        wprs_query::cache::prime_comment_caches(ctx, &ids)?;
        for id in &ids {
            let Some(comment) = ctx.cache().get_comment(*id) else {
                continue;
            };
            // Only check password if a specific post was queried for.
            let requested = q.post.as_ref().is_some_and(|ids| ids.len() == 1);
            if !check_read_permission(ctx, &comment, q, requested)? {
                continue;
            }
            let mut response = prepare_item_in(ctx, &comment, q.edit)?;
            if q.embed {
                response.data = crate::embed_view(response.data, EMBED);
            }
            items.push(for_collection(ctx, response)?);
        }
    }
    let max_pages = (total + per_page - 1) / per_page;
    let mut response = RestResponse::new(list(items));
    response.header("X-WP-Total", total.to_string(), true);
    response.header("X-WP-TotalPages", max_pages.to_string(), true);
    crate::pagination_links(ctx, &mut response, q, b"wp/v2/comments", q.page, max_pages)?;
    Ok(Ok(response))
}

/// WP_REST_Comments_Controller::delete_item (permission already checked):
/// `force` deletes with the edit-context `previous` data, otherwise
/// wp_trash_comment and the trashed comment in the edit context.
pub(crate) fn delete_item<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    args: &wprs_php::PhpArray,
) -> Outcome {
    let comment = match controller_comment(ctx, matched)? {
        Ok(comment) => comment,
        Err(error) => return Ok(Err(error)),
    };
    let force = match args.get(&wprs_php::Key::from_bytes(b"force".to_vec())) {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) if value == b"true" || value == b"1" => true,
        Some(Value::String(value)) if value == b"false" || value == b"0" => false,
        _ => return unsupported("REST force argument outside booleans"),
    };
    for hook in ["rest_comment_trashable", "rest_delete_comment"] {
        require_unhooked(ctx, hook)?;
    }
    if ctx.unported_write_constant().is_some() {
        return unsupported("comment deletes with a configured trash constant");
    }
    let id = int(&field(&comment, "comment_ID"));
    let can_moderate = crate::can(ctx, b"moderate_comments", &[])?;
    if force {
        let previous = prepare_item_in(ctx, &comment, can_moderate)?;
        if !crate::comment_deletes::delete_comment(ctx, id, true)? {
            return Ok(Err(cannot_delete()));
        }
        return Ok(Ok(RestResponse::new(crate::assoc(vec![
            ("deleted", Value::Bool(true)),
            ("previous", previous.data),
        ]))));
    }
    if field(&comment, "comment_approved") == b"trash" {
        return Ok(Err(RestErrorResponse {
            code: "rest_already_trashed",
            message: "The comment has already been trashed.",
            status: 410,
        }));
    }
    if !crate::comment_deletes::trash_comment(ctx, id)? {
        return Ok(Err(cannot_delete()));
    }
    let Some(comment) = get_comment(ctx, id)? else {
        return unsupported("a trashed comment that disappeared");
    };
    Ok(Ok(prepare_item_in(ctx, &comment, can_moderate)?))
}

fn cannot_delete() -> RestErrorResponse {
    RestErrorResponse {
        code: "rest_cannot_delete",
        message: "The comment cannot be deleted.",
        status: 500,
    }
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{DELETABLE, Handler, READABLE};
    vec![
        Handler::new("/wp/v2/comments", READABLE, |ctx, c| {
            crate::comments::get_items(ctx, c.query)
        }),
        Handler::new(r"/wp/v2/comments/(?P<id>[\d]+)", READABLE, |ctx, c| {
            crate::comments::get_item(ctx, c.matched, c.query)
        }),
        Handler::new(r"/wp/v2/comments/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            crate::comments::delete_item(ctx, c.matched, c.args)
        }),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{DELETABLE, EDITABLE, Permission, READABLE};
    vec![
        Permission::new("/wp/v2/comments", READABLE, |ctx, c| {
            get_items_permission(ctx, c.query)
        }),
        Permission::new(r"/wp/v2/comments/(?P<id>[\d]+)", READABLE, |ctx, c| {
            get_item_permission(ctx, c.matched, c.query)
        }),
        Permission::new(r"/wp/v2/comments/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            write_permission(ctx, c.matched, c.args, false)
        }),
        Permission::new(r"/wp/v2/comments/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            write_permission(ctx, c.matched, c.args, true)
        }),
    ]
}
