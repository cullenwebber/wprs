//! wp-admin/upload.php: the Media Library. The grid mode (the default),
//! the list mode (media_list.rs), the result notices and the list mode's
//! bulk delete, attach and detach actions are ported.
use super::edit_form_blocks::json;
use super::page::{Admin, lossy};
use super::{Result, require_unhooked};
use crate::{Ctx, login};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;

/// The query arguments upload.php reads that are ported.
pub(crate) struct Request {
    /// `mode`: 'grid' or 'list' when given and valid.
    pub mode: Option<&'static str>,
    /// `s`: _admin_search_query().
    pub search: Option<Vec<u8>>,
    /// Every list-table argument (`$_GET` without the result and bulk
    /// arguments), for the list mode.
    pub args: PhpArray,
    /// The whole query (`$_REQUEST`, a GET request).
    pub get: PhpArray,
}

/// The arguments the result notices read (removed from REQUEST_URI).
const RESULT_ARGS: [&str; 5] = ["posted", "attached", "detach", "deleted", "message"];
/// media.php's redirect arguments: the grid's item to open, and the
/// deprecation flag (a removable query argument).
const GRID_ARGS: [&str; 2] = ["item", "error"];
/// The list form's bulk-action and nonce arguments.
const BULK_ARGS: [&str; 8] = [
    "action",
    "_wpnonce",
    "_wp_http_referer",
    "media",
    "filter_action",
    "found_post_id",
    "parent_post_id",
    "mode",
];

/// The arguments the list mode reads; the grid mode reads only `mode`
/// and `s` (the others would become the grid's query variables).
const LIST_ARGS: [&str; 6] = [
    "paged",
    "orderby",
    "order",
    "m",
    "attachment-filter",
    "author",
];

impl Request {
    pub(crate) fn parse(query: &str) -> Result<Self> {
        let mut request = Request {
            mode: None,
            search: None,
            args: PhpArray::new(),
            get: PhpArray::new(),
        };
        if query.is_empty() {
            return Ok(request);
        }
        // parse_str_arrays handles `media[]` lists and arbitrary nested/extra query args cleanly.
        let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
        for (key, value) in get.iter() {
            let Key::String(name) = key else {
                continue;
            };
            let Value::String(value) = value else {
                continue;
            };
            match name.as_slice() {
                // in_array( $_GET['mode'], array( 'grid', 'list' ), true ).
                b"mode" => {
                    request.mode = match value.as_slice() {
                        b"grid" => Some("grid"),
                        b"list" => Some("list"),
                        _ => None,
                    }
                }
                b"s" => request.search = Some(value.clone()),
                _ => {}
            }
        }
        let mut args = get.clone();
        for name in RESULT_ARGS
            .iter()
            .chain(BULK_ARGS.iter())
            .chain(GRID_ARGS.iter())
        {
            if *name != "mode" {
                args.remove(&Key::from_bytes(name.as_bytes().to_vec()));
            }
        }
        request.args = args;
        request.get = get;
        Ok(request)
    }
}

/// What upload.php does: the grid or the list with the result notice, or
/// the bulk branch's redirect, wp_nonce_ays() or wp_die().
pub(crate) enum Mode {
    Grid(Option<String>),
    List(Box<super::media_list::Table>, Option<String>),
    Redirect(String),
    Ays,
    Die(String),
}

fn arg_bytes(get: &PhpArray, name: &str) -> Option<Vec<u8>> {
    match get.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

/// number_format_i18n( $n ) for the en_US locale.
fn number(n: i64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// upload.php's $message from the result arguments.
fn result_message(get: &PhpArray) -> Result<Option<String>> {
    let absint = |name: &str| arg_bytes(get, name).map(|v| Value::String(v).to_int().abs());
    let nonempty = |name: &str| arg_bytes(get, name).is_some_and(|v| !v.is_empty() && v != b"0");
    let mut message = None;
    if nonempty("posted") {
        message = Some("Media file updated.".to_string());
    }
    let counted = |n: i64, one: &str, many: &str| {
        if n == 1 {
            one.to_string()
        } else {
            many.replace("%s", &number(n))
        }
    };
    if nonempty("attached")
        && let Some(n) = absint("attached").filter(|n| *n != 0)
    {
        message = Some(counted(
            n,
            "Media file attached.",
            "%s media files attached.",
        ));
    }
    if nonempty("detach")
        && let Some(n) = absint("detach").filter(|n| *n != 0)
    {
        message = Some(counted(
            n,
            "Media file detached.",
            "%s media files detached.",
        ));
    }
    if nonempty("deleted")
        && let Some(n) = absint("deleted").filter(|n| *n != 0)
    {
        message = Some(counted(
            n,
            "Media file permanently deleted.",
            "%s media files permanently deleted.",
        ));
    }
    if nonempty("message") {
        // isset( $messages[ $_GET['message'] ] ): '1' to '5' as keys.
        match arg_bytes(get, "message").unwrap_or_default().as_slice() {
            b"1" => message = Some("Media file updated.".into()),
            b"2" => message = Some("Media file permanently deleted.".into()),
            b"3" => message = Some("Error saving media file.".into()),
            b"5" => message = Some("Media file restored from the Trash.".into()),
            b"4" => message = Some("Media file moved to the Trash.".into()),
            _ => {}
        }
    }
    Ok(message)
}

/// wp_admin_notice( $message, id message, updated, dismissible ).
pub(crate) fn notice(message: &str) -> String {
    format!("<div id=\"message\" class=\"notice is-dismissible updated\"><p>{message}</p></div>")
}

/// remove_query_arg( $names, $_SERVER['REQUEST_URI'] ) applied to the
/// request URI the screen reads afterwards.
fn remove_from_request_uri(ctx: &mut Ctx, names: &[&str]) -> Result<()> {
    let uri = ctx.request_uri.clone();
    if !uri.contains(&b'?') {
        return Ok(());
    }
    let removals: Vec<(Vec<u8>, Value)> = names
        .iter()
        .map(|n| (n.as_bytes().to_vec(), Value::Bool(false)))
        .collect();
    let uri = wprs_formatting::query_arg::add_query_arg(ctx, &removals, &uri)
        .map_err(|e| e.to_string())?;
    ctx.request_uri = uri;
    Ok(())
}

/// update_user_option( $user_id, $option, $value ): the blog-prefixed user
/// meta, written only when the stored value differs.
fn update_user_option(ctx: &mut Ctx, user_id: u64, name: &str, value: &str) -> Result<()> {
    for hook in [
        "update_user_metadata",
        "get_user_metadata",
        "sanitize_user_meta_media_library_mode",
        "update_user_meta",
        "updated_user_meta",
        "add_user_meta",
        "added_user_meta",
        "add_user_metadata",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let p = ctx.table_prefix();
    let key = format!("{p}{name}");
    let rows = ctx
        .query_column(&format!(
            "SELECT meta_value FROM {p}usermeta WHERE user_id = {user_id} AND meta_key = '{key}'"
        ))
        .map_err(|e| e.to_string())?;
    if rows.is_empty() {
        ctx.query_rows(&format!(
            "INSERT INTO {p}usermeta (user_id, meta_key, meta_value) VALUES ({user_id}, '{key}', '{value}')"
        ))
        .map_err(|e| e.to_string())?;
        wprs_query::cache::clean_meta_cache(ctx, wprs_cache::MetaGroup::User, user_id as i64);
    } else if !(rows.len() == 1 && rows[0] == value.as_bytes()) {
        ctx.query_rows(&format!(
            "UPDATE {p}usermeta SET meta_value = '{value}' WHERE user_id = {user_id} AND meta_key = '{key}'"
        ))
        .map_err(|e| e.to_string())?;
        wprs_query::cache::clean_meta_cache(ctx, wprs_cache::MetaGroup::User, user_id as i64);
    }
    Ok(())
}

/// upload.php up to admin-header.php. Err(message) is the wp_die().
pub(crate) fn prepare(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
) -> Result<std::result::Result<Mode, String>> {
    if !admin.can(ctx, "upload_files")? {
        return Ok(Err("Sorry, you are not allowed to upload files.".into()));
    }
    let message = result_message(&request.get)?;
    let present: Vec<&str> = RESULT_ARGS
        .iter()
        .copied()
        .filter(|n| {
            request
                .get
                .get(&Key::from_bytes(n.as_bytes().to_vec()))
                .is_some()
        })
        .collect();
    if message.is_some() || present.contains(&"posted") {
        remove_from_request_uri(ctx, &present)?;
    }
    let mode = match request.mode {
        Some(mode) => {
            update_user_option(ctx, admin.user_id, "media_library_mode", mode)?;
            mode
        }
        None => match super::page::user_option(ctx, admin.user_id, "media_library_mode")? {
            Value::String(s) if s == b"list" => "list",
            _ => "grid",
        },
    };
    if mode == "list" {
        // WP_Media_List_Table::current_action().
        let has = |name: &str| {
            request
                .get
                .get(&Key::from_bytes(name.as_bytes().to_vec()))
                .is_some()
        };
        let action = if has("found_post_id") && has("media") {
            Some(b"attach".to_vec())
        } else if has("parent_post_id") && has("media") {
            Some(b"detach".to_vec())
        } else if arg_bytes(&request.get, "filter_action")
            .is_some_and(|f| !f.is_empty() && f != b"0")
        {
            None
        } else {
            arg_bytes(&request.get, "action").filter(|a| a != b"-1")
        };
        if let Some(action) = action {
            return bulk(ctx, request, &action).map(Ok);
        }
        // ! empty( $_GET['_wp_http_referer'] ): a non-empty array counts too.
        if request
            .get
            .get(&Key::from_bytes(b"_wp_http_referer".to_vec()))
            .is_some_and(Value::to_bool)
        {
            // wp_redirect( remove_query_arg( array( '_wp_http_referer',
            // '_wpnonce' ), REQUEST_URI ) ).
            remove_from_request_uri(ctx, &["_wp_http_referer", "_wpnonce"])?;
            return Ok(Ok(Mode::Redirect(lossy(&ctx.request_uri.clone()))));
        }
        let table = super::media_list::prepare(ctx, admin, &request.args)?;
        return Ok(Ok(Mode::List(Box::new(table), message)));
    }
    super::media_enqueue::wp_enqueue_media(ctx, admin, None)?;
    // The grid's removable_query_args filter returns array( 'error' ).
    admin.removable_query_args = Some(&["error"]);
    admin.media_deprecated = arg_bytes(&request.get, "error").is_some_and(|e| e == b"deprecated");
    admin.enqueue_script("media-grid")?;
    admin.enqueue_script("media")?;
    let admin_url = login::admin_url(ctx, "", "admin")?;
    // parse_url( self_admin_url(), PHP_URL_PATH ).
    let after_scheme = admin_url
        .windows(3)
        .position(|w| w == b"://")
        .map_or(0, |at| at + 3);
    let path = admin_url[after_scheme..]
        .iter()
        .position(|b| *b == b'/')
        .map_or(Vec::new(), |at| admin_url[after_scheme + at..].to_vec());
    let mut settings = PhpArray::new();
    settings.insert(Key::from_bytes(b"adminUrl".to_vec()), Value::String(path));
    let settings = json(&Value::Array(settings))?;
    // wp_edit_attachments_query_vars( $_GET without s ), then apply_filters( 'request' ),
    // then drop empty and ignored values (mode, post_type, post_status, posts_per_page).
    let mut vars = PhpArray::new();
    for (key, value) in request.get.iter() {
        if let (Key::String(name), Value::String(v)) = (key, value)
            && GRID_ARGS.iter().any(|a| a.as_bytes() == name.as_slice())
            && !v.is_empty()
            && v != b"0"
        {
            vars.insert(key.clone(), value.clone());
        }
    }
    if wprs_hooks::HookContext::hooks(ctx)
        .has("request", None, None)
        .to_bool()
    {
        let filtered = super::apply_request_filter(ctx, vars)?;
        let mut cleaned = PhpArray::new();
        for (key, value) in filtered.iter() {
            let ignored = matches!(
                key,
                Key::String(name)
                    if matches!(
                        name.as_slice(),
                        b"mode" | b"post_type" | b"post_status" | b"posts_per_page"
                    )
            );
            if !ignored && value.to_bool() {
                cleaned.insert(key.clone(), value.clone());
            }
        }
        vars = cleaned;
    }
    let vars = if vars.is_empty() {
        "{}".to_string()
    } else {
        json(&Value::Array(vars))?
    };
    let settings = format!("{},\"queryVars\":{vars}}}", &settings[..settings.len() - 1]);
    admin
        .scripts
        .localize_raw("media-grid", "_wpMediaGridSettings", &settings);
    admin.screen.add_help((
        "overview".into(),
        "Overview".into(),
        "<p>All the files you&#8217;ve uploaded are listed in the Media Library, with the most recent uploads listed first.</p><p>You can view your media in a simple visual grid or a list with columns. Switch between these views using the icons to the left above the media.</p><p>To delete media items, click the <strong>Bulk select</strong> button at the top of the screen. Select any items you wish to delete, then click the <strong>Delete permanently</strong> button. Clicking the <strong>Cancel</strong> button takes you back to viewing your media.</p>".into(),
    ));
    admin.screen.add_help((
        "attachment-details".into(),
        "Attachment Details".into(),
        "<p>Clicking an item will display an Attachment Details dialog, which allows you to preview media and make quick edits. Any changes you make to the attachment details will be automatically saved.</p><p>Use the buttons at the top of the dialog, or <code>alt</code>/<code>option</code> plus the left or right arrow keys on your keyboard, to navigate between media items quickly.</p><p>You can also delete individual items and access the extended edit screen from the details dialog.</p>".into(),
    ));
    admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wprs.dev/\">Documentation on Media Library</a></p><p><a href=\"https://wprs.dev/\">Support forums</a></p>".into());
    admin.title = "Media Library".into();
    admin.parent_file = "upload.php".into();
    Ok(Ok(Mode::Grid(message)))
}

/// The grid mode after admin-header.php.
pub(crate) fn render(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
    message: Option<&str>,
) -> Result<String> {
    for hook in ["wp_admin_notice_args", "wp_admin_notice_markup", "esc_html"] {
        require_unhooked(ctx, hook)?;
    }
    let search = match &request.search {
        // esc_attr( wp_unslash( $_REQUEST['s'] ) ).
        Some(s) => super::page::esc_attr(ctx, s)?,
        None => String::new(),
    };
    let mut out = format!(
        "\t<div class=\"wrap\" id=\"wp-media-grid\" data-search=\"{search}\">\n\t\t<h1 class=\"wp-heading-inline\">Media Library</h1>\n\n\t\t"
    );
    if admin.can(ctx, "upload_files")? {
        let new = lossy(&login::admin_url(ctx, "media-new.php", "admin")?);
        out.push_str(&format!(
            "\t\t\t<a href=\"{new}\" class=\"page-title-action aria-button-if-js\">Add Media File</a>\n\t\t\t"
        ));
    }
    out.push_str("\n\t\t<hr class=\"wp-header-end\">\n\n\t\t");
    if let Some(message) = message {
        out.push_str(&notice(message));
    }
    out.push_str("<div class=\"notice error hide-if-js\"><p>The grid view for the Media Library requires JavaScript. <a href=\"upload.php?mode=list\">Switch to the list view</a>.</p></div>\t</div>\n\t");
    Ok(out)
}

/// upload.php's bulk branch for the list mode: check_admin_referer(
/// 'bulk-media' ), then delete (wp_delete_attachment) or
/// wp_media_attach_action() and the redirect.
fn bulk(ctx: &mut Ctx, request: &Request, action: &[u8]) -> Result<Mode> {
    require_unhooked(ctx, "check_admin_referer")?;
    let nonce = arg_bytes(&request.get, "_wpnonce").unwrap_or_default();
    if !super::media_ajax::verify_nonce(ctx, &nonce, "bulk-media")? {
        return Ok(Mode::Ays);
    }
    let ids: Vec<i64> = match request.get.get(&Key::from_bytes(b"media".to_vec())) {
        Some(Value::Array(list)) => list.iter().map(|(_, v)| v.to_int()).collect(),
        _ => Vec::new(),
    };
    // $location: upload.php, or the upload.php referer without the result
    // arguments.
    let mut location = b"upload.php".to_vec();
    if let Some(referer) = super::edit_form_blocks::wp_get_referer(ctx)?
        && referer.contains("upload.php")
    {
        let removals: Vec<(Vec<u8>, Value)> = [
            "trashed",
            "untrashed",
            "deleted",
            "message",
            "ids",
            "posted",
        ]
        .iter()
        .map(|n| (n.as_bytes().to_vec(), Value::Bool(false)))
        .collect();
        location = wprs_formatting::query_arg::add_query_arg(ctx, &removals, referer.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let can = |ctx: &mut Ctx, cap: &str, id: i64| {
        wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), &[Value::Int(id)])
            .map_err(|e| e.to_string())
    };
    match action {
        b"delete" => {
            if ids.is_empty() {
                return Ok(Mode::Redirect(lossy(&location)));
            }
            for id in &ids {
                if !can(ctx, "delete_post", *id)? {
                    return Ok(Mode::Die(
                        "Sorry, you are not allowed to delete this item.".into(),
                    ));
                }
                let exists = ctx
                    .query_column(&format!(
                        "SELECT ID FROM {}posts WHERE ID = {id} AND post_type = 'attachment'",
                        ctx.table_prefix()
                    ))
                    .map_err(|e| e.to_string())?;
                if exists.is_empty() {
                    continue;
                }
                wprs_rest::media_writes::wp_delete_attachment(ctx, *id)
                    .map_err(|e| e.to_string())?;
            }
            let location =
                login::add_query_arg(ctx, &[("deleted", Value::Int(ids.len() as i64))], &location)?;
            Ok(Mode::Redirect(lossy(&location)))
        }
        b"attach" | b"detach" => {
            let attach = action == b"attach";
            let parent_arg = if attach {
                "found_post_id"
            } else {
                "parent_post_id"
            };
            let parent =
                Value::String(arg_bytes(&request.get, parent_arg).unwrap_or_default()).to_int();
            // wp_media_attach_action( $parent_id, $action ).
            if parent == 0 {
                return Ok(Mode::Redirect(lossy(&location)));
            }
            if !can(ctx, "edit_post", parent)? {
                return Ok(Mode::Die(
                    "Sorry, you are not allowed to edit this post.".into(),
                ));
            }
            let mut allowed = Vec::new();
            for id in &ids {
                if can(ctx, "edit_post", *id)? {
                    allowed.push(*id);
                }
            }
            if allowed.is_empty() {
                return Ok(Mode::Redirect(lossy(&location)));
            }
            require_unhooked(ctx, "wp_media_attach_action")?;
            let list = allowed
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let p = ctx.table_prefix();
            let target = if attach { parent } else { 0 };
            // $wpdb->query()'s result: the rows the UPDATE changed.
            let changed = ctx
                .query_column(&format!(
                    "SELECT COUNT(*) FROM {p}posts WHERE post_type = 'attachment' AND ID IN ( {list} ) AND post_parent != {target}"
                ))
                .map_err(|e| e.to_string())?;
            let changed = changed
                .first()
                .map_or(0, |n| Value::String(n.clone()).to_int());
            ctx.query_rows(&format!(
                "UPDATE {p}posts SET post_parent = {target} WHERE post_type = 'attachment' AND ID IN ( {list} )"
            ))
            .map_err(|e| e.to_string())?;
            let mut location = b"upload.php".to_vec();
            if let Some(referer) = super::edit_form_blocks::wp_get_referer(ctx)?
                && referer.contains("upload.php")
            {
                let removals: Vec<(Vec<u8>, Value)> = ["attached", "detach"]
                    .iter()
                    .map(|n| (n.as_bytes().to_vec(), Value::Bool(false)))
                    .collect();
                location =
                    wprs_formatting::query_arg::add_query_arg(ctx, &removals, referer.as_bytes())
                        .map_err(|e| e.to_string())?;
            }
            let key = if attach { "attached" } else { "detach" };
            let location = login::add_query_arg(ctx, &[(key, Value::Int(changed))], &location)?;
            Ok(Mode::Redirect(lossy(&location)))
        }
        _ => {
            let filtered = apply_upload_bulk_actions_filter(
                ctx,
                "upload",
                &lossy(&location),
                &lossy(action),
                &ids,
            );
            Ok(Mode::Redirect(filtered))
        }
    }
}

/// Applies `wp-admin/upload.php`'s `handle_bulk_actions-{$screen}` filter.
pub(crate) fn apply_upload_bulk_actions_filter(
    ctx: &mut Ctx,
    screen: &str,
    location: &str,
    action: &str,
    post_ids: &[i64],
) -> String {
    let mut ids_arr = PhpArray::new();
    for (i, id) in post_ids.iter().enumerate() {
        ids_arr.insert(Key::Int(i as i64), Value::Int(*id));
    }
    let hook = format!("handle_bulk_actions-{screen}");
    let filtered = wprs_hooks::apply_filters(
        ctx,
        &hook,
        Value::String(location.as_bytes().to_vec()),
        &[
            Value::String(action.as_bytes().to_vec()),
            Value::Array(ids_arr),
        ],
    );
    lossy(&filtered.to_string_bytes())
}
