//! wp-admin/post-new.php and post.php's `edit` action, which load the block
//! editor (wp-admin/edit-form-blocks.php) for posts and pages.
use super::page::{Admin, esc_html, lossy};
use super::{Result, require_unhooked, text, unsupported};
use crate::{Ctx, login};
use wprs_php::{Key, Value};
use wprs_query::{QueryContext as _, Row};

fn field(row: &Row, name: &str) -> Vec<u8> {
    wprs_feeds::content::field(row, name)
}

/// The post types whose block editor screen is ported.
pub struct EditorType {
    pub name: &'static str,
    pub singular: &'static str,
    pub add_new_item: &'static str,
    pub edit_item: &'static str,
    pub edit_posts: &'static str,
    pub create_posts: &'static str,
}
const POST: EditorType = EditorType {
    name: "post",
    singular: "Post",
    add_new_item: "Add Post",
    edit_item: "Edit Post",
    edit_posts: "edit_posts",
    create_posts: "edit_posts",
};
const PAGE: EditorType = EditorType {
    name: "page",
    singular: "Page",
    add_new_item: "Add Page",
    edit_item: "Edit Page",
    edit_posts: "edit_pages",
    create_posts: "edit_pages",
};

pub(crate) fn editor_type(name: &[u8]) -> Option<&'static EditorType> {
    match name {
        b"post" => Some(&POST),
        b"page" => Some(&PAGE),
        _ => None,
    }
}

/// The post types post.php?action=edit has ported screens for.
fn edit_type(name: &[u8]) -> Option<&'static EditorType> {
    match name {
        b"attachment" => Some(&super::edit_form_attachment::ATTACHMENT),
        _ => editor_type(name),
    }
}

/// The request arguments of the two screens.
pub(crate) struct Request {
    /// post-new.php's `$_GET['post_type']`.
    pub post_type: Option<Vec<u8>>,
    /// post-new.php's `$_GET['post_title']`.
    pub post_title: Option<Vec<u8>>,
    /// post-new.php's `$_GET['content']`.
    pub content: Option<Vec<u8>>,
    /// post-new.php's `$_GET['excerpt']`.
    pub excerpt: Option<Vec<u8>>,
    /// post.php's `(int) $_GET['post']`.
    pub post_id: i64,
    pub action: Vec<u8>,
    /// post.php's `$_GET['message']` (edit-form-advanced.php's notice).
    pub message: Option<Vec<u8>>,
}

impl Request {
    pub(crate) fn parse(pagenow: &str, query: &str) -> Result<Self> {
        let get =
            wprs_php::functions::parse_str(query.as_bytes()).ok_or("unparseable query string")?;
        let mut request = Request {
            post_type: None,
            post_title: None,
            content: None,
            excerpt: None,
            post_id: 0,
            action: Vec::new(),
            message: None,
        };
        for (key, value) in get.iter() {
            let name = match key {
                Key::String(s) => lossy(s),
                Key::Int(n) => n.to_string(),
            };
            let Value::String(value) = value else {
                return unsupported("array editor screen arguments");
            };
            match (pagenow, name.as_str()) {
                ("post-new.php", "post_type") => request.post_type = Some(value.clone()),
                ("post-new.php", "post_title") => request.post_title = Some(value.clone()),
                ("post-new.php", "content") => request.content = Some(value.clone()),
                ("post-new.php", "excerpt") => request.excerpt = Some(value.clone()),
                ("post.php", "post") => request.post_id = text(value).to_int(),
                ("post.php", "action") => request.action = value.clone(),
                ("post.php", "_wpnonce" | "_wp_http_referer") => {}
                ("post.php", "message") => request.message = Some(value.clone()),
                // edit-form-advanced.php reads $_GET['revision'] only for the
                // post and page `message` 5 notice (the attachment notices
                // ignore it); edit-form-blocks.php never reads it: the block
                // editor takes the revision from the URL in the browser.
                ("post.php", "revision") => {}
                _ => return unsupported(&format!("{pagenow} with the {name} argument")),
            }
        }
        if pagenow == "post.php"
            && !matches!(
                request.action.as_slice(),
                b"" | b"edit" | b"delete" | b"trash" | b"untrash"
            )
        {
            return unsupported("post.php action");
        }
        Ok(request)
    }
}

/// `$typenow` as admin.php sets it before the screen loads.
pub(crate) fn typenow(ctx: &mut Ctx, pagenow: &str, request: &Request) -> Result<String> {
    if pagenow == "post-new.php" {
        return Ok(match &request.post_type {
            Some(post_type) => lossy(post_type),
            None => String::new(),
        });
    }
    // admin.php: `$typenow = $post->post_type` for a post that exists.
    if request.post_id == 0 {
        return Ok(String::new());
    }
    Ok(match load_post(ctx, request.post_id)? {
        Some(post) => lossy(&field(&post, "post_type")),
        None => String::new(),
    })
}

fn load_post(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    if id <= 0 {
        return Ok(None);
    }
    let p = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!("SELECT * FROM {p}posts WHERE ID = {id} LIMIT 1"))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

/// The screen's state between admin.php and admin-header.php.
pub(crate) struct Editor {
    pub ty: &'static EditorType,
    pub post: Row,
    /// The page markup between admin-header.php and admin-footer.php.
    pub content: String,
}

/// wp_die() outcomes before the screen renders.
pub(crate) enum Denied {
    /// (message, title, status).
    Die(String, Option<String>, u16),
    /// wp_redirect( $location ).
    Redirect(String),
}

/// post-new.php up to edit-form-blocks.php.
pub(crate) fn prepare_new(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
) -> Result<std::result::Result<Editor, Denied>> {
    let ty = match &request.post_type {
        None => &POST,
        Some(name) => match editor_type(name) {
            Some(ty) => ty,
            None => return unsupported("post-new.php for other post types"),
        },
    };
    if ty.name == "post" {
        admin.parent_file = "edit.php".into();
        admin.submenu_file = Some("post-new.php".into());
    } else {
        admin.submenu_file = Some(format!("post-new.php?post_type={}", ty.name));
        admin.parent_file = format!("edit.php?post_type={}", ty.name);
    }
    admin.title = ty.add_new_item.into();
    if !admin.can(ctx, ty.edit_posts)? || !admin.can(ctx, ty.create_posts)? {
        return Ok(Err(Denied::Die(
            "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to create posts as this user.</p>".into(),
            None,
            403,
        )));
    }
    let id = super::dashboard::insert_auto_draft(ctx, admin.user_id, ty.name)?;
    let Some(mut post) = load_post(ctx, id)? else {
        return Err("auto-draft vanished".into());
    };
    // get_default_post_to_edit: esc_html( wp_unslash( $_REQUEST[...] ) ) when
    // !empty(), else empty defaults on the in-memory auto-draft, then
    // default_content / default_title / default_excerpt filters.
    let initial = |ctx: &mut Ctx, raw: Option<&Vec<u8>>, hook: &str| -> Result<Vec<u8>> {
        let base = match raw {
            Some(v) if text(v).to_bool() => esc_html(ctx, v)?.into_bytes(),
            _ => Vec::new(),
        };
        let filtered = wprs_hooks::apply_filters(ctx, hook, Value::String(base), &[Value::Int(id)]);
        Ok(filtered.to_string_bytes())
    };
    let post_title = initial(ctx, request.post_title.as_ref(), "default_title")?;
    let post_content = initial(ctx, request.content.as_ref(), "default_content")?;
    let post_excerpt = initial(ctx, request.excerpt.as_ref(), "default_excerpt")?;
    set_field(&mut post, "post_title", &post_title);
    set_field(&mut post, "post_content", &post_content);
    set_field(&mut post, "post_excerpt", &post_excerpt);
    editor(ctx, admin, ty, post).map(Ok)
}

fn set_field(row: &mut Row, name: &str, value: &[u8]) {
    for (column, cell) in row.iter_mut() {
        if column == name {
            *cell = Some(value.to_vec());
        }
    }
}

/// post.php's `edit` action up to edit-form-blocks.php.
pub(crate) fn prepare_edit(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
) -> Result<std::result::Result<Editor, Denied>> {
    admin.parent_file = "edit.php".into();
    admin.submenu_file = Some("edit.php".into());
    if request.post_id == 0 {
        let location = lossy(&login::admin_url(ctx, "post.php", "admin")?);
        return Ok(Err(Denied::Redirect(location)));
    }
    let Some(post) = load_post(ctx, request.post_id)? else {
        return Ok(Err(Denied::Die(
            "You attempted to edit an item that does not exist. Perhaps it was deleted?".into(),
            None,
            404,
        )));
    };
    let Some(ty) = edit_type(&field(&post, "post_type")) else {
        return unsupported("post.php for other post types");
    };
    let id = request.post_id;
    if !wprs_auth::capabilities::current_user_can(ctx, b"edit_post", &[Value::Int(id)])
        .map_err(|e| e.to_string())?
    {
        return Ok(Err(Denied::Die(
            "Sorry, you are not allowed to edit this item.".into(),
            None,
            403,
        )));
    }
    if field(&post, "post_status") == b"trash" {
        return Ok(Err(Denied::Die(
            "You cannot edit this item because it is in the Trash. Please restore it and try again.".into(),
            None,
            409,
        )));
    }
    if ty.name == "page" {
        admin.parent_file = "edit.php?post_type=page".into();
        admin.submenu_file = Some("edit.php?post_type=page".into());
    } else if ty.name == "attachment" {
        admin.parent_file = "upload.php".into();
        admin.submenu_file = Some("upload.php".into());
    }
    admin.title = ty.edit_item.into();
    require_unhooked(ctx, "replace_editor")?;
    if ty.name == "attachment" {
        // use_block_editor_for_post(): false for attachments, so
        // edit-form-advanced.php.
        for hook in [
            "use_block_editor_for_post",
            "use_block_editor_for_post_type",
        ] {
            require_unhooked(ctx, hook)?;
        }
        let content =
            super::edit_form_attachment::build(ctx, admin, &post, request.message.as_deref())?;
        return Ok(Ok(Editor { ty, post, content }));
    }
    editor(ctx, admin, ty, post).map(Ok)
}

/// use_block_editor_for_post(), then edit-form-blocks.php before
/// admin-header.php.
fn editor(ctx: &mut Ctx, admin: &mut Admin, ty: &'static EditorType, post: Row) -> Result<Editor> {
    for hook in [
        "use_block_editor_for_post",
        "use_block_editor_for_post_type",
        "replace_editor",
    ] {
        require_unhooked(ctx, hook)?;
    }
    admin.screen.set_block_editor(true);
    // admin_body_class: "$classes is-fullscreen-mode".
    admin.admin_body_class.push_str(" is-fullscreen-mode");
    // remove_action( 'admin_print_scripts', 'print_emoji_detection_script' ).
    admin.emoji_detection = false;
    let content = super::edit_form_blocks::build(ctx, admin, ty, &post)?;
    Ok(Editor { ty, post, content })
}

pub(crate) use super::edit_form_blocks::post_title_for_admin_title;

/// wp_admin_bar_edit_menu() in the admin on an existing post's screen: a
/// preview link for drafts, otherwise a view link.
pub(crate) fn toolbar_edit_node(
    ctx: &mut Ctx,
    ty: &EditorType,
    post: &Row,
) -> Result<Option<(String, String, String, String)>> {
    let id = wprs_query::wp_query::post_id(post);
    if !wprs_auth::capabilities::current_user_can(ctx, b"read_post", &[Value::Int(id)])
        .map_err(|e| e.to_string())?
    {
        return Ok(None);
    }
    let title = format!("View {}", ty.singular);
    let permalink = wprs_feeds::content::get_permalink(ctx, post).map_err(|e| e.to_string())?;
    if field(post, "post_status") == b"draft" {
        // get_preview_post_link().
        require_unhooked(ctx, "preview_post_link")?;
        let link = login::add_query_arg(ctx, &[("preview", text(b"true"))], &permalink)?;
        return Ok(Some((
            "preview".into(),
            title,
            lossy(&link),
            format!("wp-preview-{id}"),
        )));
    }
    Ok(Some((
        "view".into(),
        title,
        lossy(&permalink),
        String::new(),
    )))
}

/// post.php's trash, untrash and attachment delete actions.
pub(crate) fn post_action(
    ctx: &mut Ctx,
    admin: &Admin,
    request: &Request,
    query: &str,
) -> Result<wprs_feeds::Response> {
    use super::screens::die;
    use wprs_rest::{wp_trash_post, wp_untrash_post};

    let id = request.post_id;
    let action = lossy(&request.action);
    let form = super::options::Request::parse(ctx, query)?;
    if let Some(response) = super::terms::check_admin_referer(
        ctx,
        admin,
        &form,
        &format!("{action}-post_{id}"),
        "_wpnonce",
    )? {
        return Ok(response);
    }

    let (missing, forbidden, failure, result_arg) = match request.action.as_slice() {
        b"trash" => (
            "The item you are trying to move to the Trash no longer exists.",
            "Sorry, you are not allowed to move this item to the Trash.",
            "Error in moving the item to Trash.",
            "trashed",
        ),
        b"untrash" => (
            "The item you are trying to restore from the Trash no longer exists.",
            "Sorry, you are not allowed to restore this item from the Trash.",
            "Error in restoring the item from Trash.",
            "untrashed",
        ),
        _ => (
            "This item has already been deleted.",
            "Sorry, you are not allowed to delete this item.",
            "Error in deleting the attachment.",
            "deleted",
        ),
    };
    let Some(post) = load_post(ctx, id)? else {
        return die(ctx, admin, missing, None, 410);
    };
    let post_type = field(&post, "post_type");
    if wprs_model::registry::post_type(&post_type).is_none() {
        return die(ctx, admin, "Invalid post type.", None, 400);
    }
    if !wprs_auth::capabilities::current_user_can(ctx, b"delete_post", &[Value::Int(id)])
        .map_err(|e| e.to_string())?
    {
        return die(ctx, admin, forbidden, None, 403);
    }
    if action == "trash"
        && let Some(user) = super::edit::check_post_lock(ctx, id, admin.user_id)?
    {
        let rows = ctx
            .query_column(&format!(
                "SELECT display_name FROM {}users WHERE ID = {user}",
                ctx.table_prefix()
            ))
            .map_err(|e| e.to_string())?;
        let display_name = match rows.first() {
            Some(name) => super::page::esc_html(ctx, name)?,
            None => String::new(),
        };
        let message =
            format!("You cannot move this item to the Trash. {display_name} is currently editing.");
        return die(ctx, admin, &message, None, 409);
    }

    let sendback = match super::terms::wp_get_referer(ctx, &form)? {
        Some(referrer)
            if !lossy(&referrer).contains("post.php")
                && !lossy(&referrer).contains("post-new.php") =>
        {
            super::terms::remove_args(ctx, &["trashed", "untrashed", "deleted", "ids"], &referrer)?
        }
        _ if post_type == b"attachment" => login::admin_url(ctx, "upload.php", "admin")?,
        _ => {
            let base = login::admin_url(ctx, "edit.php", "admin")?;
            login::add_query_arg(
                ctx,
                &[("post_type", Value::String(post_type.clone()))],
                &base,
            )?
        }
    };
    let changed = match request.action.as_slice() {
        b"trash" => wp_trash_post(ctx, id).map_err(|e| e.to_string())?,
        b"untrash" => wp_untrash_post(ctx, id).map_err(|e| e.to_string())?,
        b"delete" if post_type == b"attachment" => {
            wprs_rest::media_writes::wp_delete_attachment(ctx, id).map_err(|e| e.to_string())?
        }
        b"delete" => wprs_rest::wp_delete_post(ctx, id, true).map_err(|e| e.to_string())?,
        _ => return unsupported("post.php action"),
    };
    let failure = if request.action == b"delete" && post_type != b"attachment" {
        "Error in deleting the post."
    } else {
        failure
    };
    if !changed {
        return die(ctx, admin, failure, None, 500);
    }
    let mut args = vec![(result_arg, Value::Int(1))];
    if action != "delete" {
        args.push(("ids", Value::Int(id)));
    }
    let location = login::add_query_arg(ctx, &args, &sendback)?;
    let headers = super::page::response_headers(ctx, admin)?;
    login::redirect(ctx, headers, location, 302)
}
