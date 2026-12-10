//! wp-admin/edit.php with WP_Posts_List_Table (wp-admin/includes/
//! class-wp-posts-list-table.php, class-wp-list-table.php) for posts.
use super::page::{
    Admin, esc_attr, esc_html, esc_url, lossy, nonce, option, option_bytes, user_option,
};
use super::profile::nonce_field;
use super::{Result, require_unhooked, text};
use crate::Ctx;
use std::collections::HashMap;
use wprs_auth::cookie::AuthContext as _;
use wprs_hooks::HookContext as _;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{QueryContext as _, Row};

fn field(row: &Row, name: &str) -> Vec<u8> {
    wprs_feeds::content::field(row, name)
}
fn int(bytes: &[u8]) -> i64 {
    text(bytes).to_int()
}

/// Escape bytes the way `wp_slash` / `wp_magic_quotes` does so `WP_Query::parse_search`
/// recovers the exact original search text after `stripslashes`.
fn slash_bytes(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    for &b in value {
        match b {
            b'\\' | b'\'' | b'"' => {
                out.push(b'\\');
                out.push(b);
            }
            0 => {
                out.push(b'\\');
                out.push(b'0');
            }
            _ => out.push(b),
        }
    }
    out
}

/// Sanitize a request key (lowercase ASCII alphanumerics, `_`, `-`).
fn sanitize_key_bytes(raw: &[u8]) -> String {
    raw.iter()
        .copied()
        .map(|b| b.to_ascii_lowercase())
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        .map(char::from)
        .collect()
}

/// Keep only ASCII digits and any extra allowed ASCII bytes.
fn filter_ascii_bytes(raw: &[u8], extra: &[u8]) -> Vec<u8> {
    raw.iter()
        .copied()
        .filter(|b| b.is_ascii_digit() || extra.contains(b))
        .collect()
}

/// Validate `orderby` for `WP_Query`, returning `None` if unsafe/invalid.
fn sanitize_orderby(raw: &[u8]) -> Option<Vec<u8>> {
    let trimmed = raw.trim_ascii();
    if trimmed.is_empty()
        || !trimmed
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b' '))
    {
        return None;
    }
    Some(trimmed.to_vec())
}

/// Validate `order` (`ASC` / `DESC`), returning `None` if invalid.
fn sanitize_order(raw: &[u8]) -> Option<Vec<u8>> {
    let trimmed = raw.trim_ascii();
    if trimmed.eq_ignore_ascii_case(b"asc") {
        Some(b"ASC".to_vec())
    } else if trimmed.eq_ignore_ascii_case(b"desc") {
        Some(b"DESC".to_vec())
    } else {
        None
    }
}

/// The request arguments edit.php reads (`$_GET`; `$_REQUEST` is the same
/// for a GET request).
#[derive(Default, Clone)]
pub struct Args {
    pub get: PhpArray,
}

impl Args {
    pub fn parse(query: &str) -> Result<Self> {
        let get = wprs_php::functions::parse_str_lists(query.as_bytes())
            .ok_or("unparseable query string")?;
        Ok(Self { get })
    }
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        match self.get.get(&Key::from_bytes(name.as_bytes().to_vec())) {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Int(n)) => Some(n.to_string().into_bytes()),
            _ => None,
        }
    }
    fn get_list(&self, name: &str) -> Vec<Vec<u8>> {
        match self.get.get(&Key::from_bytes(name.as_bytes().to_vec())) {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|(_, v)| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Int(n) => Some(n.to_string().into_bytes()),
                    _ => None,
                })
                .collect(),
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Int(n)) => vec![n.to_string().into_bytes()],
            _ => Vec::new(),
        }
    }
    /// WP_Screen::get(): a registered `$_REQUEST['taxonomy']`.
    pub fn screen_taxonomy(&self) -> String {
        match self.get("taxonomy") {
            Some(t) if wprs_model::registry::taxonomy(&t).is_some() => lossy(&t),
            _ => String::new(),
        }
    }
    fn isset(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
    /// PHP empty() of the argument.
    fn empty(&self, name: &str) -> bool {
        self.get(name).is_none_or(|v| v.is_empty() || v == b"0")
    }
    /// The argument when it is set and non-empty.
    fn non_empty(&self, name: &str) -> Option<Vec<u8>> {
        if self.empty(name) {
            None
        } else {
            self.get(name)
        }
    }
    fn is(&self, name: &str, value: &str) -> bool {
        self.get(name).is_some_and(|v| v == value.as_bytes())
    }
}

/// admin.php's `$typenow` for edit.php.
pub fn typenow(args: &Args) -> Result<String> {
    let Some(raw) = args.get("post_type") else {
        return Ok("post".into());
    };
    let clean = sanitize_key_bytes(&raw);
    if clean.is_empty() {
        return Ok("post".into());
    }
    if let Some(pt) = wprs_model::registry::post_type(clean.as_bytes()) {
        return Ok(pt.name.into());
    }
    Ok(clean)
}

/// The capabilities of the post and page post type objects.
struct TypeCaps {
    edit_posts: &'static str,
    edit_others_posts: &'static str,
    delete_posts: &'static str,
    create_posts: &'static str,
    publish_posts: &'static str,
}

fn type_caps(post_type: &str) -> TypeCaps {
    if post_type == "page" {
        TypeCaps {
            edit_posts: "edit_pages",
            edit_others_posts: "edit_others_pages",
            delete_posts: "delete_pages",
            create_posts: "edit_pages",
            publish_posts: "publish_pages",
        }
    } else {
        TypeCaps {
            edit_posts: "edit_posts",
            edit_others_posts: "edit_others_posts",
            delete_posts: "delete_posts",
            // wp_block: 'create_posts' => 'publish_posts'.
            create_posts: if post_type == "wp_block" {
                "publish_posts"
            } else {
                "edit_posts"
            },
            publish_posts: "publish_posts",
        }
    }
}

pub struct ListTable {
    post_type: String,
    hierarchical: bool,
    /// set_hierarchical_display(): a hierarchical type in menu order.
    hierarchical_display: bool,
    /// The rows to display with their level.
    posts: Vec<(Row, i64)>,
    first_post: Option<Row>,
    has_items: bool,
    total_items: i64,
    total_pages: i64,
    pagenum: i64,
    per_page: i64,
    user_posts_count: i64,
    sticky_posts_count: i64,
    sticky: Vec<i64>,
    is_trash: bool,
    /// `$_GET` after the constructor.
    args: Args,
    /// The `$cat` global from WP::register_globals().
    cat: Value,
    /// get_search_query() before its esc_attr filter.
    search: Vec<u8>,
    /// wp_dropdown_users()'s default selection: the author query variable
    /// of an author query.
    selected_author: i64,
    /// The request's own non-empty `$_REQUEST['author']`.
    request_author: Option<Vec<u8>>,
    /// posts_list_mode is 'excerpt'.
    excerpt_mode: bool,
    /// set_pagination_args()'s or bulk-action redirect.
    pub redirect: Option<Vec<u8>>,
    /// Immediate response (e.g. wp_nonce_ays() on invalid bulk-action nonce).
    pub response: Option<crate::Response>,
}

impl ListTable {
    fn redirect_only(post_type: String, location: Vec<u8>) -> Self {
        Self {
            post_type,
            hierarchical: false,
            hierarchical_display: false,
            posts: Vec::new(),
            first_post: None,
            has_items: false,
            total_items: 0,
            total_pages: 0,
            pagenum: 1,
            per_page: 20,
            user_posts_count: 0,
            sticky_posts_count: 0,
            sticky: Vec::new(),
            is_trash: false,
            args: Args::default(),
            cat: Value::Null,
            search: Vec::new(),
            selected_author: 0,
            request_author: None,
            excerpt_mode: false,
            redirect: Some(location),
            response: None,
        }
    }

    fn response_only(post_type: String, response: crate::Response) -> Self {
        Self {
            post_type,
            hierarchical: false,
            hierarchical_display: false,
            posts: Vec::new(),
            first_post: None,
            has_items: false,
            total_items: 0,
            total_pages: 0,
            pagenum: 1,
            per_page: 20,
            user_posts_count: 0,
            sticky_posts_count: 0,
            sticky: Vec::new(),
            is_trash: false,
            args: Args::default(),
            cat: Value::Null,
            search: Vec::new(),
            selected_author: 0,
            request_author: None,
            excerpt_mode: false,
            redirect: None,
            response: Some(response),
        }
    }
}

const POST_HELP: [(&str, &str, &str); 4] = [
    (
        "overview",
        "Overview",
        "<p>This screen provides access to all of your posts. You can customize the display of this screen to suit your workflow.</p>",
    ),
    (
        "screen-content",
        "Screen Content",
        "<p>You can customize the display of this screen&#8217;s contents in a number of ways:</p><ul><li>You can hide/display columns based on your needs and decide how many posts to list per screen using the Screen Options tab.</li><li>You can filter the list of posts by post status using the text links above the posts list to only show posts with that status. The default view is to show all posts.</li><li>You can view posts in a simple title list or with an excerpt using the Screen Options tab.</li><li>You can refine the list to show only posts in a specific category or from a specific month by using the dropdown menus above the posts list. Click the Filter button after making your selection. You also can refine the list by clicking on the post author, category or tag in the posts list.</li></ul>",
    ),
    (
        "action-links",
        "Available Actions",
        "<p>Hovering over a row in the posts list will display action links that allow you to manage your post. You can perform the following actions:</p><ul><li><strong>Edit</strong> takes you to the editing screen for that post. You can also reach that screen by clicking on the post title.</li><li><strong>Quick Edit</strong> provides inline access to the metadata of your post, allowing you to update post details without leaving this screen.</li><li><strong>Trash</strong> removes your post from this list and places it in the Trash, from which you can permanently delete it.</li><li><strong>Preview</strong> will show you what your draft post will look like if you publish it. View will take you to your live site to view the post. Which link is available depends on your post&#8217;s status.</li></ul>",
    ),
    (
        "bulk-actions",
        "Bulk actions",
        "<p>You can also edit or move multiple posts to the Trash at once. Select the posts you want to act on using the checkboxes, then select the action you want to take from the Bulk actions menu and click Apply.</p><p>When using Bulk Edit, you can change the metadata (categories, author, etc.) for all selected posts at once. To remove a post from the grouping, just click the <span class=\"dashicons dashicons-dismiss\" aria-hidden=\"true\" style=\"font-size: 16px; width: 16px; vertical-align: middle;\"></span><span class=\"screen-reader-text\">remove</span> button next to its name in the Bulk Edit area that appears.</p>",
    ),
];

const PAGE_HELP: [(&str, &str, &str); 2] = [
    (
        "overview",
        "Overview",
        "<p>Pages are similar to posts in that they have a title, body text, and associated metadata, but they are different in that they are not part of the chronological blog stream, kind of like permanent posts. Pages are not categorized or tagged, but can have a hierarchy. You can nest pages under other pages by making one the &#8220;Parent&#8221; of the other, creating a group of pages.</p>",
    ),
    (
        "managing-pages",
        "Managing Pages",
        "<p>Managing pages is very similar to managing posts, and the screens can be customized in the same way.</p><p>You can also perform the same types of actions, including narrowing the list by using the filters, acting on a page using the action links that appear when you hover over a row, or using the Bulk actions menu to edit the metadata for multiple pages at once.</p>",
    ),
];

fn can(ctx: &mut Ctx, cap: &str, args: &[Value]) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), args).map_err(|e| e.to_string())
}

fn sticky_posts(ctx: &mut Ctx) -> Result<Vec<i64>> {
    Ok(match option(ctx, "sticky_posts")? {
        Value::Array(ids) => ids.iter().map(|(_, v)| v.to_int()).collect(),
        _ => Vec::new(),
    })
}

/// Handle POST requests to `edit.php` (Screen Options form submission).
pub fn handle_post(ctx: &mut Ctx, admin: &Admin, args: &Args) -> Result<Option<crate::Response>> {
    let post_type = admin.typenow.clone();
    let caps = type_caps(&post_type);
    if !can(ctx, caps.edit_posts, &[])? {
        return super::screens::die(
            ctx,
            admin,
            "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to edit posts in this post type.</p>",
            None,
            403,
        )
        .map(Some);
    }
    let post = wprs_php::functions::parse_str_arrays(&ctx.rest_body.0);
    let screen_opts = post.get(&Key::from_bytes(b"wp_screen_options".to_vec()));
    let apply_clicked = post
        .get(&Key::from_bytes(b"screen-options-apply".to_vec()))
        .is_some();
    if screen_opts.is_none() && !apply_clicked {
        let _ = args;
        return Ok(None);
    }
    let nonce_val = match post.get(&Key::from_bytes(b"screenoptionnonce".to_vec())) {
        Some(Value::String(s)) => s.clone(),
        _ => Vec::new(),
    };
    if !super::media_ajax::verify_nonce(ctx, &nonce_val, "screen-options-nonce")? {
        let referer = super::edit_form_blocks::wp_get_referer(ctx)?;
        return super::options::nonce_ays(ctx, admin, referer.as_deref().map(str::as_bytes))
            .map(Some);
    }
    let expected_opt = format!("edit_{post_type}_per_page");
    if let Some(Value::Array(opts)) = screen_opts {
        let opt_name = match opts.get(&Key::from_bytes(b"option".to_vec())) {
            Some(Value::String(s)) => lossy(s),
            _ => String::new(),
        };
        if opt_name == expected_opt
            && let Some(raw_val) = opts.get(&Key::from_bytes(b"value".to_vec()))
        {
            let n = raw_val.to_int();
            if (1..=999).contains(&n) {
                super::page::update_user_option(ctx, admin.user_id, &opt_name, &n.to_string())?;
            }
        }
    }
    if let Some(Value::String(mode_raw)) = post.get(&Key::from_bytes(b"mode".to_vec())) {
        let mode = match mode_raw.as_slice() {
            b"list" => Some("list"),
            b"excerpt" => Some("excerpt"),
            _ => None,
        };
        if let Some(mode) = mode {
            let current = match user_option(ctx, admin.user_id, "user-settings")? {
                Value::String(s) => lossy(&s),
                _ => String::new(),
            };
            let mut pairs: Vec<String> = current
                .split('&')
                .filter(|pair| !pair.is_empty() && !pair.starts_with("posts_list_mode="))
                .map(str::to_string)
                .collect();
            pairs.push(format!("posts_list_mode={mode}"));
            super::page::update_user_option(ctx, admin.user_id, "user-settings", &pairs.join("&"))?;
        }
    }
    let fallback = if post_type == "post" {
        crate::login::admin_url(ctx, "edit.php", "admin")?
    } else {
        crate::login::admin_url(ctx, &format!("edit.php?post_type={post_type}"), "admin")?
    };
    let sendback = match super::edit_form_blocks::wp_get_referer(ctx)? {
        Some(referer) if !referer.is_empty() => {
            let cleaned =
                super::terms::remove_args(ctx, &["pagenum", "apage", "paged"], referer.as_bytes())?;
            crate::login_post::safe_redirect(ctx, &cleaned, &fallback)?
        }
        _ => fallback,
    };
    let headers = super::page::response_headers(ctx, admin)?;
    crate::login::redirect(ctx, headers, sendback, 302).map(Some)
}

/// edit.php up to admin-header.php. Err(message) dies with a 403.
pub fn prepare(
    ctx: &mut Ctx,
    admin: &mut Admin,
    args: &Args,
) -> Result<std::result::Result<ListTable, String>> {
    let mut args = args.clone();
    for hook in [
        "disable_months_dropdown",
        "pre_months_dropdown_query",
        "months_dropdown_results",
        "disable_categories_dropdown",
        "disable_formats_dropdown",
        "restrict_manage_posts",
        "manage_posts_extra_tablenav",
        "manage_posts_columns",
        "manage_pages_columns",
        "manage_post_posts_columns",
        "manage_page_posts_columns",
        "manage_taxonomies_for_post_columns",
        "manage_taxonomies_for_page_columns",
        "manage_edit-post_columns",
        "manage_edit-page_columns",
        "manage_edit-post_sortable_columns",
        "manage_edit-page_sortable_columns",
        "default_hidden_columns",
        "hidden_columns",
        "list_table_primary_column",
        "wp_list_table_show_post_checkbox",
        "post_states_html",
        "post_date_column_status",
        "post_date_column_time",
        "post_column_taxonomy_links",
        "add_inline_data",
        "bulk_post_updated_messages",
        "editable_slug",
        "quick_edit_custom_box",
        "bulk_edit_custom_box",
        "quick_edit_show_taxonomy",
        "wp_dropdown_cats",
        "list_cats",
        "wp_dropdown_users_args",
        "wp_dropdown_users",
        "post_class_taxonomies",
        "screen_settings",
        "view_mode_post_types",
        "manage_posts_custom_column",
        "manage_pages_custom_column",
        "manage_post_posts_custom_column",
    ] {
        require_unhooked(ctx, hook)?;
    }
    // A classic theme's post_class filters are applied to the rows.
    if wprs_theme::classic::loaded(ctx).is_none() {
        require_unhooked(ctx, "post_class")?;
    }
    let post_type = admin.typenow.clone();
    let caps = type_caps(&post_type);
    if !can(ctx, caps.edit_posts, &[])? {
        return Ok(Err("<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to edit posts in this post type.</p>".into()));
    }
    // Handle empty bulk action submissions ("Bulk actions" = -1 or no posts checked)
    // and GET form submissions carrying `_wp_http_referer` by redirecting back cleanly.
    let current_action: Option<Vec<u8>> = if !args.empty("filter_action") {
        None
    } else if let Some(a) = args.get("action").filter(|a| !a.is_empty() && a != b"-1") {
        Some(a)
    } else {
        args.get("action2").filter(|a| !a.is_empty() && a != b"-1")
    };
    let mut selected_ids: Vec<i64> = args
        .get_list("post")
        .into_iter()
        .map(|v| wprs_php::absint(&Value::String(v)).to_int())
        .filter(|&id| id > 0)
        .collect();
    if selected_ids.is_empty()
        && let Some(raw_ids) = args.get("ids")
    {
        selected_ids.extend(
            raw_ids
                .split(|b| *b == b',')
                .map(|v| wprs_php::absint(&Value::String(v.to_vec())).to_int())
                .filter(|&id| id > 0),
        );
    }
    if current_action.is_some()
        && selected_ids.is_empty()
        && args.empty("delete_all")
        && args.empty("delete_all2")
    {
        let base = if ctx.request_uri.is_empty() {
            if post_type == "post" {
                crate::login::admin_url(ctx, "edit.php", "admin")?
            } else {
                crate::login::admin_url(ctx, &format!("edit.php?post_type={post_type}"), "admin")?
            }
        } else {
            ctx.request_uri.clone()
        };
        let location = super::terms::remove_args(
            ctx,
            &[
                "_wp_http_referer",
                "_wpnonce",
                "action",
                "action2",
                "bulk_action",
                "trashed",
                "untrashed",
                "deleted",
                "locked",
                "ids",
                "doaction",
            ],
            &base,
        )?;
        return Ok(Ok(ListTable::redirect_only(post_type, location)));
    }
    let delete_all = !args.empty("delete_all") || !args.empty("delete_all2");
    if delete_all
        || matches!(
            current_action.as_deref(),
            Some(b"trash" | b"untrash" | b"delete")
        )
    {
        require_unhooked(ctx, "check_admin_referer")?;
        let wpnonce = args.get("_wpnonce").unwrap_or_default();
        if !super::media_ajax::verify_nonce(ctx, &wpnonce, "bulk-posts")? {
            let referer = super::edit_form_blocks::wp_get_referer(ctx)?;
            let response =
                super::options::nonce_ays(ctx, admin, referer.as_deref().map(str::as_bytes))?;
            return Ok(Ok(ListTable::response_only(post_type, response)));
        }
        let mut sendback = match super::edit_form_blocks::wp_get_referer(ctx)? {
            Some(referer) if !referer.contains("post.php") => referer.into_bytes(),
            _ => {
                if post_type == "post" {
                    crate::login::admin_url(ctx, "edit.php", "admin")?
                } else {
                    crate::login::admin_url(
                        ctx,
                        &format!("edit.php?post_type={post_type}"),
                        "admin",
                    )?
                }
            }
        };
        sendback = super::terms::remove_args(
            ctx,
            &[
                "_wp_http_referer",
                "_wpnonce",
                "action",
                "action2",
                "bulk_action",
                "trashed",
                "untrashed",
                "deleted",
                "locked",
                "ids",
                "doaction",
                "delete_all",
                "delete_all2",
            ],
            &sendback,
        )?;
        if args.is("post_status", "trash") && !delete_all {
            sendback =
                crate::login::add_query_arg(ctx, &[("post_status", text(b"trash"))], &sendback)?;
        }
        let action_ids = if delete_all {
            let p = ctx.table_prefix();
            let esc_pt = lossy(&wprs_db::esc_sql(post_type.as_bytes()));
            ctx.query_column(&format!(
                "SELECT ID FROM {p}posts WHERE post_type = '{esc_pt}' AND post_status = 'trash'"
            ))
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|id| int(&id))
            .filter(|&id| id > 0)
            .collect::<Vec<_>>()
        } else {
            selected_ids
        };
        let mut query_args: Vec<(&str, Value)> = Vec::new();
        if delete_all || current_action.as_deref() == Some(b"delete") {
            let mut deleted: i64 = 0;
            for id in action_ids {
                if !can(ctx, "delete_post", &[Value::Int(id)])? {
                    return Ok(Err("Sorry, you are not allowed to delete this item.".into()));
                }
                if wprs_rest::wp_delete_post(ctx, id, true).map_err(|e| e.to_string())? {
                    deleted += 1;
                }
            }
            query_args.push(("deleted", Value::Int(deleted)));
        } else if current_action.as_deref() == Some(b"trash") {
            let mut trashed: i64 = 0;
            let mut locked: i64 = 0;
            let mut trashed_ids = Vec::new();
            for id in action_ids {
                if !can(ctx, "delete_post", &[Value::Int(id)])? {
                    return Ok(Err(
                        "Sorry, you are not allowed to move this item to the Trash.".into(),
                    ));
                }
                if check_post_lock(ctx, id, admin.user_id)?.is_some() {
                    locked += 1;
                    continue;
                }
                if wprs_rest::wp_trash_post(ctx, id).map_err(|e| e.to_string())? {
                    trashed += 1;
                    trashed_ids.push(id.to_string());
                }
            }
            if trashed > 0 {
                query_args.push(("trashed", Value::Int(trashed)));
                query_args.push(("ids", text(trashed_ids.join(",").as_bytes())));
            }
            if locked > 0 {
                query_args.push(("locked", Value::Int(locked)));
            }
        } else if current_action.as_deref() == Some(b"untrash") {
            let mut untrashed: i64 = 0;
            let mut untrashed_ids = Vec::new();
            for id in action_ids {
                if !can(ctx, "delete_post", &[Value::Int(id)])? {
                    return Ok(Err(
                        "Sorry, you are not allowed to restore this item from the Trash.".into(),
                    ));
                }
                if wprs_rest::wp_untrash_post(ctx, id).map_err(|e| e.to_string())? {
                    untrashed += 1;
                    untrashed_ids.push(id.to_string());
                }
            }
            if untrashed > 0 {
                query_args.push(("untrashed", Value::Int(untrashed)));
                query_args.push(("ids", text(untrashed_ids.join(",").as_bytes())));
            }
        }
        let location = if query_args.is_empty() {
            sendback
        } else {
            crate::login::add_query_arg(ctx, &query_args, &sendback)?
        };
        return Ok(Ok(ListTable::redirect_only(post_type, location)));
    }
    if let Some(ref custom_action) = current_action
        && !selected_ids.is_empty()
        && !matches!(
            custom_action.as_slice(),
            b"trash" | b"untrash" | b"delete" | b"edit"
        )
    {
        let bulk_hook = format!("handle_bulk_actions-edit-{post_type}");
        if ctx.hooks().has(&bulk_hook, None, None).to_bool() {
            require_unhooked(ctx, "check_admin_referer")?;
            let wpnonce = args.get("_wpnonce").unwrap_or_default();
            if !super::media_ajax::verify_nonce(ctx, &wpnonce, "bulk-posts")? {
                let referer = super::edit_form_blocks::wp_get_referer(ctx)?;
                let response =
                    super::options::nonce_ays(ctx, admin, referer.as_deref().map(str::as_bytes))?;
                return Ok(Ok(ListTable::response_only(post_type, response)));
            }
            let fallback = if post_type == "post" {
                crate::login::admin_url(ctx, "edit.php", "admin")?
            } else {
                crate::login::admin_url(ctx, &format!("edit.php?post_type={post_type}"), "admin")?
            };
            let sendback = match super::edit_form_blocks::wp_get_referer(ctx)? {
                Some(referer) if !referer.contains("post.php") => referer.into_bytes(),
                _ => fallback.clone(),
            };
            let sendback = super::terms::remove_args(
                ctx,
                &[
                    "_wp_http_referer",
                    "_wpnonce",
                    "action",
                    "action2",
                    "bulk_action",
                    "trashed",
                    "untrashed",
                    "deleted",
                    "locked",
                    "ids",
                    "doaction",
                    "delete_all",
                    "delete_all2",
                ],
                &sendback,
            )?;
            let mut ids_arr = PhpArray::new();
            for (i, id) in selected_ids.iter().enumerate() {
                ids_arr.insert(Key::Int(i as i64), Value::Int(*id));
            }
            let filtered = wprs_hooks::apply_filters(
                ctx,
                &bulk_hook,
                Value::String(sendback.clone()),
                &[Value::String(custom_action.clone()), Value::Array(ids_arr)],
            );
            let raw_location = filtered.to_string_bytes();
            let location = crate::login_post::safe_redirect(ctx, &raw_location, &fallback)?;
            return Ok(Ok(ListTable::redirect_only(post_type, location)));
        }
    }
    if current_action.is_none() && !args.empty("_wp_http_referer") {
        let uri = ctx.request_uri.clone();
        let location = super::terms::remove_args(ctx, &["_wp_http_referer", "_wpnonce"], &uri)?;
        return Ok(Ok(ListTable::redirect_only(post_type, location)));
    }
    let hierarchical =
        wprs_model::registry::post_type(post_type.as_bytes()).is_some_and(|t| t.hierarchical);
    let uid = admin.user_id;
    let p = ctx.table_prefix();
    let esc_post_type = lossy(&wprs_db::esc_sql(post_type.as_bytes()));
    // WP_Posts_List_Table::__construct.
    let user_posts_count = ctx
        .query_column(&format!("SELECT COUNT( 1 )\n\t\t\t\tFROM {p}posts\n\t\t\t\tWHERE post_type = '{esc_post_type}'\n\t\t\t\tAND post_status NOT IN ( 'trash','auto-draft','inherit','request-pending','request-confirmed','request-failed','request-completed' )\n\t\t\t\tAND post_author = {uid}"))
        .map_err(|e| e.to_string())?
        .first()
        .map_or(0, |n| int(n));
    let request_author = args
        .non_empty("author")
        .map(|a| filter_ascii_bytes(&a, b",-"))
        .filter(|a| !a.is_empty());
    let edit_others = can(ctx, caps.edit_others_posts, &[])?;
    if user_posts_count != 0
        && !edit_others
        && args.empty("post_status")
        && args.empty("all_posts")
        && request_author.is_none()
        && args.empty("show_sticky")
    {
        args.get.insert(
            Key::from_bytes(b"author".to_vec()),
            Value::Int(i64::try_from(uid).map_err(|_| "user IDs past i64")?),
        );
    }
    let sticky = sticky_posts(ctx)?;
    let mut sticky_posts_count = 0;
    if post_type == "post" && !sticky.is_empty() {
        let ids: Vec<String> = sticky.iter().map(|id| id.abs().to_string()).collect();
        sticky_posts_count = ctx
            .query_column(&format!("SELECT COUNT( 1 )\n\t\t\t\t\tFROM {p}posts\n\t\t\t\t\tWHERE post_type = '{esc_post_type}'\n\t\t\t\t\tAND post_status NOT IN ('trash', 'auto-draft')\n\t\t\t\t\tAND ID IN ({})", ids.join(", ")))
            .map_err(|e| e.to_string())?
            .first()
            .map_or(0, |n| int(n));
    }
    // prepare_items(): the list mode user setting (default 'list').
    let settings = match user_option(ctx, uid, "user-settings")? {
        Value::String(s) => lossy(&s),
        _ => String::new(),
    };
    let parsed_settings = super::page::parse_user_settings(&settings);
    let excerpt_mode = parsed_settings
        .get("posts_list_mode")
        .is_some_and(|m| m == "excerpt");
    // wp_edit_posts_query( $_GET ).
    let mut post_status = Vec::new();
    let mut perm = Vec::new();
    if let Some(status) = args.get("post_status")
        && wprs_model::registry::POST_STATUSES
            .iter()
            .any(|s| s.name.as_bytes() == status.as_slice())
    {
        post_status = status;
        if matches!(post_type.as_str(), "post" | "page") {
            perm = b"readable".to_vec();
        }
    }
    let orderby = match args.get("orderby").and_then(|v| sanitize_orderby(&v)) {
        Some(v) => v,
        None if args.is("post_status", "pending") || args.is("post_status", "draft") => {
            b"modified".to_vec()
        }
        None => Vec::new(),
    };
    let order = match args.get("order").and_then(|v| sanitize_order(&v)) {
        Some(v) => v,
        None if args.is("post_status", "pending") => b"ASC".to_vec(),
        None => Vec::new(),
    };
    let per_page_opt = format!("edit_{post_type}_per_page");
    let per_page = match user_option(ctx, uid, &per_page_opt)? {
        Value::Bool(false) => 20,
        v => {
            let n = v.to_int();
            if n < 1 { 20 } else { n }
        }
    };
    let per_page = {
        let by_opt = wprs_hooks::apply_filters(ctx, &per_page_opt, Value::Int(per_page), &[]);
        let by_posts = wprs_hooks::apply_filters(
            ctx,
            "edit_posts_per_page",
            by_opt,
            &[text(post_type.as_bytes())],
        )
        .to_int();
        if by_posts < 1 { 20 } else { by_posts }
    };
    let orderby_empty = orderby.is_empty() || orderby == b"0";
    let mut extra: Vec<(&str, Value)> = vec![
        ("post_type", text(post_type.as_bytes())),
        ("post_status", Value::String(post_status)),
        ("perm", Value::String(perm)),
        ("order", Value::String(order)),
        ("orderby", Value::String(orderby)),
        ("posts_per_page", Value::Int(per_page)),
    ];
    if hierarchical && orderby_empty {
        for (name, value) in [
            ("orderby", text(b"menu_order title")),
            ("order", text(b"asc")),
            ("posts_per_page", Value::Int(-1)),
            ("posts_per_archive_page", Value::Int(-1)),
            ("fields", text(b"id=>parent")),
        ] {
            match extra.iter_mut().find(|(n, _)| *n == name) {
                Some(entry) => entry.1 = value,
                None => extra.push((name, value)),
            }
        }
    }
    if !args.empty("show_sticky") {
        let ids: PhpArray = match option(ctx, "sticky_posts")? {
            Value::Array(ids) => ids,
            _ => PhpArray::new(),
        };
        extra.push(("post__in", Value::Array(ids)));
    }
    // WP::parse_request(): public query variables (extra first, then $_GET),
    // then the private ones from the extra arguments.
    let mut vars = PhpArray::new();
    const PUBLIC: [&str; 13] = [
        "m",
        "cat",
        "s",
        "paged",
        "author",
        "order",
        "orderby",
        "category_name",
        "tag",
        "taxonomy",
        "term",
        "post_type",
        "post_format",
    ];
    for name in PUBLIC {
        let value = match extra.iter().find(|(n, _)| *n == name) {
            Some((_, v)) => Some(v.clone()),
            None => args.get(name).and_then(|raw| match name {
                "paged" => {
                    let n = wprs_php::absint(&Value::String(raw)).to_int();
                    (n > 0).then(|| Value::String(n.to_string().into_bytes()))
                }
                "m" => {
                    let clean = filter_ascii_bytes(&raw, b"");
                    (!clean.is_empty() && clean.iter().any(|&b| b != b'0'))
                        .then_some(Value::String(clean))
                }
                "cat" | "author" => {
                    let clean = filter_ascii_bytes(&raw, b",-");
                    (!clean.is_empty()).then_some(Value::String(clean))
                }
                "post_format" => {
                    let clean = sanitize_key_bytes(&raw);
                    (!clean.is_empty()).then_some(Value::String(clean.into_bytes()))
                }
                "s" => Some(Value::String(slash_bytes(&raw))),
                _ => Some(Value::String(raw)),
            }),
        };
        let Some(mut value) = value else {
            continue;
        };
        if value.to_bool() {
            value = match value {
                Value::Int(n) => Value::String(n.to_string().into_bytes()),
                v => v,
            };
        }
        if matches!(name, "category_name" | "tag")
            && let Value::String(s) = &value
        {
            value = Value::String(
                s.iter()
                    .map(|&b| if b == b' ' { b'+' } else { b })
                    .collect(),
            );
        }
        vars.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
    }
    const PRIVATE: [&str; 7] = [
        "posts_per_page",
        "posts_per_archive_page",
        "post_type",
        "post_status",
        "post__in",
        "perm",
        "fields",
    ];
    for name in PRIVATE {
        if let Some((_, v)) = extra.iter().find(|(n, _)| *n == name) {
            vars.insert(Key::from_bytes(name.as_bytes().to_vec()), v.clone());
        }
    }
    let vars = super::apply_request_filter(ctx, vars)?;
    let mut query = wprs_query::wp_query::WpQuery::new_main(false);
    query.admin = true;
    query.get_s_nonempty = !args.empty("s");
    query.query(ctx, vars).map_err(|e| e.to_string())?;
    let query_orderby = query
        .query
        .get(&Key::from_bytes(b"orderby".to_vec()))
        .cloned();
    let hierarchical_display = hierarchical && query_orderby == Some(text(b"menu_order title"));
    // get_pagenum() before the pagination arguments are set.
    let requested_page = args.get("paged").map_or(0, |p| text(&p).to_int().abs());
    let total_items = if hierarchical_display {
        query.post_count
    } else if query.found_posts != 0 || requested_page.max(1) == 1 {
        query.found_posts
    } else {
        let counts = count_posts(ctx, &post_type, uid)?;
        let count = |name: &[u8]| {
            counts
                .iter()
                .find(|(s, _)| s.as_bytes() == name)
                .map_or(0, |(_, n)| *n)
        };
        if let Some(status) = args
            .get("post_status")
            .filter(|s| counts.iter().any(|(n, _)| n.as_bytes() == s.as_slice()))
        {
            count(&status)
        } else if !args.empty("show_sticky") {
            sticky_posts_count
        } else if args
            .get("author")
            .is_some_and(|a| u64::try_from(text(&a).to_int()).ok() == Some(uid))
        {
            user_posts_count
        } else {
            let mut total: i64 = counts.iter().map(|(_, n)| n).sum();
            for st in wprs_model::registry::POST_STATUSES
                .iter()
                .filter(|s| !s.show_in_admin_all_list)
            {
                total -= count(st.name.as_bytes());
            }
            total
        }
    };
    let is_trash = args.is("post_status", "trash");
    // set_pagination_args().
    let total_pages = if per_page > 0 {
        (total_items + per_page - 1) / per_page
    } else {
        0
    };
    let mut redirect = None;
    if total_pages > 0 && requested_page.max(1) > total_pages {
        let uri = ctx.request_uri.clone();
        let location = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"paged".to_vec(), Value::Int(total_pages))],
            &uri,
        )
        .map_err(|e| e.to_string())?;
        redirect = Some(location);
    }
    let pagenum = requested_page.min(total_pages).max(1);
    let has_items = query.post_count > 0;
    let cat = query
        .vars
        .get(&Key::from_bytes(b"cat".to_vec()))
        .cloned()
        .unwrap_or(Value::Null);
    let search = match query.vars.get(&Key::from_bytes(b"s".to_vec())) {
        Some(Value::String(s)) => s.clone(),
        _ => Vec::new(),
    };
    let selected_author = if query.flags.is_author {
        match query.vars.get(&Key::from_bytes(b"author".to_vec())) {
            Some(v) => v.to_int(),
            None => 0,
        }
    } else {
        0
    };
    let posts = if hierarchical_display {
        hierarchical_rows(ctx, &query.posts, !args.empty("s"), pagenum, per_page)?
    } else {
        query.posts.iter().map(|p| (p.clone(), 0)).collect()
    };
    // The global post inline_edit()'s touch_time() reads: $wp_query->post,
    // or for the hierarchical display the first displayed page.
    let first_post = posts.first().map(|(p, _)| p.clone());
    // Title, help tabs, screen reader content and the per_page option.
    if post_type == "wp_block" {
        admin.title = "Patterns".into();
        admin.parent_file = "edit.php?post_type=wp_block".into();
        admin.submenu_file = Some("edit.php?post_type=wp_block".into());
    } else if hierarchical {
        admin.title = "Pages".into();
        admin.parent_file = "edit.php?post_type=page".into();
        admin.submenu_file = Some("edit.php?post_type=page".into());
        for (id, title, content) in PAGE_HELP {
            admin
                .screen
                .add_help((id.into(), title.into(), content.into()));
        }
        admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wprs.dev/\">Documentation on Managing Pages</a></p><p><a href=\"https://wprs.dev/\">Support forums</a></p>".into());
    } else {
        admin.title = "Posts".into();
        if post_type == "post" {
            admin.parent_file = "edit.php".into();
            admin.submenu_file = Some("edit.php".into());
        } else {
            admin.parent_file = format!("edit.php?post_type={post_type}");
            admin.submenu_file = Some(format!("edit.php?post_type={post_type}"));
        }
        for (id, title, content) in POST_HELP {
            admin
                .screen
                .add_help((id.into(), title.into(), content.into()));
        }
        admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wprs.dev/\">Documentation on Managing Posts</a></p><p><a href=\"https://wprs.dev/\">Support forums</a></p>".into());
    }
    let (plural, filter) = match post_type.as_str() {
        "page" => ("Pages", "Filter pages list"),
        "wp_block" => ("Patterns", "Filter patterns list"),
        _ => ("Posts", "Filter posts list"),
    };
    let mut headings = wprs_php::PhpArray::new();
    for (name, text) in [
        ("heading_views", filter.to_owned()),
        ("heading_list", format!("{plural} list")),
        ("heading_pagination", format!("{plural} list navigation")),
    ] {
        headings.insert(
            Key::from_bytes(name.as_bytes().to_vec()),
            Value::String(text.into_bytes()),
        );
    }
    admin
        .screen
        .set_screen_reader_content(Value::Array(headings));
    let mut per_page_args = wprs_php::PhpArray::new();
    per_page_args.insert(Key::from_bytes(b"default".to_vec()), Value::Int(20));
    per_page_args.insert(
        Key::from_bytes(b"option".to_vec()),
        Value::String(format!("edit_{post_type}_per_page").into_bytes()),
    );
    admin
        .screen
        .add_option("per_page", Value::Array(per_page_args));

    admin.enqueue_script("inline-edit-post")?;
    admin.enqueue_script("heartbeat")?;
    if post_type == "wp_block" {
        admin.enqueue_script("wp-list-reusable-blocks")?;
        admin.enqueue_style("wp-list-reusable-blocks")?;
    }
    Ok(Ok(ListTable {
        post_type,
        hierarchical,
        hierarchical_display,
        posts,
        first_post,
        has_items,
        total_items,
        total_pages,
        pagenum,
        per_page,
        user_posts_count,
        sticky_posts_count,
        sticky,
        is_trash,
        args,
        cat,
        search,
        selected_author,
        request_author,
        excerpt_mode,
        redirect,
        response: None,
    }))
}

/// _display_rows_hierarchical(): the pages of one list page with their
/// levels, children under their parents and orphans last.
fn hierarchical_rows(
    ctx: &mut Ctx,
    pages: &[Row],
    search: bool,
    pagenum: i64,
    per_page: i64,
) -> Result<Vec<(Row, i64)>> {
    let mut top: Vec<(i64, i64)> = Vec::new();
    // Children keyed by parent, in first-seen parent order.
    let mut children: Vec<(i64, Vec<(i64, i64)>)> = Vec::new();
    for page in pages {
        let (id, raw_parent) = (int(&field(page, "ID")), int(&field(page, "post_parent")));
        let parent = if raw_parent == id { 0 } else { raw_parent };
        if search {
            top.push((id, parent));
            continue;
        }
        if parent > 0 {
            match children.iter_mut().find(|(p, _)| *p == parent) {
                Some((_, list)) => list.push((id, parent)),
                None => children.push((parent, vec![(id, parent)])),
            }
        } else {
            top.push((id, parent));
        }
    }
    let mut count = 0;
    let start = (pagenum - 1) * per_page;
    let end = start + per_page;
    let mut to_display: Vec<(i64, i64)> = Vec::new();
    let mut show = |to_display: &mut Vec<(i64, i64)>, id: i64, level: i64| match to_display
        .iter_mut()
        .find(|(i, _)| *i == id)
    {
        Some(entry) => entry.1 = level,
        None => to_display.push((id, level)),
    };
    for (id, _) in &top {
        if count >= end {
            break;
        }
        if count >= start {
            show(&mut to_display, *id, 0);
        }
        count += 1;
        if !search {
            page_rows(
                ctx,
                &mut children,
                &mut count,
                *id,
                1,
                (start, end),
                &mut to_display,
                &mut show,
            )?;
        }
    }
    if !search && count < end {
        for (_, orphans) in &children {
            for (id, _) in orphans {
                if count >= end {
                    break;
                }
                if count >= start {
                    show(&mut to_display, *id, 0);
                }
                count += 1;
            }
        }
    }
    let mut rows = Vec::new();
    for (id, level) in to_display {
        let page = wprs_theme::comments::get_post(ctx, id)
            .map_err(|e| e.to_string())?
            .ok_or("listed page vanished")?;
        rows.push((page, level));
    }
    Ok(rows)
}

/// _page_rows(): one parent's children, depth first.
#[allow(clippy::too_many_arguments)]
fn page_rows(
    ctx: &mut Ctx,
    children: &mut Vec<(i64, Vec<(i64, i64)>)>,
    count: &mut i64,
    parent: i64,
    level: i64,
    (start, end): (i64, i64),
    to_display: &mut Vec<(i64, i64)>,
    show: &mut impl FnMut(&mut Vec<(i64, i64)>, i64, i64),
) -> Result<()> {
    let Some(at) = children.iter().position(|(p, _)| *p == parent) else {
        return Ok(());
    };
    let list = children[at].1.clone();
    for (id, page_parent) in list {
        if *count >= end {
            break;
        }
        // If the page starts in a subtree, print the parents.
        if *count == start && page_parent > 0 {
            let mut parents = Vec::new();
            let mut current = page_parent;
            while current != 0 && !parents.contains(&current) {
                let Some(post) =
                    wprs_theme::comments::get_post(ctx, current).map_err(|e| e.to_string())?
                else {
                    break;
                };
                parents.push(int(&field(&post, "ID")));
                current = int(&field(&post, "post_parent"));
            }
            let mut n = i64::try_from(parents.len()).map_err(|_| "too many parents")?;
            while let Some(p) = parents.pop() {
                show(to_display, p, level - n);
                n -= 1;
            }
        }
        if *count >= start {
            show(to_display, id, level);
        }
        *count += 1;
        page_rows(
            ctx,
            children,
            count,
            id,
            level + 1,
            (start, end),
            to_display,
            show,
        )?;
    }
    // Required in order to keep track of orphans.
    if let Some(at) = children.iter().position(|(p, _)| *p == parent) {
        children.remove(at);
    }
    Ok(())
}

/// The Columns, Pagination and View mode screen options.
pub fn screen_options(ctx: &mut Ctx, admin: &Admin, table: &ListTable) -> Result<Option<String>> {
    if !wprs_hooks::apply_filters(ctx, "screen_options_show_screen", Value::Bool(true), &[])
        .to_bool()
    {
        return Ok(None);
    }
    let show_submit =
        wprs_hooks::apply_filters(ctx, "screen_options_show_submit", Value::Bool(true), &[])
            .to_bool();
    let mut out =
        String::from("\t\t<fieldset class=\"metabox-prefs\">\n\t\t<legend>Columns</legend>\n\t\t");
    // WP_Screen::render_list_table_columns_preferences(): the columns except
    // cb and title, with the comments label as its screen reader text.
    let columns: Vec<(&str, &str)> = columns(table)
        .into_iter()
        .filter(|(key, _, _)| !matches!(*key, "cb" | "title"))
        .map(|(key, label, _)| (key, if key == "comments" { "Comments" } else { label }))
        .collect();
    let labels: Vec<String> = columns
        .iter()
        .map(|(id, label)| format!("<label><input class=\"hide-column-tog\" name=\"{id}-hide\" type=\"checkbox\" id=\"{id}-hide\" value=\"{id}\" checked='checked' />{label}</label>"))
        .collect();
    out.push_str(&labels.join("\n"));
    let option = admin
        .screen
        .get_option("per_page", Some("option"))
        .ok_or("Missing post list per-page screen option")?;
    let option = lossy(&option.to_string_bytes());
    let (list_checked, excerpt_checked) = if table.excerpt_mode {
        ("", " checked='checked'")
    } else {
        (" checked='checked'", "")
    };
    let submit = if show_submit {
        "\n\t\t<p class=\"submit\"><input type=\"submit\" name=\"screen-options-apply\" id=\"screen-options-apply\" class=\"button button-primary\" value=\"Apply\"  /></p>"
    } else {
        ""
    };
    out.push_str(&format!("\n\t\t</fieldset>\n\t\t\t\t<fieldset class=\"screen-options\">\n\t\t<legend>Pagination</legend>\n\t\t\t\t\t\t\t<label for=\"{option}\">Number of items per page:</label>\n\t\t\t\t<input type=\"number\" step=\"1\" min=\"1\" max=\"999\" class=\"screen-per-page small-text\" name=\"wp_screen_options[value]\"\n\t\t\t\t\tid=\"{option}\"\n\t\t\t\t\tvalue=\"{}\" />\n\t\t\t\t\t\t\t<input type=\"hidden\" name=\"wp_screen_options[option]\" value=\"{option}\" />\n\t\t</fieldset>\n\t\t\t\t<fieldset class=\"metabox-prefs view-mode\">\n\t\t\t<legend>View mode</legend>\n\t\t\t<label for=\"list-view-mode\">\n\t\t\t\t<input id=\"list-view-mode\" type=\"radio\" name=\"mode\" value=\"list\" {list_checked} />\n\t\t\t\tCompact view\t\t\t</label>\n\t\t\t<label for=\"excerpt-view-mode\">\n\t\t\t\t<input id=\"excerpt-view-mode\" type=\"radio\" name=\"mode\" value=\"excerpt\" {excerpt_checked} />\n\t\t\t\tExtended view\t\t\t</label>\n\t\t</fieldset>{submit}", table.per_page));
    Ok(Some(out))
}

/// number_format_i18n() for the default locale.
pub fn number(n: i64) -> String {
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

/// wp_count_posts( $type, 'readable' ) as status => count.
fn count_posts(ctx: &mut Ctx, post_type: &str, uid: u64) -> Result<Vec<(String, i64)>> {
    require_unhooked(ctx, "wp_count_posts")?;
    let p = ctx.table_prefix();
    let esc_post_type = lossy(&wprs_db::esc_sql(post_type.as_bytes()));
    let mut sql = format!(
        "SELECT post_status, COUNT( * ) AS num_posts FROM {p}posts WHERE post_type = '{esc_post_type}'"
    );
    let read_private = match post_type {
        "page" => "read_private_pages",
        // capability_type 'block'.
        "wp_block" => "read_private_blocks",
        _ => "read_private_posts",
    };
    if !can(ctx, read_private, &[])? {
        sql.push_str(&format!(
            " AND (post_status != 'private' OR ( post_author = {uid} AND post_status = 'private' ))"
        ));
    }
    sql.push_str(" GROUP BY post_status");
    let rows = ctx.query_rows(&sql).map_err(|e| e.to_string())?;
    let mut counts: Vec<(String, i64)> = wprs_model::registry::POST_STATUSES
        .iter()
        .map(|s| (s.name.to_string(), 0))
        .collect();
    for row in rows {
        let status = lossy(&field(&row, "post_status"));
        let n = int(&field(&row, "num_posts"));
        match counts.iter_mut().find(|(s, _)| *s == status) {
            Some(entry) => entry.1 = n,
            None => counts.push((status, n)),
        }
    }
    Ok(counts)
}

/// WP_Posts_List_Table::views().
fn views(ctx: &mut Ctx, admin: &Admin, table: &ListTable) -> Result<String> {
    let post_type = &table.post_type;
    let counts = count_posts(ctx, post_type, admin.user_id)?;
    let count = |name: &str| {
        counts
            .iter()
            .find(|(s, _)| s == name)
            .map_or(0, |(_, n)| *n)
    };
    let mut total: i64 = counts.iter().map(|(_, n)| n).sum();
    for st in wprs_model::registry::POST_STATUSES
        .iter()
        .filter(|s| !s.show_in_admin_all_list)
    {
        total -= count(st.name);
    }
    let uid = admin.user_id;
    let args = &table.args;
    let author_is_me = args
        .get("author")
        .is_some_and(|a| u64::try_from(text(&a).to_int()).ok() == Some(uid));
    let mut links: Vec<(String, String, String, bool)> = Vec::new();
    let mut all_url = format!("edit.php?post_type={post_type}");
    let mut mine = None;
    if table.user_posts_count != 0 && table.user_posts_count != total {
        mine = Some((
            format!("edit.php?post_type={post_type}&#038;author={uid}"),
            format!(
                "Mine <span class=\"count\">({})</span>",
                number(table.user_posts_count)
            ),
            author_is_me,
        ));
        all_url.push_str("&#038;all_posts=1");
    }
    // is_base_request(): $_GET without paged.
    let mut vars = args.get.clone();
    vars.remove(&Key::from_bytes(b"paged".to_vec()));
    let count_vars = vars.iter().count();
    let base = if count_vars == 0 {
        true
    } else if count_vars == 1 && !args.empty("post_type") {
        args.is("post_type", post_type)
    } else {
        false
    };
    links.push((
        "all".into(),
        all_url,
        format!("All <span class=\"count\">({})</span>", number(total)),
        base || args.isset("all_posts"),
    ));
    if let Some((url, label, current)) = mine {
        links.push(("mine".into(), url, label, current));
    }
    // get_available_post_statuses(): statuses with at least one post of the type.
    let avail: Vec<String> = counts
        .iter()
        .filter(|(_, n)| *n > 0)
        .map(|(s, _)| s.clone())
        .collect();
    let labels = [
        ("publish", "Published"),
        ("future", "Scheduled"),
        ("draft", "Drafts"),
        ("pending", "Pending"),
        ("private", "Private"),
        ("trash", "Trash"),
    ];
    for (status, label) in labels {
        let n = count(status);
        if !avail.iter().any(|s| s == status) || n == 0 {
            continue;
        }
        let label = match (status, n) {
            ("draft", 1) => "Draft",
            _ => label,
        };
        links.push((
            status.into(),
            format!("edit.php?post_status={status}&#038;post_type={post_type}"),
            format!("{label} <span class=\"count\">({})</span>", number(n)),
            args.is("post_status", status),
        ));
    }
    if table.sticky_posts_count != 0 {
        let at = links
            .iter()
            .position(|l| l.0 == "publish")
            .or_else(|| links.iter().position(|l| l.0 == "all"))
            .unwrap_or(0)
            + 1;
        links.insert(
            at,
            (
                "sticky".into(),
                format!("edit.php?post_type={post_type}&#038;show_sticky=1"),
                format!(
                    "Sticky <span class=\"count\">({})</span>",
                    number(table.sticky_posts_count)
                ),
                !args.empty("show_sticky"),
            ),
        );
    }
    let mut out = lossy(
        &admin
            .screen
            .render_screen_reader_content("heading_views", "h2"),
    );
    let views_hook = format!("views_edit-{post_type}");
    let items: Vec<String> = if ctx.hooks().has(&views_hook, None, None).to_bool() {
        let mut arr = PhpArray::new();
        for (class, url, label, current) in links {
            let current = if current {
                " class=\"current\" aria-current=\"page\""
            } else {
                ""
            };
            arr.insert(
                Key::from_bytes(class.into_bytes()),
                Value::String(format!("<a href=\"{url}\"{current}>{label}</a>").into_bytes()),
            );
        }
        let filtered = wprs_hooks::apply_filters(ctx, &views_hook, Value::Array(arr), &[]);
        let mut rendered = Vec::new();
        if let Value::Array(map) = filtered {
            for (k, v) in map.iter() {
                let class = match k {
                    Key::String(s) => esc_attr(ctx, s)?,
                    Key::Int(n) => n.to_string(),
                };
                let link_html = lossy(&v.to_string_bytes());
                rendered.push(format!("\t<li class='{class}'>{link_html}"));
            }
        }
        rendered
    } else {
        links
            .into_iter()
            .map(|(class, url, label, current)| {
                let current = if current {
                    " class=\"current\" aria-current=\"page\""
                } else {
                    ""
                };
                format!("\t<li class='{class}'><a href=\"{url}\"{current}>{label}</a>")
            })
            .collect()
    };
    if items.is_empty() {
        return Ok(String::new());
    }
    out.push_str("<ul class='subsubsub'>\n");
    out.push_str(&items.join(" |</li>\n"));
    out.push_str("</li>\n</ul>");
    Ok(out)
}

/// The month and category filters of extra_tablenav( 'top' ).
/// WP_List_Table::months_dropdown( $post_type ) for the `post_status` and
/// `m` request arguments.
pub fn months_dropdown(
    ctx: &mut Ctx,
    post_type: &str,
    post_status: Option<&[u8]>,
    m: Option<&[u8]>,
) -> Result<String> {
    let p = ctx.table_prefix();
    let esc_post_type = lossy(&wprs_db::esc_sql(post_type.as_bytes()));
    let extra_checks = match post_status {
        Some(status) if status == b"trash" => " AND post_status = 'trash'".to_string(),
        _ => "AND post_status != 'auto-draft' AND post_status != 'trash'".to_string(),
    };
    let rows = ctx
        .query_rows(&format!("SELECT DISTINCT YEAR( post_date ) AS year, MONTH( post_date ) AS month\n\t\t\t\t\tFROM {p}posts\n\t\t\t\t\tWHERE post_type = '{esc_post_type}'\n\t\t\t\t\t{extra_checks}\n\t\t\t\t\tORDER BY post_date DESC"))
        .map_err(|e| e.to_string())?;
    let mut out = String::new();
    let months: Vec<(i64, i64)> = rows
        .iter()
        .map(|r| (int(&field(r, "year")), int(&field(r, "month"))))
        .collect();
    if !(months.is_empty() || (months.len() == 1 && months[0].1 == 0)) {
        let selected_month = m.map_or(0, |m| text(m).to_int());
        let sel = |v: i64| {
            if v == selected_month {
                " selected='selected'"
            } else {
                ""
            }
        };
        out.push_str(&format!("\t\t<label for=\"filter-by-date\" class=\"screen-reader-text\">Filter by date</label>\n\t\t<select name=\"m\" id=\"filter-by-date\">\n\t\t\t<option{} value=\"0\">All dates</option>\n\t\t", sel(0)));
        const NAMES: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        for (year, month) in months {
            if year == 0 {
                continue;
            }
            let name = NAMES
                .get(usize::try_from(month - 1).unwrap_or(99))
                .ok_or("month out of range")?;
            out.push_str(&format!(
                "<option {} value='{year}{month:02}'>{name} {year}</option>\n",
                sel(year * 100 + month)
            ));
        }
        out.push_str("\t\t</select>\n\t\t");
    }
    Ok(out)
}

fn filters(ctx: &mut Ctx, table: &ListTable) -> Result<String> {
    let p = ctx.table_prefix();
    let args = &table.args;
    let mut out = months_dropdown(
        ctx,
        &table.post_type,
        args.get("post_status").as_deref(),
        args.get("m").as_deref(),
    )?;
    // Only posts have categories and post formats.
    if table.post_type != "post" {
        if !out.is_empty() {
            out.push_str("<input type=\"submit\" name=\"filter_action\" id=\"post-query-submit\" class=\"button button-compact\" value=\"Filter\"  />");
        }
        return Ok(out);
    }
    // categories_dropdown(): wp_dropdown_categories( hide_empty 0, hierarchical, orderby name ).
    out.push_str("<label class=\"screen-reader-text\" for=\"cat\">Filter by category</label>");
    let cats = ctx
        .query_rows(&format!("SELECT t.term_id, t.name, tt.parent FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('category') ORDER BY t.name ASC"))
        .map_err(|e| e.to_string())?;
    // `(string) $selected` of the $cat global.
    let selected = match &table.cat {
        Value::String(s) => s.clone(),
        Value::Int(n) => n.to_string().into_bytes(),
        Value::Bool(true) => b"1".to_vec(),
        Value::Float(f) => f.to_string().into_bytes(),
        _ => Vec::new(),
    };
    out.push_str(&format!(
        "<select  name='cat' id='cat' class='postform'>\n\t<option value='0'{}>All Categories</option>\n",
        if selected == b"0" { " selected='selected'" } else { "" }
    ));
    // Walker_CategoryDropdown over the hierarchy; names pass list_cats
    // (wptexturize).
    let mut walked = Vec::new();
    super::terms::walk(&cats, &mut walked);
    for (cat, depth) in walked {
        let name = wprs_formatting::texturize::wptexturize(ctx, &field(&cat, "name"))
            .map_err(|e| format!("list_cats: {e:?}"))?;
        let id = int(&field(&cat, "term_id"));
        let sel = if id.to_string().as_bytes() == selected.as_slice() {
            " selected=\"selected\""
        } else {
            ""
        };
        let pad = "&nbsp;".repeat(usize::try_from(depth * 3).unwrap_or(0));
        out.push_str(&format!(
            "\t<option class=\"level-{depth}\" value=\"{id}\"{sel}>{pad}{}</option>\n",
            lossy(&name)
        ));
    }
    out.push_str("</select>\n");
    // formats_dropdown(): the used post formats (get_terms, hide_empty,
    // by name), outside the Trash. post_format is not an accepted
    // argument, so "All formats" is selected.
    if !table.is_trash {
        let formats = ctx
            .query_column(&format!(
                "SELECT t.slug FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('post_format') AND tt.count > 0 ORDER BY t.name ASC"
            ))
            .map_err(|e| e.to_string())?;
        if !formats.is_empty() {
            out.push_str("<label for=\"filter-by-format\" class=\"screen-reader-text\">\n\t\t\tFilter by post format\t\t</label>\n\t\t<select name=\"post_format\" id=\"filter-by-format\">\n\t\t\t<option selected='selected' value=\"\">All formats</option>\n\t\t\t");
            for slug in formats {
                let slug = lossy(&slug);
                let slug = slug
                    .strip_prefix("post-format-")
                    .unwrap_or(&slug)
                    .to_string();
                // get_post_format_string().
                let pretty = match slug.as_str() {
                    "standard" => continue,
                    "" => "Standard",
                    "aside" => "Aside",
                    "chat" => "Chat",
                    "gallery" => "Gallery",
                    "link" => "Link",
                    "image" => "Image",
                    "quote" => "Quote",
                    "status" => "Status",
                    "video" => "Video",
                    "audio" => "Audio",
                    _ => "",
                };
                let value = esc_attr(ctx, slug.as_bytes())?;
                out.push_str(&format!(
                    "\t\t\t\t<option value=\"{value}\">{pretty}</option>\n\t\t\t\t"
                ));
            }
            out.push_str("</select>\n\t\t");
        }
    }
    out.push_str("<input type=\"submit\" name=\"filter_action\" id=\"post-query-submit\" class=\"button button-compact\" value=\"Filter\"  />");
    Ok(out)
}

/// display_tablenav( $which ).
fn tablenav(ctx: &mut Ctx, admin: &Admin, table: &ListTable, which: &str) -> Result<String> {
    let caps = type_caps(&table.post_type);
    let mut out = String::new();
    if which == "top" {
        out.push_str(&nonce_field(ctx, "bulk-posts", "_wpnonce")?);
    }
    out.push_str(&format!("\t<div class=\"tablenav {which}\">\n\n"));
    let visibility = if table.has_items { "" } else { " hidden" };
    out.push_str(&format!(
        "\t\t\t\t<div class=\"alignleft actions bulkactions{visibility}\">\n\t\t\t"
    ));
    // get_bulk_actions().
    let mut actions: Vec<(String, String)> = Vec::new();
    if can(ctx, caps.edit_posts, &[])? {
        if table.is_trash {
            actions.push(("untrash".into(), "Restore".into()));
        } else {
            actions.push(("edit".into(), "Bulk edit".into()));
        }
    }
    if can(ctx, caps.delete_posts, &[])? {
        if table.is_trash {
            actions.push(("delete".into(), "Delete permanently".into()));
        } else {
            actions.push(("trash".into(), "Move to Trash".into()));
        }
    }
    let bulk_hook = format!("bulk_actions-edit-{}", table.post_type);
    if ctx.hooks().has(&bulk_hook, None, None).to_bool() {
        let mut arr = PhpArray::new();
        for (value, label) in &actions {
            arr.insert(
                Key::from_bytes(value.as_bytes().to_vec()),
                Value::String(label.as_bytes().to_vec()),
            );
        }
        if let Value::Array(filtered) =
            wprs_hooks::apply_filters(ctx, &bulk_hook, Value::Array(arr), &[])
        {
            actions.clear();
            for (k, v) in filtered.iter() {
                let value = match k {
                    Key::String(s) => esc_attr(ctx, s)?,
                    Key::Int(n) => n.to_string(),
                };
                let label = esc_html(ctx, &v.to_string_bytes())?;
                actions.push((value, label));
            }
        }
    }
    if !actions.is_empty() {
        let (suffix, name, id) = if which == "top" {
            ("top", "action", "doaction")
        } else {
            ("bottom", "action2", "doaction2")
        };
        out.push_str(&format!("<label for=\"bulk-action-selector-{suffix}\" class=\"screen-reader-text\">Select bulk action</label><select name=\"{name}\" id=\"bulk-action-selector-{suffix}\">\n<option value=\"-1\">Bulk actions</option>\n"));
        for (value, label) in actions {
            let class = if value == "edit" {
                " class=\"hide-if-no-js\""
            } else {
                ""
            };
            out.push_str(&format!(
                "\t<option value=\"{value}\"{class}>{label}</option>\n"
            ));
        }
        out.push_str(&format!("</select>\n<input type=\"submit\" name=\"bulk_action\" id=\"{id}\" class=\"button action button-compact\" value=\"Apply\"  />\n"));
    }
    out.push_str("\t\t</div>\n\t\t\t");
    out.push_str("\t<div class=\"alignleft actions\">\n\t\t");
    if which == "top" {
        out.push_str(&filters(ctx, table)?);
    }
    if table.is_trash && table.has_items && can(ctx, caps.edit_others_posts, &[])? {
        out.push_str("<input type=\"submit\" name=\"delete_all\" id=\"delete_all\" class=\"button apply\" value=\"Empty Trash\"  />");
    }
    out.push_str("\t\t</div>\n\t\t");
    out.push_str(&pagination(ctx, admin, table, which)?);
    out.push_str("\n\t\t<br class=\"clear\" />\n\t</div>\n\t\t");
    Ok(out)
}

/// WP_List_Table::pagination().
fn pagination(ctx: &mut Ctx, admin: &Admin, table: &ListTable, which: &str) -> Result<String> {
    let heading = admin
        .screen
        .get_screen_reader_text("heading_pagination")
        .map(|text| lossy(&text.to_string_bytes()))
        .unwrap_or_default();
    pagination_html(
        ctx,
        (table.total_items, table.total_pages, table.pagenum),
        &heading,
        which,
    )
}

/// WP_List_Table::pagination( $which ) for ( total items, total pages,
/// current page ), with the screen's `heading_pagination` text.
pub fn pagination_html(
    ctx: &mut Ctx,
    (total, pages, current): (i64, i64, i64),
    heading: &str,
    which: &str,
) -> Result<String> {
    if total == 0 {
        return Ok("<div class=\"tablenav-pages no-pages\"><span class=\"displaying-num\">0 items</span></div>".into());
    }
    let mut out = String::new();
    if which == "top" && pages > 1 {
        out.push_str(&format!("<h2 class='screen-reader-text'>{heading}</h2>"));
    }
    let items = if total == 1 {
        "1 item".to_string()
    } else {
        format!("{} items", number(total))
    };
    let removable: Vec<(Vec<u8>, Value)> = if ctx
        .hooks()
        .has("removable_query_args", None, None)
        .to_bool()
    {
        let mut defaults = PhpArray::new();
        for (i, a) in super::page::REMOVABLE_QUERY_ARGS.iter().enumerate() {
            defaults.insert(Key::Int(i as i64), text(a.as_bytes()));
        }
        match wprs_hooks::apply_filters(ctx, "removable_query_args", Value::Array(defaults), &[]) {
            Value::Array(arr) => arr
                .iter()
                .map(|(_, v)| (v.to_string_bytes(), Value::Bool(false)))
                .collect(),
            _ => super::page::REMOVABLE_QUERY_ARGS
                .iter()
                .map(|a| (a.as_bytes().to_vec(), Value::Bool(false)))
                .collect(),
        }
    } else {
        super::page::REMOVABLE_QUERY_ARGS
            .iter()
            .map(|a| (a.as_bytes().to_vec(), Value::Bool(false)))
            .collect()
    };
    let host = lossy(&ctx.request_host.clone());
    let uri = lossy(&ctx.request_uri.clone());
    let scheme = if ctx.is_ssl()
        || matches!(
            wprs_options::get(ctx, "siteurl", None),
            Ok(Value::String(ref u)) if u.starts_with(b"https://")
        ) {
        "https"
    } else {
        "http"
    };
    let current_url = format!("{scheme}://{host}{uri}");
    let current_url = if uri.contains('?') {
        wprs_formatting::query_arg::add_query_arg(ctx, &removable, current_url.as_bytes())
            .map_err(|e| e.to_string())?
    } else {
        current_url.into_bytes()
    };
    let link = |ctx: &mut Ctx, page: Option<i64>| -> Result<String> {
        let value = page.map_or(Value::Bool(false), Value::Int);
        let url = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"paged".to_vec(), value)],
            &current_url,
        )
        .map_err(|e| e.to_string())?;
        esc_url(ctx, &url)
    };
    let mut links = Vec::new();
    if current == 1 {
        links.push("<span class=\"tablenav-pages-navspan button disabled\" aria-hidden=\"true\">&laquo;</span>".to_string());
        links.push("<span class=\"tablenav-pages-navspan button disabled\" aria-hidden=\"true\">&lsaquo;</span>".to_string());
    } else {
        links.push(format!("<a class='first-page button' href='{}'><span class='screen-reader-text'>First page</span><span aria-hidden='true'>&laquo;</span></a>", link(ctx, None)?));
        links.push(format!("<a class='prev-page button' href='{}'><span class='screen-reader-text'>Previous page</span><span aria-hidden='true'>&lsaquo;</span></a>", link(ctx, Some((current - 1).max(1)))?));
    }
    let total_pages = format!("<span class='total-pages'>{}</span>", number(pages));
    if which == "bottom" {
        links.push(format!("<span class=\"screen-reader-text\">Current Page</span><span id=\"table-paging\" class=\"paging-input\"><span class=\"tablenav-paging-text\">{current} of {total_pages}</span></span>"));
    } else {
        links.push(format!("<span class=\"paging-input\"><label for=\"current-page-selector\" class=\"screen-reader-text\">Current Page</label><input class='current-page' id='current-page-selector' type='text'\n\t\t\t\t\tname='paged' value='{current}' size='{}' aria-describedby='table-paging' /><span class='tablenav-paging-text'> of {total_pages}</span></span>", pages.to_string().len()));
    }
    if current == pages {
        links.push("<span class=\"tablenav-pages-navspan button disabled\" aria-hidden=\"true\">&rsaquo;</span>".to_string());
        links.push("<span class=\"tablenav-pages-navspan button disabled\" aria-hidden=\"true\">&raquo;</span>".to_string());
    } else {
        links.push(format!("<a class='next-page button' href='{}'><span class='screen-reader-text'>Next page</span><span aria-hidden='true'>&rsaquo;</span></a>", link(ctx, Some((current + 1).min(pages)))?));
        links.push(format!("<a class='last-page button' href='{}'><span class='screen-reader-text'>Last page</span><span aria-hidden='true'>&raquo;</span></a>", link(ctx, Some(pages))?));
    }
    let class = if pages < 2 { " one-page" } else { "" };
    out.push_str(&format!(
        "<div class='tablenav-pages{class}'><span class=\"displaying-num\">{items}</span>\n<span class='pagination-links'>{}</span></div>",
        links.join("\n")
    ));
    Ok(out)
}

/// A list table column: key, label, sortable (orderby, desc_first, abbr,
/// orderby text, initial order).
pub type Column = (
    &'static str,
    &'static str,
    Option<(&'static str, bool, &'static str, &'static str, &'static str)>,
);

fn columns(table: &ListTable) -> Vec<Column> {
    let mut list = all_columns(table);
    let status = table.args.non_empty("post_status").unwrap_or_default();
    if matches!(status.as_slice(), b"pending" | b"draft" | b"future") {
        list.retain(|(key, _, _)| *key != "comments");
    }
    list
}

/// get_columns() before the status check of the comments column.
fn all_columns(table: &ListTable) -> Vec<Column> {
    let hierarchical = table.hierarchical;
    let page_title = if table.args.isset("orderby") {
        "Table ordered by Title."
    } else {
        "Table ordered by Hierarchical Menu Order and Title."
    };
    let comments = "<span class=\"vers comment-grey-bubble\" title=\"Comments\" aria-hidden=\"true\"></span><span class=\"screen-reader-text\">Comments</span>";
    let comments_sort = Some((
        "comment_count",
        false,
        "Comments",
        "Table ordered by Comments.",
        "",
    ));
    if table.post_type == "wp_block" {
        // No author or comments support; wp_pattern_category has
        // show_admin_column.
        return vec![
            ("cb", "", None),
            (
                "title",
                "Title",
                Some(("title", false, "Title", "Table ordered by Title.", "")),
            ),
            ("taxonomy-wp_pattern_category", "Pattern Categories", None),
            (
                "date",
                "Date",
                Some(("date", true, "Date", "Table ordered by Date.", "desc")),
            ),
        ];
    }
    if hierarchical {
        vec![
            ("cb", "", None),
            (
                "title",
                "Title",
                Some(("title", false, "Title", page_title, "asc")),
            ),
            ("author", "Author", None),
            ("comments", comments, comments_sort),
            (
                "date",
                "Date",
                Some(("date", true, "Date", "Table ordered by Date.", "")),
            ),
        ]
    } else {
        vec![
            ("cb", "", None),
            (
                "title",
                "Title",
                Some(("title", false, "Title", "Table ordered by Title.", "")),
            ),
            ("author", "Author", None),
            ("categories", "Categories", None),
            ("tags", "Tags", None),
            ("comments", comments, comments_sort),
            (
                "date",
                "Date",
                Some(("date", true, "Date", "Table ordered by Date.", "desc")),
            ),
        ]
    }
}

/// The `$current_orderby` and `$current_order` of the column headers.
fn current_sort(table: &ListTable) -> (String, String) {
    let orderby = table
        .args
        .get("orderby")
        .map_or(String::new(), |o| lossy(&o));
    let order = if table.args.is("order", "desc") {
        "desc"
    } else {
        "asc"
    };
    (orderby, order.to_string())
}

/// print_table_description().
fn table_description(table: &ListTable) -> String {
    table_description_html(&columns(table), current_sort(table))
}

/// print_table_description() for the columns and ( $_GET['orderby'],
/// 'desc' or 'asc' ).
pub fn table_description_html(
    columns: &[Column],
    (mut current_orderby, mut current_order): (String, String),
) -> String {
    for &(_, _, sort) in columns {
        let Some((orderby, _, _, text, initial)) = sort else {
            continue;
        };
        if current_orderby.is_empty() && !initial.is_empty() {
            current_orderby = orderby.into();
            current_order = initial.into();
        }
        if current_orderby == orderby {
            let order = if current_order == "asc" {
                "Ascending."
            } else {
                "Descending."
            };
            return format!("<caption class=\"screen-reader-text\">{text} {order}</caption>");
        }
    }
    String::new()
}

/// print_column_headers( $with_id ).
fn column_headers(ctx: &mut Ctx, table: &ListTable, cb_id: u32) -> Result<String> {
    column_headers_html(ctx, &columns(table), current_sort(table), cb_id)
}

/// print_column_headers( $with_id ) for the columns (none hidden, `title`
/// primary) and the current sort.
pub fn column_headers_html(
    ctx: &mut Ctx,
    columns: &[Column],
    (mut current_orderby, mut current_order): (String, String),
    cb_id: u32,
) -> Result<String> {
    let with_id = cb_id == 1;
    let host = lossy(&ctx.request_host.clone());
    let uri = lossy(&ctx.request_uri.clone());
    let scheme = if ctx.is_ssl()
        || matches!(
            wprs_options::get(ctx, "siteurl", None),
            Ok(Value::String(ref u)) if u.starts_with(b"https://")
        ) {
        "https"
    } else {
        "http"
    };
    let current_url = format!("{scheme}://{host}{uri}");
    let current_url = wprs_formatting::query_arg::add_query_arg(
        ctx,
        &[(b"paged".to_vec(), Value::Bool(false))],
        current_url.as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    let mut out = String::new();
    for &(key, label, sort) in columns {
        let mut class = vec!["manage-column".to_string(), format!("column-{key}")];
        let (mut aria, mut abbr_attr, mut order_text) =
            (String::new(), String::new(), String::new());
        let mut display = label.to_string();
        if key == "cb" {
            class.push("check-column".into());
            display = format!(
                "<input id=\"cb-select-all-{cb_id}\" type=\"checkbox\" />\n\t\t\t<label for=\"cb-select-all-{cb_id}\"><span class=\"screen-reader-text\">Select All</span></label>"
            );
        } else if key == "comments" {
            class.push("num".into());
        }
        if key == "title" {
            class.push("column-primary".into());
        }
        if let Some((orderby, desc_first, abbr, _, initial)) = sort {
            if current_orderby.is_empty() && !initial.is_empty() {
                current_orderby = orderby.into();
                current_order = initial.into();
            }
            let order;
            if current_orderby == orderby {
                if current_order == "asc" {
                    order = "desc";
                    aria = " aria-sort=\"ascending\"".into();
                } else {
                    order = "asc";
                    aria = " aria-sort=\"descending\"".into();
                }
                class.push("sorted".into());
                class.push(current_order.clone());
            } else {
                order = if desc_first { "desc" } else { "asc" };
                class.push("sortable".into());
                class.push(if order == "desc" { "asc" } else { "desc" }.into());
                order_text = format!(
                    " <span class=\"screen-reader-text\">{}</span>",
                    if order == "asc" {
                        "Sort ascending."
                    } else {
                        "Sort descending."
                    }
                );
            }
            abbr_attr = format!(" abbr=\"{abbr}\"");
            let url = wprs_formatting::query_arg::add_query_arg(
                ctx,
                &[
                    (b"orderby".to_vec(), text(orderby.as_bytes())),
                    (b"order".to_vec(), text(order.as_bytes())),
                ],
                &current_url,
            )
            .map_err(|e| e.to_string())?;
            let url = esc_url(ctx, &url)?;
            display = format!(
                "<a href=\"{url}\"><span>{display}</span><span class=\"sorting-indicators\"><span class=\"sorting-indicator asc\" aria-hidden=\"true\"></span><span class=\"sorting-indicator desc\" aria-hidden=\"true\"></span></span>{order_text}</a>"
            );
        }
        let tag = if key == "cb" { "td" } else { "th" };
        let scope = if tag == "th" { "scope=\"col\"" } else { "" };
        let id = if with_id {
            format!("id='{key}'")
        } else {
            String::new()
        };
        out.push_str(&format!(
            "<{tag} {scope} {id} class='{}' {aria} {abbr_attr}>{display}</{tag}>",
            class.join(" ")
        ));
    }
    Ok(out)
}

/// get_the_title() in wp-admin (no Protected:/Private: prefixes), then the
/// esc_html the list table adds to `the_title`.
pub fn admin_title(ctx: &mut Ctx, post: &Row) -> Result<String> {
    let title = field(post, "post_title");
    let id = wprs_query::wp_query::post_id(post);
    let filtered =
        wprs_hooks::apply_filters(ctx, "the_title", Value::String(title), &[Value::Int(id)])
            .to_string_bytes();
    esc_html(ctx, &filtered)
}

/// _draft_or_post_title().
pub fn draft_or_post_title(ctx: &mut Ctx, post: &Row) -> Result<String> {
    let title = admin_title(ctx, post)?;
    let title = if title.is_empty() {
        "(no title)".to_string()
    } else {
        title
    };
    esc_html(ctx, title.as_bytes())
}

fn terms(ctx: &mut Ctx, id: i64, taxonomy: &str) -> Result<Vec<Row>> {
    wprs_feeds::terms::get_the_terms(ctx, id, taxonomy).map_err(|e| e.to_string())
}

/// esc_textarea(): htmlspecialchars( ENT_QUOTES ) for UTF-8 text.
pub fn esc_textarea(value: &[u8]) -> Result<Vec<u8>> {
    let value = lossy(value);
    Ok(value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
        .into_bytes())
}

/// mysql2date( $format, post_date ) for the fixed formats used here.
fn date_parts(post: &Row) -> Result<chrono::NaiveDateTime> {
    let date = lossy(&field(post, "post_date"));
    chrono::NaiveDateTime::parse_from_str(&date, "%Y-%m-%d %H:%M:%S")
        .map_err(|_| format!("unparseable post date {date}"))
}

/// Read the first postmeta value for `(id, key)` (in `meta_id ASC` order),
/// using the primed per-post metadata cache when available.
fn post_meta_first(ctx: &mut Ctx, id: i64, key: &str) -> Result<Option<Vec<u8>>> {
    if let Some(entries) = ctx.cache.get_meta(wprs_cache::MetaGroup::Post, id) {
        return Ok(entries
            .iter()
            .find(|(k, _)| k.as_slice() == key.as_bytes())
            .map(|(_, v)| v.clone()));
    }
    let p = ctx.table_prefix();
    Ok(ctx
        .query_column(&format!(
            "SELECT meta_value FROM {p}postmeta WHERE post_id = {id} AND meta_key = '{key}' ORDER BY meta_id ASC LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

/// Per-request memoization of `current_user_can('edit_post'|'delete_post', $post_id)`
/// across rows of a posts list table when no capability hooks are registered.
struct PostCapCache {
    hooks_clean: bool,
    page_for_posts: i64,
    page_on_front: i64,
    privacy_policy: i64,
    memo: HashMap<(&'static str, bool, String, String), bool>,
}

impl PostCapCache {
    fn new(ctx: &mut Ctx) -> Result<Self> {
        let hooks_clean = !ctx.hooks().has("map_meta_cap", None, None).to_bool()
            && !ctx.hooks().has("user_has_cap", None, None).to_bool();
        let page_for_posts = int(&option_bytes(ctx, "page_for_posts")?);
        let page_on_front = int(&option_bytes(ctx, "page_on_front")?);
        let privacy_policy = int(&option_bytes(ctx, "wp_page_for_privacy_policy")?);
        Ok(Self {
            hooks_clean,
            page_for_posts,
            page_on_front,
            privacy_policy,
            memo: HashMap::new(),
        })
    }

    fn can_post(
        &mut self,
        ctx: &mut Ctx,
        cap: &'static str,
        id: i64,
        is_author: bool,
        post_type: &str,
        status: &str,
    ) -> Result<bool> {
        if self.hooks_clean
            && matches!(cap, "edit_post" | "delete_post")
            && matches!(post_type, "post" | "page")
            && status != "trash"
            && id != self.page_for_posts
            && id != self.page_on_front
            && id != self.privacy_policy
        {
            let key = (cap, is_author, post_type.to_owned(), status.to_owned());
            if let Some(&allowed) = self.memo.get(&key) {
                return Ok(allowed);
            }
            let allowed = can(ctx, cap, &[Value::Int(id)])?;
            self.memo.insert(key, allowed);
            return Ok(allowed);
        }
        can(ctx, cap, &[Value::Int(id)])
    }
}

/// wp_check_post_lock(): the user holding a current edit lock, if another.
pub fn check_post_lock(ctx: &mut Ctx, id: i64, uid: u64) -> Result<Option<i64>> {
    let Some(lock) = post_meta_first(ctx, id, "_edit_lock")?.filter(|l| !l.is_empty() && l != b"0")
    else {
        return Ok(None);
    };
    let mut parts = lock.splitn(2, |&b| b == b':');
    let time = parts.next().unwrap_or_default().to_vec();
    let user = match parts.next() {
        Some(user) => user.to_vec(),
        None => post_meta_first(ctx, id, "_edit_last")?.unwrap_or_default(),
    };
    let user = int(&user);
    // get_userdata( $user ).
    let user_exists = if user <= 0 {
        false
    } else if ctx.cache.get_user(user).is_some() {
        true
    } else {
        let p = ctx.table_prefix();
        !ctx.query_column(&format!("SELECT ID FROM {p}users WHERE ID = {user}"))
            .map_err(|e| e.to_string())?
            .is_empty()
    };
    if !user_exists {
        return Ok(None);
    }
    require_unhooked(ctx, "wp_check_post_lock_window")?;
    let time = int(&time);
    if time != 0 && time > ctx.now() - 150 && u64::try_from(user).ok() != Some(uid) {
        return Ok(Some(user));
    }
    Ok(None)
}

/// get_post_ancestors() for a post with a parent.
fn post_ancestors(ctx: &mut Ctx, id: i64, parent: i64) -> Result<Vec<i64>> {
    let mut ancestors = vec![parent];
    let mut current = parent;
    while let Some(ancestor) =
        wprs_theme::comments::get_post(ctx, current).map_err(|e| e.to_string())?
    {
        let next = int(&field(&ancestor, "post_parent"));
        if next == 0 || next == id || ancestors.contains(&next) {
            break;
        }
        current = next;
        ancestors.push(next);
    }
    Ok(ancestors)
}

/// One WP_Posts_List_Table::single_row().
#[allow(clippy::too_many_arguments)]
fn row(
    ctx: &mut Ctx,
    uid: u64,
    table: &ListTable,
    post: &Row,
    level: i64,
    pending: i64,
    now: chrono::NaiveDateTime,
    cap_cache: &mut PostCapCache,
) -> Result<String> {
    let id = wprs_query::wp_query::post_id(post);
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let status = lossy(&field(post, "post_status"));
    let author = int(&field(post, "post_author"));
    let parent = int(&field(post, "post_parent"));
    let post_type = lossy(&field(post, "post_type"));
    let lock_holder = check_post_lock(ctx, id, uid)?;
    let depth = if parent != 0 {
        i64::try_from(post_ancestors(ctx, id, parent)?.len()).map_err(|_| "deep ancestry")?
    } else {
        0
    };
    // get_post_class( 'iedit author-… level-0', $post_id ) in wp-admin.
    let mut classes = vec![
        "iedit".to_string(),
        format!(
            "author-{}",
            if u64::try_from(author).ok() == Some(uid) {
                "self"
            } else {
                "other"
            }
        ),
    ];
    if lock_holder.is_some() {
        classes.push("wp-locked".into());
    }
    classes.extend([
        format!("level-{depth}"),
        format!("post-{id}"),
        format!("type-{post_type}"),
        format!("status-{status}"),
    ]);
    let post_format = wprs_theme::classic::post::get_post_format_for(ctx, post)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    // post_type_supports( 'post-formats' ): posts only.
    if table.post_type == "post" {
        let slug = if post_format.is_empty() || post_format == b"0" {
            "standard".to_owned()
        } else {
            super::page::sanitize_html_class(ctx, &post_format, "")?
        };
        classes.push(format!("format-{slug}"));
    }
    let password = field(post, "post_password");
    let password_required = wprs_feeds::content::post_password_required(ctx, post);
    if password_required {
        classes.push("post-password-required".into());
    } else if !password.is_empty() {
        classes.push("post-password-protected".into());
    }
    // current_theme_supports( 'post-thumbnails' ) && has_post_thumbnail().
    let thumbnails_supported =
        wprs_theme::theme_info::current_theme_supports(ctx, "post-thumbnails")
            .map_err(|e| e.to_string())?;
    let thumbnail = post_meta_first(ctx, id, "_thumbnail_id")?.map_or(0, |v| int(&v));
    require_unhooked(ctx, "post_thumbnail_id")?;
    require_unhooked(ctx, "has_post_thumbnail")?;
    let has_thumbnail = thumbnail != 0;
    if thumbnails_supported && has_thumbnail && !password_required {
        classes.push("has-post-thumbnail".into());
    }
    let is_sticky = table.sticky.contains(&id);
    if is_sticky {
        classes.push("status-sticky".into());
    }
    classes.push("hentry".into());
    let (categories, tags, formats) = if table.post_type == "post" {
        (
            terms(ctx, id, "category")?,
            terms(ctx, id, "post_tag")?,
            terms(ctx, id, "post_format")?,
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };
    // wp_block's taxonomy (not public: no post class).
    let pattern_categories = if table.post_type == "wp_block" {
        terms(ctx, id, "wp_pattern_category")?
    } else {
        Vec::new()
    };
    for (prefix, list) in [
        ("category", &categories),
        ("tag", &tags),
        ("post_format", &formats),
    ] {
        for term in list.iter() {
            let slug = field(term, "slug");
            if slug.is_empty() || slug == b"0" {
                continue;
            }
            let id = int(&field(term, "term_id")).to_string();
            let mut class = super::page::sanitize_html_class(ctx, &slug, &id)?;
            if text(class.as_bytes()).numeric_value().is_some()
                || class.trim_matches('-').is_empty()
            {
                class = id.clone();
            }
            let class = format!("{prefix}-{class}");
            classes.push(if prefix == "tag" {
                class
            } else {
                super::page::sanitize_html_class(ctx, class.as_bytes(), &format!("{prefix}-{id}"))?
            });
        }
    }
    // apply_filters( 'post_class', $classes, $css_class, $post_id ), then
    // array_unique() (the filter, for a classic theme that adds one).
    if wprs_theme::classic::loaded(ctx).is_some()
        && ctx.hooks.has("post_class", None, None).to_bool()
    {
        let css_count = if lock_holder.is_some() { 4 } else { 3 };
        let to_list = |items: &[String]| {
            let mut array = wprs_php::PhpArray::new();
            for (i, c) in items.iter().enumerate() {
                array.insert(
                    wprs_php::Key::Int(i as i64),
                    Value::String(c.as_bytes().to_vec()),
                );
            }
            Value::Array(array)
        };
        let css = to_list(&classes[..css_count]);
        let filtered =
            wprs_hooks::apply_filters(ctx, "post_class", to_list(&classes), &[css, Value::Int(id)]);
        wprs_theme::classic::take_hook_error(ctx).map_err(|e| e.to_string())?;
        if let Value::Array(filtered) = filtered {
            let mut unique: Vec<String> = Vec::new();
            for (_, class) in filtered.iter() {
                let class = lossy(&class.to_string_bytes());
                if !class.is_empty() && !unique.contains(&class) {
                    unique.push(class);
                }
            }
            classes = unique;
        }
    }
    let is_author = u64::try_from(author).ok() == Some(uid);
    let can_edit = cap_cache.can_post(ctx, "edit_post", id, is_author, &post_type, &status)?;
    let title = draft_or_post_title(ctx, post)?;
    let mut out = format!(
        "\t\t\t\t<tr id=\"post-{id}\" class=\"{}\">\n\t\t\t",
        classes.join(" ")
    );
    // column_cb.
    out.push_str("<td class=\"check-column\">");
    if can_edit {
        out.push_str(&format!("\t\t\t<input id=\"cb-select-{id}\" type=\"checkbox\" name=\"post[]\" value=\"{id}\" />\n\t\t\t<label for=\"cb-select-{id}\">\n\t\t\t\t<span class=\"screen-reader-text\">\n\t\t\t\tSelect {title}\t\t\t\t</span>\n\t\t\t</label>\n\t\t\t<div class=\"locked-indicator\">\n\t\t\t\t<span class=\"locked-indicator-icon\" aria-hidden=\"true\"></span>\n\t\t\t\t<span class=\"screen-reader-text\">\n\t\t\t\t&#8220;{title}&#8221; is locked\t\t\t\t</span>\n\t\t\t</div>\n\t\t\t"));
    }
    out.push_str("</td>");
    // Title column.
    let raw_title = field(post, "post_title");
    let aria = if raw_title.is_empty() || raw_title == b"0" {
        b"no title".to_vec()
    } else {
        raw_title.clone()
    };
    let aria = esc_attr(ctx, &aria)?;
    out.push_str(&format!("<th scope=\"row\" class=\"title column-title has-row-actions column-primary page-title\" data-colname=\"Title\" aria-label=\"{aria}\">"));
    let edit_link = format!("{site}/wp-admin/post.php?post={id}&amp;action=edit");
    // column_title(): the level of a child sent at level 0.
    let mut current_level = level;
    let mut parent_name = None;
    if table.hierarchical_display && current_level == 0 && parent > 0 {
        let mut find = parent;
        while find > 0 {
            let Some(found) =
                wprs_theme::comments::get_post(ctx, find).map_err(|e| e.to_string())?
            else {
                break;
            };
            current_level += 1;
            find = int(&field(&found, "post_parent"));
            if parent_name.is_none() {
                parent_name = Some(admin_title(ctx, &found)?);
            }
        }
    }
    if can_edit && status != "trash" {
        let (avatar, text) = match lock_holder {
            Some(holder) => {
                let avatar = wprs_theme::comments::get_user_avatar(ctx, holder, 18, b"", b"")
                    .map_err(|e| e.to_string())?;
                let name = wprs_query::cache::get_user_field(ctx, holder, "display_name")
                    .map_err(|e| e.to_string())?
                    .unwrap_or_default();
                let text = esc_html(ctx, &[name.as_slice(), b" is currently editing"].concat())?;
                (lossy(&avatar), text)
            }
            None => (String::new(), String::new()),
        };
        out.push_str(&format!("<div class=\"locked-info\"><span class=\"locked-avatar\">{avatar}</span> <span class=\"locked-text\">{text}</span></div>\n"));
    }
    let pad = "<span aria-hidden=\"true\">&#8212;</span> "
        .repeat(usize::try_from(current_level).unwrap_or(0));
    let (mut described_by, mut linked, mut nolink) = (String::new(), String::new(), String::new());
    if parent != 0
        && let Some(parent_post) =
            wprs_theme::comments::get_post(ctx, parent).map_err(|e| e.to_string())?
    {
        let parent_title = admin_title(ctx, &parent_post)?;
        let parent_title = lossy(
            &wprs_formatting::text::strip_all_tags::<String>(
                &Value::String(parent_title.into_bytes()),
                false,
            )
            .map_err(|e| format!("strip_all_tags: {e:?}"))?,
        );
        let child_of = esc_html(
            ctx,
            format!(
                "Child of {}",
                parent_title.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0B'])
            )
            .as_bytes(),
        )?;
        described_by = format!(" aria-describedby=\"post-hierarchy-{id}\"");
        linked = format!("<span id=\"post-hierarchy-{id}\" class=\"hidden\">{child_of}</span>");
        nolink = format!(
            "<span id=\"post-hierarchy-{id}\" class=\"screen-reader-text\"> ({child_of})</span>"
        );
    }
    out.push_str("<strong>");
    if can_edit && status != "trash" {
        out.push_str(&format!(
            "{pad}<a class=\"row-title\" href=\"{edit_link}\"{described_by}>{title}</a>{linked}"
        ));
    } else {
        out.push_str(&format!("{pad}<span>{title}{nolink}</span>"));
    }
    // _post_states().
    let mut states: Vec<String> = Vec::new();
    if !password.is_empty() {
        states.push("Password protected".into());
    }
    let request_status = table.args.get("post_status").unwrap_or_default();
    if status == "private" && request_status != b"private" {
        states.push("Private".into());
    }
    if status == "draft" || status == "trash" {
        if post_meta_first(ctx, id, "_customize_changeset_uuid")?
            .is_some_and(|v| !v.is_empty() && v != b"0")
        {
            states.push("Customization Draft".into());
        } else if status == "draft" && request_status != b"draft" {
            states.push("Draft".into());
        }
    }
    if status == "pending" && request_status != b"pending" {
        states.push("Pending".into());
    }
    if is_sticky {
        states.push("Sticky".into());
    }
    if status == "future" {
        states.push("Scheduled".into());
    }
    if option_bytes(ctx, "show_on_front")? == b"page" {
        if int(&option_bytes(ctx, "page_on_front")?) == id {
            states.push("Front Page".into());
        }
        if int(&option_bytes(ctx, "page_for_posts")?) == id {
            states.push("Posts Page".into());
        }
    }
    if int(&option_bytes(ctx, "wp_page_for_privacy_policy")?) == id {
        states.push("Privacy Policy Page".into());
    }
    if ctx.hooks().has("display_post_states", None, None).to_bool() {
        let mut arr = PhpArray::new();
        for (i, state) in states.iter().enumerate() {
            arr.insert(Key::Int(i as i64), Value::String(state.as_bytes().to_vec()));
        }
        if let Value::Array(filtered) = wprs_hooks::apply_filters(
            ctx,
            "display_post_states",
            Value::Array(arr),
            &[Value::Int(id)],
        ) {
            states.clear();
            for (_, v) in filtered.iter() {
                states.push(esc_html(ctx, &v.to_string_bytes())?);
            }
        }
    }
    if !states.is_empty() {
        out.push_str(" &mdash; ");
        let n = states.len();
        for (i, state) in states.iter().enumerate() {
            let suffix = if i + 1 < n { ", " } else { "" };
            out.push_str(&format!("<span class='post-state'>{state}{suffix}</span>"));
        }
    }
    if let Some(name) = parent_name {
        out.push_str(&format!(
            " | Parent Page: {}",
            esc_html(ctx, name.as_bytes())?
        ));
    }
    out.push_str("</strong>\n");
    // get_inline_data().
    if can_edit {
        let date = date_parts(post)?;
        let inline_title = esc_textarea(wprs_formatting::protocols::trim(&raw_title))?;
        let esc = |ctx: &mut Ctx, name: &str| esc_html(ctx, &field(post, name));
        let comment_status = esc(ctx, "comment_status")?;
        let ping_status = esc(ctx, "ping_status")?;
        let status_html = esc(ctx, "post_status")?;
        let password_html = esc_html(ctx, &password)?;
        let cat_ids: Vec<String> = categories
            .iter()
            .map(|t| int(&field(t, "term_id")).to_string())
            .collect();
        let tag_names: Vec<Vec<u8>> = tags.iter().map(|t| field(t, "name")).collect();
        let tag_list = esc_html(ctx, &tag_names.join(b", ".as_slice()))?;
        let template = post_meta_first(ctx, id, "_wp_page_template")?;
        // `$post->page_template ? esc_html( $post->page_template ) : 'default'`.
        let page_template = match template.as_deref() {
            Some(t) if !t.is_empty() && t != b"0" => esc_html(ctx, t)?,
            _ => "default".to_string(),
        };
        out.push_str(&format!(
            "\n<div class=\"hidden\" id=\"inline_{id}\">\n\t<div class=\"post_title\">{}</div>\n\t<div class=\"post_name\">{}</div>\n\t<div class=\"post_author\">{author}</div>\n\t<div class=\"comment_status\">{comment_status}</div>\n\t<div class=\"ping_status\">{ping_status}</div>\n\t<div class=\"_status\">{status_html}</div>\n\t<div class=\"jj\">{}</div>\n\t<div class=\"mm\">{}</div>\n\t<div class=\"aa\">{}</div>\n\t<div class=\"hh\">{}</div>\n\t<div class=\"mn\">{}</div>\n\t<div class=\"ss\">{}</div>\n\t<div class=\"post_password\">{password_html}</div>{}</div>",
            lossy(&inline_title),
            lossy(&field(post, "post_name")),
            date.format("%d"),
            date.format("%m"),
            date.format("%Y"),
            date.format("%H"),
            date.format("%M"),
            date.format("%S"),
            if table.hierarchical {
                format!("<div class=\"post_parent\">{}</div><div class=\"page_template\">{page_template}</div><div class=\"menu_order\">{}</div>", int(&field(post, "post_parent")), int(&field(post, "menu_order")))
            } else if table.post_type == "wp_block" {
                // get_terms_to_edit(): esc_attr() of the comma-joined names.
                let names: Vec<Vec<u8>> = pattern_categories.iter().map(|t| field(t, "name")).collect();
                let joined = esc_attr(ctx, &names.join(b",".as_slice()))?.replace(',', ", ");
                format!("<div class=\"page_template\">{page_template}</div><div class=\"tags_input\" id=\"wp_pattern_category_{id}\">{}</div><div class=\"sticky\">{}</div>", esc_html(ctx, joined.as_bytes())?, if is_sticky { "sticky" } else { "" })
            } else {
                format!("<div class=\"page_template\">{page_template}</div><div class=\"post_category\" id=\"category_{id}\">{}</div><div class=\"tags_input\" id=\"post_tag_{id}\">{tag_list}</div><div class=\"sticky\">{}</div><div class=\"post_format\">{}</div>", cat_ids.join(","), if is_sticky { "sticky" } else { "" }, esc_html(ctx, &post_format)?)
            },
        ));
    }
    // handle_row_actions().
    let mut actions: Vec<(String, String)> = Vec::new();
    if can_edit && status != "trash" {
        actions.push((
            "edit".into(),
            format!(
                "<a href=\"{edit_link}\" aria-label=\"{}\">Edit</a>",
                esc_attr(ctx, format!("Edit &#8220;{title}&#8221;").as_bytes())?
            ),
        ));
        let quick_edit_enabled = table.post_type != "wp_block"
            && wprs_hooks::apply_filters(
                ctx,
                "quick_edit_enabled_for_post_type",
                Value::Bool(true),
                &[text(table.post_type.as_bytes())],
            )
            .to_bool();
        if quick_edit_enabled {
            actions.push(("inline hide-if-no-js".into(), format!("<button type=\"button\" class=\"button-link editinline\" aria-label=\"{}\" aria-expanded=\"false\">Quick&nbsp;Edit</button>", esc_attr(ctx, format!("Quick edit &#8220;{title}&#8221; inline").as_bytes())?)));
        }
    }
    if cap_cache.can_post(ctx, "delete_post", id, is_author, &post_type, &status)? {
        if status == "trash" {
            let n = nonce(ctx, &format!("untrash-post_{id}"))?;
            actions.push(("untrash".into(), format!("<a href=\"{site}/wp-admin/post.php?post={id}&amp;action=untrash&amp;_wpnonce={n}\" aria-label=\"{}\">Restore</a>", esc_attr(ctx, format!("Restore &#8220;{title}&#8221; from the Trash").as_bytes())?)));
            let n = nonce(ctx, &format!("delete-post_{id}"))?;
            actions.push(("delete".into(), format!("<a href=\"{site}/wp-admin/post.php?post={id}&amp;action=delete&amp;_wpnonce={n}\" class=\"submitdelete\" aria-label=\"{}\">Delete Permanently</a>", esc_attr(ctx, format!("Delete &#8220;{title}&#8221; permanently").as_bytes())?)));
        } else {
            let n = nonce(ctx, &format!("trash-post_{id}"))?;
            actions.push(("trash".into(), format!("<a href=\"{site}/wp-admin/post.php?post={id}&amp;action=trash&amp;_wpnonce={n}\" class=\"submitdelete\" aria-label=\"{}\">Trash</a>", esc_attr(ctx, format!("Move &#8220;{title}&#8221; to the Trash").as_bytes())?)));
        }
    }
    // is_post_type_viewable(): wp_block is not public.
    let viewable = table.post_type != "wp_block";
    let permalink = if viewable {
        lossy(&wprs_feeds::content::get_permalink(ctx, post).map_err(|e| e.to_string())?)
    } else {
        String::new()
    };
    if !viewable {
    } else if matches!(status.as_str(), "pending" | "draft" | "future") {
        if can_edit {
            let preview_raw = wprs_formatting::query_arg::add_query_arg(
                ctx,
                &[(b"preview".to_vec(), text(b"true"))],
                permalink.as_bytes(),
            )
            .map_err(|e| e.to_string())?;
            let preview = esc_url(ctx, &preview_raw)?;
            actions.push((
                "view".into(),
                format!(
                    "<a href=\"{preview}\" rel=\"bookmark\" aria-label=\"{}\">Preview</a>",
                    esc_attr(ctx, format!("Preview &#8220;{title}&#8221;").as_bytes())?
                ),
            ));
        }
    } else if status != "trash" {
        actions.push((
            "view".into(),
            format!(
                "<a href=\"{permalink}\" rel=\"bookmark\" aria-label=\"{}\">View</a>",
                esc_attr(ctx, format!("View &#8220;{title}&#8221;").as_bytes())?
            ),
        ));
    }
    if table.post_type == "wp_block" {
        actions.push((
            "export".into(),
            format!(
                "<button type=\"button\" class=\"wp-list-reusable-blocks__export button-link\" data-id=\"{id}\" aria-label=\"{}\">Export as JSON</button>",
                esc_attr(ctx, format!("Export &#8220;{title}&#8221; as JSON").as_bytes())?
            ),
        ));
    }
    let row_actions_hook = if table.hierarchical {
        "page_row_actions"
    } else {
        "post_row_actions"
    };
    if ctx.hooks().has(row_actions_hook, None, None).to_bool() {
        let mut arr = PhpArray::new();
        for (class, link) in &actions {
            arr.insert(
                Key::from_bytes(class.as_bytes().to_vec()),
                Value::String(link.as_bytes().to_vec()),
            );
        }
        if let Value::Array(filtered) =
            wprs_hooks::apply_filters(ctx, row_actions_hook, Value::Array(arr), &[Value::Int(id)])
        {
            actions.clear();
            for (k, v) in filtered.iter() {
                let class = match k {
                    Key::String(s) => esc_attr(ctx, s)?,
                    Key::Int(n) => n.to_string(),
                };
                let link = lossy(&v.to_string_bytes());
                actions.push((class, link));
            }
        }
    }
    // row_actions().
    if !actions.is_empty() {
        out.push_str("<div class=\"row-actions\">");
        let n = actions.len();
        for (i, (class, link)) in actions.iter().enumerate() {
            let sep = if i + 1 == n { "" } else { " | " };
            out.push_str(&format!("<span class='{class}'>{link}{sep}</span>"));
        }
        out.push_str("</div><button type=\"button\" class=\"toggle-row\"><span class=\"screen-reader-text\">Show more details</span></button>");
    }
    out.push_str("</th>");
    // Author.
    let author_name = wprs_query::cache::get_user_field(ctx, author, "display_name")
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    if table.post_type == "wp_block" {
        // No author column; the pattern categories column instead.
        out.push_str("<td class='taxonomy-wp_pattern_category column-taxonomy-wp_pattern_category' data-colname=\"Pattern Categories\">");
        if pattern_categories.is_empty() {
            out.push_str("<span aria-hidden=\"true\">&#8212;</span><span class=\"screen-reader-text\">No pattern categories</span>");
        } else {
            let mut links = Vec::new();
            for term in pattern_categories.iter() {
                let url = wprs_formatting::query_arg::add_query_arg(
                    ctx,
                    &[
                        (b"post_type".to_vec(), text(b"wp_block")),
                        (b"taxonomy".to_vec(), text(b"wp_pattern_category")),
                        (b"term".to_vec(), Value::String(field(term, "slug"))),
                    ],
                    b"edit.php",
                )
                .map_err(|e| e.to_string())?;
                let url = esc_url(ctx, &url)?;
                let name = super::terms::display_name(ctx, &field(term, "name"))?;
                let name = esc_html(ctx, &name)?;
                links.push(format!("<a href=\"{url}\">{name}</a>"));
            }
            out.push_str(&links.join(", "));
        }
        out.push_str("</td>");
    } else {
        out.push_str("<td class='author column-author' data-colname=\"Author\">");
        if author_name.is_empty() {
            out.push_str("<span aria-hidden=\"true\">&#8212;</span><span class=\"screen-reader-text\">(no author)</span>");
        } else {
            out.push_str(&format!(
                "<a href=\"edit.php?post_type={post_type}&#038;author={author}\">{}</a>",
                esc_html(ctx, &author_name)?
            ));
        }
        out.push_str("</td>");
    }
    // Taxonomy columns.
    let taxonomy_columns = if table.post_type != "post" {
        Vec::new()
    } else {
        vec![
            (
                "categories",
                "Categories",
                &categories,
                "category_name",
                "Uncategorized",
            ),
            ("tags", "Tags", &tags, "tag", "No tags"),
        ]
    };
    for (class, label, list, var, none) in taxonomy_columns {
        out.push_str(&format!(
            "<td class='{class} column-{class}' data-colname=\"{label}\">"
        ));
        if list.is_empty() {
            out.push_str(&format!("<span aria-hidden=\"true\">&#8212;</span><span class=\"screen-reader-text\">{none}</span>"));
        } else {
            let mut links = Vec::new();
            for term in list.iter() {
                let slug = lossy(&field(term, "slug"));
                // esc_html( sanitize_term_field( 'name', ..., 'display' ) ).
                let name = super::terms::display_name(ctx, &field(term, "name"))?;
                let name = esc_html(ctx, &name)?;
                links.push(format!("<a href=\"edit.php?{var}={slug}\">{name}</a>"));
            }
            out.push_str(&links.join(", "));
        }
        out.push_str("</td>");
    }
    if columns(table).iter().any(|(key, _, _)| *key == "comments") {
        // Comments.
        out.push_str("<td class='comments column-comments' data-colname=\"Comments\">\t\t<div class=\"post-com-count-wrapper\">\n\t\t");
        let approved = int(&field(post, "comment_count"));
        let read_ok = can_edit || (!password_required && can(ctx, "read_post", &[Value::Int(id)])?);
        if read_ok {
            let plural = |n: i64, one: &str, many: &str| {
                if n == 1 {
                    format!("{} {one}", number(n))
                } else {
                    format!("{} {many}", number(n))
                }
            };
            let approved_only = plural(approved, "comment", "comments");
            let approved_phrase = plural(approved, "approved comment", "approved comments");
            let pending_phrase = plural(pending, "pending comment", "pending comments");
            if approved == 0 && pending == 0 {
                out.push_str("<span aria-hidden=\"true\">&#8212;</span><span class=\"screen-reader-text\">No comments</span>");
            } else if approved != 0 {
                let phrase = if pending != 0 {
                    &approved_phrase
                } else {
                    &approved_only
                };
                out.push_str(&format!("<a href=\"{site}/wp-admin/edit-comments.php?p={id}&#038;comment_status=approved\" class=\"post-com-count post-com-count-approved\"><span class=\"comment-count-approved\" aria-hidden=\"true\">{}</span><span class=\"screen-reader-text\">{phrase}</span></a>", number(approved)));
            } else {
                let phrase = if pending != 0 {
                    "No approved comments"
                } else {
                    "No comments"
                };
                out.push_str(&format!("<span class=\"post-com-count post-com-count-no-comments\"><span class=\"comment-count comment-count-no-comments\" aria-hidden=\"true\">{}</span><span class=\"screen-reader-text\">{phrase}</span></span>", number(approved)));
            }
            if pending != 0 {
                out.push_str(&format!("<a href=\"{site}/wp-admin/edit-comments.php?p={id}&#038;comment_status=moderated\" class=\"post-com-count post-com-count-pending\"><span class=\"comment-count-pending\" aria-hidden=\"true\">{}</span><span class=\"screen-reader-text\">{pending_phrase}</span></a>", number(pending)));
            } else {
                let phrase = if approved != 0 {
                    "No pending comments"
                } else {
                    "No comments"
                };
                out.push_str(&format!("<span class=\"post-com-count post-com-count-pending post-com-count-no-pending\"><span class=\"comment-count comment-count-no-pending\" aria-hidden=\"true\">{}</span><span class=\"screen-reader-text\">{phrase}</span></span>", number(pending)));
            }
        }
        out.push_str("\t\t</div>\n\t\t</td>");
    }
    // Date.
    let date_text = field(post, "post_date");
    let (t_time, diff_positive) = if date_text == b"0000-00-00 00:00:00" {
        ("Unpublished".to_string(), false)
    } else {
        let date = date_parts(post)?;
        let time = date.format("%-I:%M %P").to_string();
        (format!("{} at {time}", date.format("%Y/%m/%d")), now > date)
    };
    let status_label = match status.as_str() {
        "publish" => "Published".to_string(),
        "future" if diff_positive => {
            "<strong class=\"error-message\">Missed schedule</strong>".into()
        }
        "future" => "Scheduled".into(),
        _ => "Last Modified".into(),
    };
    out.push_str(&format!("<td class='date column-date' data-colname=\"Date\">{status_label}<br />{t_time}</td>\t\t</tr>\n\t\t"));
    Ok(out)
}

/// One WP_Posts_List_Table::single_row() for `wp_ajax_inline_save`.
pub fn single_row_ajax(ctx: &mut Ctx, post_type: &str, post: &Row, level: i64) -> Result<String> {
    let id = wprs_query::wp_query::post_id(post);
    let p = ctx.table_prefix();
    let pending = ctx
        .query_rows(&format!(
            "SELECT comment_post_ID, COUNT(comment_ID) as num_comments FROM {p}comments WHERE comment_post_ID IN ( '{id}' ) AND comment_approved = '0' AND comment_type NOT IN ('note', 'reaction') GROUP BY comment_post_ID"
        ))
        .map_err(|e| e.to_string())?
        .first()
        .map_or(0, |r| int(&field(r, "num_comments")));
    let local = chrono::DateTime::from_timestamp(ctx.now(), 0).ok_or("timestamp out of range")?;
    let now = wprs_theme::date::site_datetime(ctx, &local.to_rfc3339())
        .map_err(|e| e.to_string())?
        .naive_local();
    let table = ListTable {
        post_type: post_type.to_string(),
        hierarchical: post_type == "page",
        hierarchical_display: false,
        posts: Vec::new(),
        first_post: None,
        has_items: true,
        total_items: 1,
        total_pages: 1,
        pagenum: 1,
        per_page: 20,
        user_posts_count: 0,
        sticky_posts_count: 0,
        sticky: sticky_posts(ctx)?,
        is_trash: false,
        args: Args::default(),
        cat: Value::Null,
        search: Vec::new(),
        selected_author: 0,
        request_author: None,
        excerpt_mode: false,
        redirect: None,
        response: None,
    };
    let mut cap_cache = PostCapCache::new(ctx)?;
    row(
        ctx,
        ctx.current_user,
        &table,
        post,
        level,
        pending,
        now,
        &mut cap_cache,
    )
}

/// edit.php bulk action updated notice (`updated`, `locked`, `deleted`,
/// `trashed`, `untrashed` query arguments, plus `ids` Undo/Edit links).
fn bulk_notice(ctx: &mut Ctx, table: &ListTable, site: &str) -> Result<Option<String>> {
    let args = &table.args;
    let count_arg = |name: &str| args.get(name).map_or(0, |v| int(&v).abs());
    let counts = [
        ("updated", count_arg("updated")),
        ("locked", count_arg("locked")),
        ("deleted", count_arg("deleted")),
        ("trashed", count_arg("trashed")),
        ("untrashed", count_arg("untrashed")),
    ];
    let (singular, plural) = match table.post_type.as_str() {
        "page" => ("page", "pages"),
        "wp_block" => ("pattern", "patterns"),
        _ => ("post", "posts"),
    };
    let mut messages = Vec::new();
    for (kind, count) in counts {
        if count == 0 {
            continue;
        }
        let n = number(count);
        let text = match (kind, count == 1) {
            ("updated", true) => format!("{n} {singular} updated."),
            ("updated", false) => format!("{n} {plural} updated."),
            ("locked", true) => format!("1 {singular} not updated, somebody is editing it."),
            ("locked", false) => format!("{n} {plural} not updated, somebody is editing them."),
            ("deleted", true) => format!("{n} {singular} permanently deleted."),
            ("deleted", false) => format!("{n} {plural} permanently deleted."),
            ("trashed", true) => format!("{n} {singular} moved to the Trash."),
            ("trashed", false) => format!("{n} {plural} moved to the Trash."),
            ("untrashed", true) => format!("{n} {singular} restored from the Trash."),
            ("untrashed", false) => format!("{n} {plural} restored from the Trash."),
            _ => continue,
        };
        messages.push(text);
        if kind == "trashed"
            && let Some(raw_ids) = args.get("ids")
        {
            let ids: String = raw_ids
                .iter()
                .copied()
                .filter(|b| b.is_ascii_digit() || *b == b',')
                .map(char::from)
                .collect();
            let wpnonce = nonce(ctx, "bulk-posts")?;
            let undo = wprs_formatting::query_arg::add_query_arg(
                ctx,
                &[(b"_wpnonce".to_vec(), Value::String(wpnonce.into_bytes()))],
                format!(
                    "edit.php?post_type={}&doaction=undo&action=untrash&ids={ids}",
                    table.post_type
                )
                .as_bytes(),
            )
            .map_err(|e| e.to_string())?;
            messages.push(format!("<a href=\"{}\">Undo</a>", esc_url(ctx, &undo)?));
        }
        if kind == "untrashed"
            && let Some(raw_ids) = args.get("ids")
        {
            let parts: Vec<&[u8]> = raw_ids.split(|b| *b == b',').collect();
            if parts.len() == 1 {
                let id = int(parts[0]);
                if can(ctx, "edit_post", &[Value::Int(id)])? {
                    let p = ctx.table_prefix();
                    let post_type = ctx
                        .query_rows(&format!("SELECT post_type FROM {p}posts WHERE ID = {id}"))
                        .map_err(|e| e.to_string())?
                        .into_iter()
                        .next()
                        .map(|r| field(&r, "post_type"))
                        .unwrap_or_default();
                    let label = match post_type.as_slice() {
                        b"page" => "Edit Page",
                        b"wp_block" => "Edit Pattern",
                        _ => "Edit Post",
                    };
                    require_unhooked(ctx, "get_edit_post_link")?;
                    let edit_url = format!("{site}/wp-admin/post.php?post={id}&action=edit");
                    messages.push(format!(
                        "<a href=\"{}\">{label}</a>",
                        esc_url(ctx, edit_url.as_bytes())?
                    ));
                }
            }
        }
    }
    if messages.is_empty() {
        return Ok(None);
    }
    for hook in ["wp_admin_notice_args", "wp_admin_notice_markup"] {
        require_unhooked(ctx, hook)?;
    }
    Ok(Some(format!(
        "<div id=\"message\" class=\"notice is-dismissible updated\"><p>{}</p></div>",
        messages.join(" ")
    )))
}

/// edit.php between admin-header.php and admin-footer.php.
pub fn render(ctx: &mut Ctx, admin: &mut Admin, table: &ListTable) -> Result<String> {
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let caps = type_caps(&table.post_type);
    let args = &table.args;
    let (name, singular, new_file) = match table.post_type.as_str() {
        "page" => ("Pages", "Page", "post-new.php?post_type=page".to_string()),
        "wp_block" => (
            "Patterns",
            "Pattern",
            "post-new.php?post_type=wp_block".to_string(),
        ),
        "post" => ("Posts", "Post", "post-new.php".to_string()),
        other => ("Posts", "Post", format!("post-new.php?post_type={other}")),
    };
    let mut out = String::with_capacity(32 * 1024);
    out.push_str("<div class=\"wrap\">\n<h1 class=\"wp-heading-inline\">\n");
    out.push_str(name);
    out.push_str("</h1>\n\n");
    if can(ctx, caps.create_posts, &[])? {
        out.push_str(&format!(
            " <a href=\"{site}/wp-admin/{new_file}\" class=\"page-title-action\">Add {singular}</a>"
        ));
    }
    if args.get("s").is_some_and(|s| !s.is_empty()) {
        require_unhooked(ctx, "get_search_query")?;
        out.push_str(&format!(
            "<span class=\"subtitle\">Search results for: <strong>{}</strong></span>",
            esc_attr(ctx, &table.search)?
        ));
    }
    out.push_str("\n<hr class=\"wp-header-end\">\n\n");
    if let Some(notice) = bulk_notice(ctx, table, &site)? {
        out.push_str(&notice);
    }
    // $_SERVER['REQUEST_URI'] = remove_query_arg( array( 'locked', 'skipped',
    // 'updated', 'deleted', 'trashed', 'untrashed' ), $_SERVER['REQUEST_URI'] );
    if ctx.request_uri.contains(&b'?') {
        let removals: Vec<(Vec<u8>, Value)> = [
            "locked",
            "skipped",
            "updated",
            "deleted",
            "trashed",
            "untrashed",
        ]
        .iter()
        .map(|n| (n.as_bytes().to_vec(), Value::Bool(false)))
        .collect();
        let uri = ctx.request_uri.clone();
        ctx.request_uri = wprs_formatting::query_arg::add_query_arg(ctx, &removals, &uri)
            .map_err(|e| e.to_string())?;
    }
    out.push('\n');
    out.push_str(&views(ctx, admin, table)?);
    out.push_str("\n<form id=\"posts-filter\" method=\"get\">\n\n");
    // search_box(): shown with items or a search.
    if !args.empty("s") || table.has_items {
        for field in ["orderby", "order"] {
            if let Some(value) = args.non_empty(field) {
                out.push_str(&format!(
                    "<input type=\"hidden\" name=\"{field}\" value=\"{}\" />",
                    esc_attr(ctx, &value)?
                ));
            }
        }
        let value = match args.get("s") {
            Some(s) => esc_attr(ctx, &s)?,
            None => String::new(),
        };
        out.push_str(&("<p class=\"search-box\">\n\t<label class=\"screen-reader-text\" for=\"post-search-input\">Search {name}:</label>\n\t<input type=\"search\" id=\"post-search-input\" name=\"s\" value=\"{value}\" />\n\t\t<input type=\"submit\" id=\"search-submit\" class=\"button button-compact\" value=\"Search {name}\"  /></p>\n\t\t".replace("{name}", name).replace("{value}", &value)));
    }
    let status_value = match args.non_empty("post_status") {
        Some(status) => esc_attr(ctx, &status)?,
        None => "all".into(),
    };
    out.push_str(&format!("\n<input type=\"hidden\" name=\"post_status\" class=\"post_status_page\" value=\"{status_value}\" />\n<input type=\"hidden\" name=\"post_type\" class=\"post_type_page\" value=\"{}\" />\n\n", table.post_type));
    // $_REQUEST['author'] is the request's own; the constructor sets only $_GET.
    if let Some(author) = table.request_author.as_ref() {
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"author\" value=\"{}\" />\n",
            esc_attr(ctx, author)?
        ));
    }
    out.push('\n');
    if !args.empty("show_sticky") {
        out.push_str("<input type=\"hidden\" name=\"show_sticky\" value=\"1\" />\n");
    }
    out.push('\n');
    out.push_str(&tablenav(ctx, admin, table, "top")?);
    let noun = if table.hierarchical { "pages" } else { "posts" };
    out.push_str(&lossy(
        &admin
            .screen
            .render_screen_reader_content("heading_list", "h2"),
    ));
    let view_mode = if table.excerpt_mode {
        "table-view-excerpt"
    } else {
        "table-view-list"
    };
    out.push_str(&format!("<table class=\"wp-list-table widefat fixed striped {view_mode} {noun}\">\n\t\t{}\t<thead>\n\t<tr>\n\t\t", table_description(table)));
    out.push_str(&column_headers(ctx, table, 1)?);
    out.push_str("\t</tr>\n\t</thead>\n\n\t<tbody id=\"the-list\"\n\t\t\t\t>\n\t\t");
    if table.has_items {
        // get_pending_comments_num() runs only for the flat display.
        let pending_rows = if table.hierarchical_display {
            Vec::new()
        } else {
            let ids: Vec<String> = table
                .posts
                .iter()
                .map(|(p, _)| wprs_query::wp_query::post_id(p).to_string())
                .collect();
            let p = ctx.table_prefix();
            ctx.query_rows(&format!("SELECT comment_post_ID, COUNT(comment_ID) as num_comments FROM {p}comments WHERE comment_post_ID IN ( '{}' ) AND comment_approved = '0' AND comment_type NOT IN ('note', 'reaction') GROUP BY comment_post_ID", ids.join("','")))
                .map_err(|e| e.to_string())?
        };
        let local =
            chrono::DateTime::from_timestamp(ctx.now(), 0).ok_or("timestamp out of range")?;
        let now = wprs_theme::date::site_datetime(ctx, &local.to_rfc3339())
            .map_err(|e| e.to_string())?
            .naive_local();
        if !table.posts.is_empty() {
            let batch: Vec<Row> = table.posts.iter().map(|(p, _)| p.clone()).collect();
            wprs_query::cache::update_post_author_caches(ctx, &batch).map_err(|e| e.to_string())?;
            if table.post_type == "post" {
                wprs_feeds::terms::prime_post_terms(ctx, &batch).map_err(|e| e.to_string())?;
            }
        }
        let mut cap_cache = PostCapCache::new(ctx)?;
        for (post, level) in table.posts.clone() {
            let id = wprs_query::wp_query::post_id(&post);
            let pending = pending_rows
                .iter()
                .find(|r| int(&field(r, "comment_post_ID")) == id)
                .map_or(0, |r| int(&field(r, "num_comments")));
            if table.hierarchical_display {
                out.push('\t');
            }
            out.push_str(&row(
                ctx,
                admin.user_id,
                table,
                &post,
                level,
                pending,
                now,
                &mut cap_cache,
            )?);
        }
    } else {
        let colspan = columns(table).len();
        let message = match (table.is_trash, table.post_type.as_str()) {
            (true, "page") => "No pages found in Trash.",
            (true, "wp_block") => "No patterns found in Trash.",
            (true, _) => "No posts found in Trash.",
            (false, "page") => "No pages found.",
            (false, "wp_block") => "No patterns found.",
            (false, _) => "No posts found.",
        };
        out.push_str(&format!("<tr class=\"no-items\"><td class=\"colspanchange\" colspan=\"{colspan}\">{message}</td></tr>"));
    }
    out.push_str("\t\t\t</tbody>\n\n\t<tfoot>\n\t<tr>\n\t\t");
    out.push_str(&column_headers(ctx, table, 2)?);
    out.push_str("\t</tr>\n\t</tfoot>\n\n</table>\n\t\t");
    if table.has_items {
        out.push('\t');
        out.push_str(&tablenav(ctx, admin, table, "bottom")?);
    }
    out.push_str("\n</form>\n\n");
    if table.has_items
        && wprs_hooks::apply_filters(
            ctx,
            "quick_edit_enabled_for_post_type",
            Value::Bool(true),
            &[text(table.post_type.as_bytes())],
        )
        .to_bool()
    {
        out.push_str(&inline_edit(ctx, admin, table)?);
    }
    out.push_str("\n<div id=\"ajax-response\"></div>\n<div class=\"clear\"></div>\n</div>\n\n");
    Ok(out)
}

/// wp_dropdown_users() for the inline edit author selects: builds the
/// `(quick_edit, bulk_edit)` pair with a single users query.
fn authors_dropdown_pair(ctx: &mut Ctx, cap: &str, selected: i64) -> Result<(String, String)> {
    let p = ctx.table_prefix();
    let users = ctx
        .query_rows(&format!(
            "SELECT ID, user_login, display_name FROM {p}users ORDER BY display_name ASC"
        ))
        .map_err(|e| e.to_string())?;
    // Prime the request-local user and metadata caches before per-user
    // capability checks. user_can still applies the capability hooks.
    let user_ids: Vec<_> = users.iter().map(|user| int(&field(user, "ID"))).collect();
    wprs_query::cache::cache_users(ctx, &user_ids).map_err(|e| e.to_string())?;
    let mut options = String::new();
    for (user, id) in users.into_iter().zip(user_ids) {
        if !wprs_auth::capabilities::user_can(ctx, id, cap.as_bytes(), &[])
            .map_err(|e| e.to_string())?
        {
            continue;
        }
        let name = esc_html(ctx, &field(&user, "display_name"))?;
        let login = esc_html(ctx, &field(&user, "user_login"))?;
        // selected( $user->ID, $selected ): string comparison.
        let sel = if id == selected {
            " selected='selected'"
        } else {
            ""
        };
        options.push_str(&format!(
            "\t<option value='{id}'{sel}>{name} ({login})</option>\n"
        ));
    }
    let prefix = "<label class=\"inline-edit-author\"><span class=\"title\">Author</span><select name='post_author' class='authors'>\n";
    let quick = format!("{prefix}{options}</select></label>");
    let bulk = format!(
        "{prefix}\t<option value='-1'>&mdash; No Change &mdash;</option>\n{options}</select></label>"
    );
    Ok((quick, bulk))
}

/// wp_dropdown_pages() for the quick and bulk edit parent selects:
/// published pages by menu order and title, sharing one `get_pages()` query.
fn format_parent_dropdown(id: &str, bulk: bool, page_opts: &str) -> String {
    let mut out = format!("<select name='post_parent' id='{id}'>\n");
    if bulk {
        out.push_str("\t<option value=\"-1\">&mdash; No Change &mdash;</option>\n");
    }
    out.push_str("\t<option value=\"0\">Main Page (no parent)</option>\n");
    out.push_str(page_opts);
    out.push_str("</select>\n");
    out
}

/// get_pages() of the published pages in hierarchical order, through
/// Walker_PageDropdown: the `<option>` lines of wp_dropdown_pages().
pub fn page_options(ctx: &mut Ctx, order_by: &str, selected: i64) -> Result<String> {
    page_options_with_status(ctx, order_by, selected, &["publish"])
}

/// page_options() for get_pages( array( 'post_status' => $statuses ) ).
pub fn page_options_with_status(
    ctx: &mut Ctx,
    order_by: &str,
    selected: i64,
    statuses: &[&str],
) -> Result<String> {
    require_unhooked(ctx, "wp_dropdown_pages")?;
    require_unhooked(ctx, "get_pages")?;
    require_unhooked(ctx, "list_pages")?;
    let p = ctx.table_prefix();
    let status = statuses
        .iter()
        .map(|s| format!("post_status = '{s}'"))
        .collect::<Vec<_>>()
        .join(" OR ");
    let pages = ctx
        .query_rows(&format!("SELECT ID, post_title, post_parent FROM {p}posts WHERE (post_type = 'page' AND ({status})) ORDER BY {order_by}"))
        .map_err(|e| e.to_string())?;
    // get_page_children( 0, $pages ) then Walker_PageDropdown: depth first
    // from the top level, children in query order; orphans are dropped.
    let mut ordered: Vec<(usize, i64)> = Vec::new();
    let mut stack: Vec<(i64, i64)> = vec![(0, -1)];
    let mut visited = std::collections::HashSet::new();
    while let Some((parent, depth)) = stack.pop() {
        if depth >= 0 {
            let at = pages
                .iter()
                .position(|p| int(&field(p, "ID")) == parent)
                .ok_or("dropdown page vanished")?;
            ordered.push((at, depth));
        }
        if !visited.insert(parent) {
            continue;
        }
        let children: Vec<i64> = pages
            .iter()
            .filter(|p| int(&field(p, "post_parent")) == parent)
            .map(|p| int(&field(p, "ID")))
            .collect();
        for child in children.into_iter().rev() {
            stack.push((child, depth + 1));
        }
    }
    let mut out = String::new();
    for (at, depth) in ordered {
        let page = &pages[at];
        let id = int(&field(page, "ID"));
        let title = field(page, "post_title");
        let title = if title.is_empty() {
            format!("#{id} (no title)").into_bytes()
        } else {
            title
        };
        let title = esc_html(ctx, &title)?;
        let pad = "&nbsp;".repeat(usize::try_from(depth * 3).unwrap_or(0));
        let sel = if id == selected {
            " selected=\"selected\""
        } else {
            ""
        };
        out.push_str(&format!(
            "\t<option class=\"level-{depth}\" value=\"{id}\"{sel}>{pad}{title}</option>\n"
        ));
    }
    Ok(out)
}

/// Whether the compiled-in classic theme declares Template Name headers
/// (WP_Theme::get_post_templates() scans its PHP files for them); the
/// ported classic themes declare none and do not support block templates.
pub fn classic_has_page_templates(ctx: &mut Ctx) -> Result<bool> {
    let _ = wprs_theme::classic::active(ctx).map_err(|e| e.to_string())?;
    Ok(false)
}

/// page_template_dropdown(): the active block theme's page custom templates
/// from theme.json, sorted by name.
fn page_templates(ctx: &mut Ctx) -> Result<String> {
    require_unhooked(ctx, "theme_page_templates")?;
    require_unhooked(ctx, "theme_templates")?;
    // A compiled-in classic theme: WP_Theme::get_post_templates() scans its
    // PHP files for Template Name headers; the ported classic themes declare
    // none (and do not support block templates).
    if wprs_theme::classic::loaded(ctx).is_some() {
        classic_has_page_templates(ctx)?;
        return Ok(String::new());
    }
    let stylesheet = lossy(&option_bytes(ctx, "stylesheet")?);
    let template = lossy(&option_bytes(ctx, "template")?);
    let Some(root) = crate::login::INSTALL_ROOT.get() else {
        return Ok(String::new());
    };
    let read_theme_json = |slug: &str| -> Option<serde_json::Value> {
        if slug.is_empty() || slug.contains(['/', '.', '\\']) {
            return None;
        }
        let bytes = std::fs::read(super::theme_dir(root, slug).join("theme.json")).ok()?;
        serde_json::from_slice(&bytes).ok()
    };
    let Some(json) = read_theme_json(&stylesheet).or_else(|| read_theme_json(&template)) else {
        return Ok(String::new());
    };
    let mut templates: Vec<(String, String)> = Vec::new();
    for item in json["customTemplates"].as_array().into_iter().flatten() {
        let types = item["postTypes"].as_array();
        let for_page = types.is_none_or(|t| t.iter().any(|v| v == "page"));
        if !for_page {
            continue;
        }
        let Some(name) = item["name"].as_str() else {
            continue;
        };
        let title = item["title"].as_str().unwrap_or(name);
        templates.push((title.to_string(), name.to_string()));
    }
    templates.sort();
    let mut out = String::new();
    for (title, name) in templates {
        let name = esc_attr(ctx, name.as_bytes())?;
        let title = esc_html(ctx, title.as_bytes())?;
        out.push_str(&format!("\n\t<option value='{name}' >{title}</option>"));
    }
    Ok(out)
}

/// WP_Posts_List_Table::inline_edit() for posts.
fn inline_edit(ctx: &mut Ctx, admin: &mut Admin, table: &ListTable) -> Result<String> {
    let caps = type_caps(&table.post_type);
    let can_publish = can(ctx, caps.publish_posts, &[])?;
    let edit_others = can(ctx, caps.edit_others_posts, &[])?;
    let first = table
        .first_post
        .as_ref()
        .ok_or("inline edit without posts")?;
    // touch_time( 1, 1, 0, 1 ): a draft or pending post without a GMT date
    // (a floating date) shows the current site time.
    let floating = matches!(
        field(first, "post_status").as_slice(),
        b"draft" | b"pending"
    ) && matches!(
        field(first, "post_date_gmt").as_slice(),
        b"" | b"0" | b"0000-00-00 00:00:00"
    );
    let date = if floating {
        let now = wprs_theme::date::current_time_mysql(ctx, false).map_err(|e| e.to_string())?;
        chrono::NaiveDateTime::parse_from_str(&now, "%Y-%m-%d %H:%M:%S")
            .map_err(|_| format!("unparseable current time {now}"))?
    } else {
        date_parts(first)?
    };
    let month: u32 = date.format("%m").to_string().parse().unwrap_or(1);
    let mut months = String::new();
    for (i, name) in [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .enumerate()
    {
        let n = i + 1;
        let sel = if u32::try_from(n).ok() == Some(month) {
            " selected='selected'"
        } else {
            ""
        };
        months.push_str(&format!(
            "\t\t\t<option value=\"{n:02}\" data-text=\"{name}\" {sel}>{n:02}-{name}</option>\n"
        ));
    }
    let touch = format!(
        "<div class=\"timestamp-wrap\"><label><span class=\"screen-reader-text\">Month</span><select class=\"form-required\" name=\"mm\">\n{months}</select></label> <label><span class=\"screen-reader-text\">Day</span><input type=\"text\" name=\"jj\" value=\"{}\" size=\"2\" maxlength=\"2\" autocomplete=\"off\" class=\"form-required\" inputmode=\"numeric\" /></label>, <label><span class=\"screen-reader-text\">Year</span><input type=\"text\" name=\"aa\" value=\"{}\" size=\"4\" maxlength=\"4\" autocomplete=\"off\" class=\"form-required\" inputmode=\"numeric\" /></label> at <label><span class=\"screen-reader-text\">Hour</span><input type=\"text\" name=\"hh\" value=\"{}\" size=\"2\" maxlength=\"2\" autocomplete=\"off\" class=\"form-required\" inputmode=\"numeric\" /></label>:<label><span class=\"screen-reader-text\">Minute</span><input type=\"text\" name=\"mn\" value=\"{}\" size=\"2\" maxlength=\"2\" autocomplete=\"off\" class=\"form-required\" inputmode=\"numeric\" /></label></div><input type=\"hidden\" id=\"ss\" name=\"ss\" value=\"{}\" />",
        date.format("%d"),
        date.format("%Y"),
        date.format("%H"),
        date.format("%M"),
        date.format("%S")
    );
    // The category checklist with popular categories marked.
    if table.post_type == "wp_block" {
        // No author, slug, comments, parent or sticky fields; the pattern
        // categories textarea (assign_terms: edit_posts).
        let inline_nonce = nonce(ctx, "inlineeditnonce")?;
        let mut out = include_str!("templates/inline_edit_block.html")
            .replace("{touch_time}", &touch)
            .replace("{colspan}", &columns(table).len().to_string())
            .replace("{nonce}", &inline_nonce);
        if !can(ctx, "edit_posts", &[])? {
            let marker = "<div class=\"inline-edit-tags-wrap\">";
            while let Some(start) = out.find(marker) {
                let Some(end) = out[start..]
                    .find("</div>")
                    .map(|e| start + e + "</div>".len())
                else {
                    break;
                };
                out.replace_range(start..end, "");
            }
        }
        return template_conditions(out, &[("PUBLISH", can_publish)]);
    }
    let p = ctx.table_prefix();
    let cats = ctx
        .query_rows(&format!("SELECT t.term_id, t.name, tt.parent, tt.count FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('category') ORDER BY t.name ASC"))
        .map_err(|e| e.to_string())?;
    // wp_popular_terms_checklist( 'category', 0, 10, false ): get_terms()
    // ordered by count, ten at most, empty terms hidden.
    let popular: Vec<(i64, i64)> = ctx
        .query_column(&format!("SELECT t.term_id FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('category') AND tt.count > 0 ORDER BY tt.count DESC LIMIT 10"))
        .map_err(|e| e.to_string())?
        .iter()
        .map(|id| (0, int(id)))
        .collect();
    // Walker_Category_Checklist over the hierarchy (Walker::walk, depth 0):
    // children nest in <ul class='children'>, orphans follow at the top.
    let popular_ids: Vec<i64> = popular.iter().map(|(_, id)| *id).collect();
    let mut checklist = String::new();
    let parent_of = |row: &Row| int(&field(row, "parent"));
    // Keep query order within each parent, including the top-level terms.
    let mut children_by_parent = HashMap::<i64, Vec<usize>>::new();
    for (index, cat) in cats.iter().enumerate() {
        children_by_parent
            .entry(parent_of(cat))
            .or_default()
            .push(index);
    }
    let root = if children_by_parent.contains_key(&0) {
        0
    } else {
        cats.first().map_or(0, parent_of)
    };
    let mut used = vec![false; cats.len()];
    #[allow(clippy::too_many_arguments)]
    fn checklist_el(
        ctx: &mut Ctx,
        cats: &[Row],
        used: &mut [bool],
        index: usize,
        popular: &[i64],
        depth: usize,
        children_by_parent: Option<&HashMap<i64, Vec<usize>>>,
        out: &mut String,
    ) -> Result<()> {
        used[index] = true;
        let cat = &cats[index];
        let id = int(&field(cat, "term_id"));
        let class = if popular.contains(&id) {
            " class=\"popular-category\""
        } else {
            ""
        };
        let name = esc_html(ctx, &field(cat, "name"))?;
        out.push_str(&format!("\n<li id='in-category-{id}-1'{class}><label class=\"selectit\"><input value=\"{id}\" type=\"checkbox\" name=\"post_category[]\" id=\"in-category-{id}-2\" /> {name}</label>"));
        if let Some(child_index) = children_by_parent
            && let Some(children) = child_index.get(&id)
            && children.iter().any(|&child| !used[child])
        {
            out.push_str(&format!("{}<ul class='children'>\n", "\t".repeat(depth)));
            for &child in children {
                if !used[child] {
                    checklist_el(
                        ctx,
                        cats,
                        used,
                        child,
                        popular,
                        depth + 1,
                        children_by_parent,
                        out,
                    )?;
                }
            }
            out.push_str(&format!("{}</ul>\n", "\t".repeat(depth)));
        }
        out.push_str("</li>\n");
        Ok(())
    }
    for &i in children_by_parent.get(&root).into_iter().flatten() {
        if !used[i] {
            checklist_el(
                ctx,
                &cats,
                &mut used,
                i,
                &popular_ids,
                0,
                Some(&children_by_parent),
                &mut checklist,
            )?;
        }
    }
    for i in 0..cats.len() {
        if !used[i] {
            checklist_el(
                ctx,
                &cats,
                &mut used,
                i,
                &popular_ids,
                0,
                None,
                &mut checklist,
            )?;
        }
    }
    let can_assign = can(ctx, "assign_categories", &[])?;
    if !can_assign {
        checklist.clear();
    }
    let (quick_author, bulk_author) = if edit_others {
        authors_dropdown_pair(ctx, caps.edit_posts, table.selected_author)?
    } else {
        (String::new(), String::new())
    };
    if table.hierarchical {
        let inline_nonce = nonce(ctx, "inlineeditnonce")?;
        // 0 < count( get_page_templates( null, 'page' ) ): the Template fields.
        let templates = page_templates(ctx)?;
        let classic_without_templates =
            templates.is_empty() && wprs_theme::classic::loaded(ctx).is_some();
        let mut out = include_str!("templates/inline_edit_page.html")
            .replace("{touch_time}", &touch)
            .replace("{quick_author}", &quick_author)
            .replace("{bulk_author}", &bulk_author)
            .replace("{templates}", &templates)
            .replace("{colspan}", &columns(table).len().to_string())
            .replace("{nonce}", &inline_nonce);
        require_unhooked(ctx, "quick_edit_dropdown_pages_args")?;
        let page_opts = page_options(ctx, "menu_order,post_title ASC", 0)?;
        for (id, bulk) in [("post_parent", false), ("bulk_edit_post_parent", true)] {
            let dropdown = format_parent_dropdown(id, bulk, &page_opts);
            out = out.replace(&format!("{{parent:{id}}}"), &dropdown);
        }
        if !can_publish {
            for option_html in [
                "<option value=\"publish\">Published</option>",
                "<option value=\"future\">Scheduled</option>",
                "<option value=\"private\">Private</option>",
            ] {
                out = out.replace(option_html, "");
            }
        }
        if classic_without_templates {
            let label = "\t\t\t\t\t<label>\n\t\t\t\t\t\t<span class=\"title\">Template</span>";
            while let Some(start) = out.find(label) {
                let Some(end) = out[start..]
                    .find("</label>\n")
                    .map(|e| start + e + "</label>\n".len())
                else {
                    break;
                };
                out.replace_range(start..end, "");
            }
        }
        return Ok(out);
    }
    let inline_nonce = nonce(ctx, "inlineeditnonce")?;
    let template = include_str!("templates/inline_edit_post.html");
    let out = template
        .replace("{touch_time}", &touch)
        .replace("{quick_author}", &quick_author)
        .replace("{bulk_author}", &bulk_author)
        .replace("{category_checklist}", &checklist)
        .replace("{colspan}", &columns(table).len().to_string())
        .replace("{nonce}", &inline_nonce);
    // Sections that depend on the publish capability.
    let out = template_conditions(
        out,
        &[
            ("PUBLISH", can_publish),
            ("STICKY", can_publish && edit_others),
        ],
    )?;
    let _ = admin;
    classic_post_formats(ctx, out)
}

/// A classic theme's post formats in the inline editor: get_theme_support(
/// 'post-formats' )[0] in the theme's order (the template lists the bundled
/// block theme's).
fn classic_post_formats(ctx: &mut Ctx, out: String) -> Result<String> {
    if wprs_theme::classic::loaded(ctx).is_none() {
        return Ok(out);
    }
    let start_marker = "<option value=\"0\">Standard</option>";
    let Some(start) = out.find(start_marker) else {
        return Ok(out);
    };
    let start = start + start_marker.len();
    let Some(end) = out[start..].find("</select>").map(|e| start + e) else {
        return Ok(out);
    };
    let support = wprs_theme::classic::supports::get_theme_support(ctx, "post-formats", &[]);
    let mut formats = Vec::new();
    if let Value::Array(support) = support
        && let Some(Value::Array(list)) = support.get(&wprs_php::Key::Int(0))
    {
        for (_, format) in list.iter() {
            let Value::String(format) = format else {
                continue;
            };
            let label = match format.as_slice() {
                b"aside" => "Aside",
                b"chat" => "Chat",
                b"gallery" => "Gallery",
                b"link" => "Link",
                b"image" => "Image",
                b"quote" => "Quote",
                b"status" => "Status",
                b"video" => "Video",
                b"audio" => "Audio",
                _ => continue,
            };
            formats.push(format!(
                "\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t<option value=\"{}\">{label}</option>",
                String::from_utf8_lossy(format)
            ));
        }
    }
    let mut out = out;
    out.replace_range(
        start..end,
        &format!(
            "{}\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t",
            formats.concat()
        ),
    );
    Ok(out)
}

/// Keeps or drops each `{if MARKER}…{/if MARKER}` block of a template.
fn template_conditions(mut out: String, markers: &[(&str, bool)]) -> Result<String> {
    for &(marker, keep) in markers {
        let open = format!("{{if {marker}}}");
        let close = format!("{{/if {marker}}}");
        while let Some(start) = out.find(&open) {
            let end = out[start..]
                .find(&close)
                .ok_or("unterminated template condition")?
                + start;
            if keep {
                out.replace_range(end..end + close.len(), "");
                out.replace_range(start..start + open.len(), "");
            } else {
                out.replace_range(start..end + close.len(), "");
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_parse_accepts_extra_arrays_quotes_and_custom_post_types() {
        let args = Args::parse(
            "post_type=book&s=%22hello+world%22+a%5Cb&paged=abc&cat=xyz&m=bad&author=nope&orderby=title%27&order=bogus&action=-1&action2=-1&post[]=1&post[]=2&utm_campaign=spring",
        )
        .expect("parse edit.php args");
        assert_eq!(typenow(&args).expect("typenow"), "book");
        assert_eq!(
            args.get("s").as_deref(),
            Some(b"\"hello world\" a\\b".as_slice())
        );
        assert_eq!(args.get_list("post"), vec![b"1".to_vec(), b"2".to_vec()]);
        assert_eq!(sanitize_orderby(b"title'"), None);
        assert_eq!(
            sanitize_orderby(b"menu_order title"),
            Some(b"menu_order title".to_vec())
        );
        assert_eq!(sanitize_order(b"bogus"), None);
        assert_eq!(sanitize_order(b"asc"), Some(b"ASC".to_vec()));
    }

    #[test]
    fn esc_textarea_handles_invalid_utf8_and_quotes() {
        let escaped = esc_textarea(b"a < \"b\" & 'c' \xff").expect("esc_textarea");
        assert_eq!(
            String::from_utf8(escaped).expect("utf8"),
            "a &lt; &quot;b&quot; &amp; &#039;c&#039; \u{fffd}"
        );
    }

    #[cfg(feature = "sqlite")]
    mod sqlite_tests {
        use super::*;

        struct TestSite {
            db: std::sync::Arc<wprs_db::Database>,
            secrets: std::sync::Arc<wprs_auth::cookie::Secrets>,
            path: std::path::PathBuf,
        }

        impl TestSite {
            fn new(tag: &str) -> Self {
                static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "wprs-edit-test-{tag}-{}-{n}.sqlite",
                    std::process::id()
                ));
                let _ = std::fs::remove_file(&path);
                let cfg = wprs_db::DatabaseConfig {
                    driver: Some(wprs_db::DatabaseDriver::Sqlite),
                    url: None,
                    path: Some(path.to_string_lossy().into_owned()),
                    ssl_mode: None,
                    host: "localhost".into(),
                    port: 3306,
                    socket: None,
                    name: String::new(),
                    user: String::new(),
                    password: String::new(),
                    charset: "utf8mb4".into(),
                    collate: String::new(),
                    prefix: "wp_".into(),
                    pool_max: 16,
                    timeout_seconds: 10,
                };
                crate::install::install_site(
                    &cfg,
                    std::sync::Arc::new(wprs_mail::MailConfig::default()),
                    &wprs_admin::upgrade::Install {
                        title: b"Test Site",
                        user_name: b"admin",
                        user_email: b"admin@example.test",
                        public: true,
                        password: b"TestPass123!",
                        url: "http://example.test",
                        is_ssl: false,
                        force_ssl_admin: false,
                        language: b"",
                    },
                )
                .expect("install_site");
                let db = std::sync::Arc::new(wprs_db::Database::connect(&cfg).expect("connect"));
                let secrets = std::sync::Arc::new(wprs_auth::cookie::Secrets::new(|name| {
                    Some(format!("test-secret-{name}-0123456789abcdef").into_bytes())
                }));
                Self { db, secrets, path }
            }

            fn ctx(&self, method: &str, uri: &str) -> Ctx {
                let conn = self.db.connection().expect("conn");
                let mut ctx = Ctx::new(method, std::sync::Arc::clone(&self.db), conn);
                ctx.secrets = std::sync::Arc::clone(&self.secrets);
                ctx.request_host = b"example.test".to_vec();
                ctx.request_uri = uri.as_bytes().to_vec();
                ctx
            }

            fn auth_cookies_for(&self, login: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
                use wprs_auth::cookie::SessionStore as _;
                let mut ctx = self.ctx("GET", "/wp-admin/edit.php");
                let user = ctx.user_by_login(login).expect("lookup").expect("user");
                let token = b"test-session-token-0123456789abcdef";
                let verifier = wprs_auth::cookie::sha256_hex(token);
                let expiration = ctx.now() + 86_400;
                let mut session = PhpArray::new();
                session.insert(
                    Key::from_bytes(b"expiration".to_vec()),
                    Value::Int(expiration),
                );
                let mut sessions = PhpArray::new();
                sessions.insert(
                    Key::from_bytes(verifier.into_bytes()),
                    Value::Array(session),
                );
                let encoded =
                    wprs_php::storage::encode_stored(&Value::Array(sessions)).expect("encode");
                let esc = lossy(&wprs_db::esc_sql(&encoded));
                let uid = user.id;
                ctx.query_rows(&format!(
                "INSERT INTO wp_usermeta (user_id, meta_key, meta_value) VALUES ({uid}, 'session_tokens', '{esc}')"
            ))
            .expect("insert session_tokens");
                let names = wprs_auth::cookie::CookieNames::new(b"http://example.test");
                let auth = wprs_auth::cookie::wp_generate_auth_cookie(
                    &mut ctx, &user, expiration, "auth", token,
                )
                .expect("auth cookie");
                let logged_in = wprs_auth::cookie::wp_generate_auth_cookie(
                    &mut ctx,
                    &user,
                    expiration,
                    "logged_in",
                    token,
                )
                .expect("logged_in cookie");
                vec![
                    (names.auth.into_bytes(), auth),
                    (names.logged_in.into_bytes(), logged_in),
                ]
            }

            fn create_subscriber(&self) -> u64 {
                let mut ctx = self.ctx("GET", "/");
                ctx.query_rows(
                "INSERT INTO wp_users (user_login, user_pass, user_nicename, user_email, user_registered, user_status, display_name) VALUES ('subuser', 'x', 'subuser', 'sub@example.test', '2026-01-01 00:00:00', 0, 'Sub User')",
            )
            .expect("insert subscriber");
                let uid = int(ctx
                    .query_column("SELECT ID FROM wp_users WHERE user_login = 'subuser'")
                    .expect("sub id")
                    .first()
                    .expect("row")) as u64;
                let mut caps = PhpArray::new();
                caps.insert(Key::from_bytes(b"subscriber".to_vec()), Value::Bool(true));
                let encoded = wprs_php::storage::encode_stored(&Value::Array(caps)).expect("caps");
                let esc = lossy(&wprs_db::esc_sql(&encoded));
                ctx.query_rows(&format!(
                "INSERT INTO wp_usermeta (user_id, meta_key, meta_value) VALUES ({uid}, 'wp_capabilities', '{esc}')"
            ))
            .expect("insert subscriber caps");
                uid
            }

            fn insert_post(&self, title: &str, status: &str) -> i64 {
                let mut ctx = self.ctx("GET", "/");
                let esc_title = lossy(&wprs_db::esc_sql(title.as_bytes()));
                let esc_status = lossy(&wprs_db::esc_sql(status.as_bytes()));
                ctx.query_rows(&format!(
                "INSERT INTO wp_posts (post_author, post_date, post_date_gmt, post_content, post_title, post_excerpt, post_status, comment_status, ping_status, post_password, post_name, to_ping, pinged, post_modified, post_modified_gmt, post_content_filtered, post_parent, guid, menu_order, post_type, post_mime_type, comment_count) VALUES (1, '2026-01-02 00:00:00', '2026-01-02 00:00:00', 'body', '{esc_title}', '', '{esc_status}', 'open', 'open', '', 'slug-item', '', '', '2026-01-02 00:00:00', '2026-01-02 00:00:00', '', 0, 'http://example.test/?p=99', 0, 'post', '', 0)"
            ))
            .expect("insert post");
                int(ctx
                    .query_column("SELECT MAX(ID) FROM wp_posts")
                    .expect("max id")
                    .first()
                    .expect("row"))
            }
        }

        impl Drop for TestSite {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.path);
                let _ = std::fs::remove_file(format!("{}-wal", self.path.display()));
                let _ = std::fs::remove_file(format!("{}-shm", self.path.display()));
            }
        }

        #[test]
        fn edit_php_runs_request_and_admin_screen_callbacks() {
            let site = TestSite::new("request-callbacks");
            let _extra_id = site.insert_post("Filtered Needle Title", "publish");
            let cookies = site.auth_cookies_for(b"admin");

            let mut ctx = site.ctx("GET", "/wp-admin/edit.php");
            ctx.cookies = cookies.clone();
            let load_fired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let load_flag = std::sync::Arc::clone(&load_fired);
            ctx.hooks().add(
                "load-edit.php",
                "test_load_edit",
                10,
                wprs_hooks::Callback {
                    accepted_args: 0,
                    function: std::sync::Arc::new(move |_: &mut Ctx, _| {
                        load_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        Value::Null
                    }),
                },
            );
            ctx.hooks().add(
                "request",
                "test_request_filter",
                10,
                wprs_hooks::Callback {
                    accepted_args: 1,
                    function: std::sync::Arc::new(|_: &mut Ctx, args: &[Value]| {
                        let mut vars = match args.first().cloned() {
                            Some(Value::Array(arr)) => arr,
                            _ => PhpArray::new(),
                        };
                        vars.insert(
                            Key::from_bytes(b"s".to_vec()),
                            Value::String(b"Filtered Needle".to_vec()),
                        );
                        Value::Array(vars)
                    }),
                },
            );
            ctx.hooks().add(
                "edit_posts_per_page",
                "test_per_page",
                10,
                wprs_hooks::Callback {
                    accepted_args: 2,
                    function: std::sync::Arc::new(|_: &mut Ctx, _| Value::Int(15)),
                },
            );
            ctx.hooks().add(
                "post_row_actions",
                "test_row_actions",
                10,
                wprs_hooks::Callback {
                    accepted_args: 2,
                    function: std::sync::Arc::new(|_: &mut Ctx, args: &[Value]| {
                        let mut actions = match args.first().cloned() {
                            Some(Value::Array(arr)) => arr,
                            _ => PhpArray::new(),
                        };
                        actions.insert(
                            Key::from_bytes(b"duplicate".to_vec()),
                            Value::String(b"<a href=\"#dup\">Duplicate</a>".to_vec()),
                        );
                        Value::Array(actions)
                    }),
                },
            );
            ctx.hooks().add(
                "views_edit-post",
                "test_views",
                10,
                wprs_hooks::Callback {
                    accepted_args: 1,
                    function: std::sync::Arc::new(|_: &mut Ctx, args: &[Value]| {
                        let mut views = match args.first().cloned() {
                            Some(Value::Array(arr)) => arr,
                            _ => PhpArray::new(),
                        };
                        views.insert(
                            Key::from_bytes(b"featured".to_vec()),
                            Value::String(b"<a href=\"edit.php?featured=1\">Featured</a>".to_vec()),
                        );
                        Value::Array(views)
                    }),
                },
            );
            ctx.hooks().add(
                "bulk_actions-edit-post",
                "test_bulk_actions",
                10,
                wprs_hooks::Callback {
                    accepted_args: 1,
                    function: std::sync::Arc::new(|_: &mut Ctx, args: &[Value]| {
                        let mut actions = match args.first().cloned() {
                            Some(Value::Array(arr)) => arr,
                            _ => PhpArray::new(),
                        };
                        actions.insert(
                            Key::from_bytes(b"mark_featured".to_vec()),
                            Value::String(b"Mark Featured".to_vec()),
                        );
                        Value::Array(actions)
                    }),
                },
            );
            ctx.hooks().add(
                "display_post_states",
                "test_post_states",
                10,
                wprs_hooks::Callback {
                    accepted_args: 2,
                    function: std::sync::Arc::new(|_: &mut Ctx, args: &[Value]| {
                        let mut states = match args.first().cloned() {
                            Some(Value::Array(arr)) => arr,
                            _ => PhpArray::new(),
                        };
                        states.insert(
                            Key::from_bytes(b"custom".to_vec()),
                            Value::String(b"Featured".to_vec()),
                        );
                        Value::Array(states)
                    }),
                },
            );

            let resp = crate::admin::serve(&mut ctx, "/wp-admin/edit.php", "")
                .expect("edit.php serve")
                .expect("edit.php matched");
            assert_eq!(resp.status, 200);
            assert!(load_fired.load(std::sync::atomic::Ordering::SeqCst));
            let html = String::from_utf8_lossy(&resp.body);
            assert!(html.contains("Filtered Needle Title"));
            assert!(!html.contains("Hello world!"));
            assert!(html.contains("value=\"15\""));
            assert!(html.contains("<span class='duplicate'><a href=\"#dup\">Duplicate</a></span>"));
            assert!(
                html.contains("<li class='featured'><a href=\"edit.php?featured=1\">Featured</a>")
            );
            assert!(html.contains("<option value=\"mark_featured\">Mark Featured</option>"));
            assert!(html.contains("<span class='post-state'>Featured</span>"));
        }

        #[test]
        fn request_filter_rejects_non_array_and_normalizes_post_format() {
            let site = TestSite::new("request-edge");
            let mut ctx = site.ctx("GET", "/wp-admin/edit.php");

            let mut vars = PhpArray::new();
            vars.insert(
                Key::from_bytes(b"post_type".to_vec()),
                Value::String(b"post".to_vec()),
            );
            vars.insert(
                Key::from_bytes(b"post_format".to_vec()),
                Value::String(b"aside".to_vec()),
            );
            let filtered =
                crate::admin::apply_request_filter(&mut ctx, vars).expect("apply_request_filter");
            assert_eq!(
                filtered.get(&Key::from_bytes(b"post_format".to_vec())),
                Some(&Value::String(b"post-format-aside".to_vec()))
            );
            assert_eq!(
                filtered.get(&Key::from_bytes(b"post_type".to_vec())),
                Some(&Value::String(b"post".to_vec()))
            );

            ctx.hooks().add(
                "request",
                "bad_return",
                10,
                wprs_hooks::Callback {
                    accepted_args: 1,
                    function: std::sync::Arc::new(|_: &mut Ctx, _| Value::Bool(false)),
                },
            );
            let err = crate::admin::apply_request_filter(&mut ctx, PhpArray::new())
                .expect_err("non-array request filter must fail");
            assert!(err.contains("non-array request filter result"));
        }

        #[test]
        fn custom_bulk_action_enforces_nonce_capability_and_safe_redirect() {
            let site = TestSite::new("custom-bulk");
            let _sub_id = site.create_subscriber();
            let admin_cookies = site.auth_cookies_for(b"admin");
            let sub_cookies = site.auth_cookies_for(b"subuser");

            // 1. Missing/invalid nonce is rejected with 403 and never invokes handler.
            let invoked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let flag = std::sync::Arc::clone(&invoked);
            let mut ctx = site.ctx(
                "GET",
                "/wp-admin/edit.php?action=mark_featured&post[]=1&_wpnonce=invalid",
            );
            ctx.cookies = admin_cookies.clone();
            ctx.hooks().add(
                "handle_bulk_actions-edit-post",
                "test_custom_bulk",
                10,
                wprs_hooks::Callback {
                    accepted_args: 3,
                    function: std::sync::Arc::new(move |_: &mut Ctx, _| {
                        flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        Value::String(b"https://evil.example/phish".to_vec())
                    }),
                },
            );
            let resp = crate::admin::serve(
                &mut ctx,
                "/wp-admin/edit.php",
                "action=mark_featured&post[]=1&_wpnonce=invalid",
            )
            .expect("serve")
            .expect("response");
            assert_eq!(resp.status, 403);
            assert!(!invoked.load(std::sync::atomic::Ordering::SeqCst));

            // 2. Unauthorized subscriber is rejected with 403 and never invokes handler.
            let mut sub_ctx = site.ctx("GET", "/wp-admin/edit.php?action=mark_featured&post[]=1");
            sub_ctx.cookies = sub_cookies;
            let sub_flag = std::sync::Arc::clone(&invoked);
            sub_ctx.hooks().add(
                "handle_bulk_actions-edit-post",
                "test_custom_bulk",
                10,
                wprs_hooks::Callback {
                    accepted_args: 3,
                    function: std::sync::Arc::new(move |_: &mut Ctx, _| {
                        sub_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        Value::String(b"http://example.test/wp-admin/edit.php?done=1".to_vec())
                    }),
                },
            );
            let resp = crate::admin::serve(
                &mut sub_ctx,
                "/wp-admin/edit.php",
                "action=mark_featured&post[]=1",
            )
            .expect("serve")
            .expect("response");
            assert_eq!(resp.status, 403);
            assert!(!invoked.load(std::sync::atomic::Ordering::SeqCst));

            // 3. Valid nonce + admin invokes handler and clamps external redirect to safe fallback.
            let mut valid_ctx = site.ctx("GET", "/wp-admin/edit.php");
            valid_ctx.cookies = admin_cookies.clone();
            valid_ctx.current_user = 1;
            let valid_nonce = nonce(&mut valid_ctx, "bulk-posts").expect("nonce");
            let query = format!("action=mark_featured&post[]=1&_wpnonce={valid_nonce}");
            let mut run_ctx = site.ctx("GET", &format!("/wp-admin/edit.php?{query}"));
            run_ctx.cookies = admin_cookies;
            let run_flag = std::sync::Arc::clone(&invoked);
            run_ctx.hooks().add(
                "handle_bulk_actions-edit-post",
                "test_custom_bulk",
                10,
                wprs_hooks::Callback {
                    accepted_args: 3,
                    function: std::sync::Arc::new(move |_: &mut Ctx, _| {
                        run_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        Value::String(b"https://evil.example/phish".to_vec())
                    }),
                },
            );
            let resp = crate::admin::serve(&mut run_ctx, "/wp-admin/edit.php", &query)
                .expect("serve")
                .expect("response");
            assert_eq!(resp.status, 302);
            assert!(invoked.load(std::sync::atomic::Ordering::SeqCst));
            let location = resp
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                .map(|(_, v)| v.as_str())
                .unwrap_or("");
            assert_eq!(location, "http://example.test/wp-admin/edit.php");
        }

        #[test]
        fn screen_options_post_enforces_nonce_capability_and_bounds() {
            let site = TestSite::new("screen-options");
            let _sub_id = site.create_subscriber();
            let admin_cookies = site.auth_cookies_for(b"admin");
            let sub_cookies = site.auth_cookies_for(b"subuser");

            // 1. Bad nonce -> 403, no write.
            let mut ctx = site.ctx("POST", "/wp-admin/edit.php");
            ctx.cookies = admin_cookies.clone();
            ctx.rest_body = (
            b"wp_screen_options[option]=edit_post_per_page&wp_screen_options[value]=35&screenoptionnonce=bad&screen-options-apply=Apply".to_vec(),
            Some("application/x-www-form-urlencoded".into()),
        );
            let resp = crate::admin::serve(&mut ctx, "/wp-admin/edit.php", "")
                .expect("serve")
                .expect("response");
            assert_eq!(resp.status, 403);

            // 2. Unauthorized subscriber -> 403.
            let mut sub_ctx = site.ctx("POST", "/wp-admin/edit.php");
            sub_ctx.cookies = sub_cookies;
            sub_ctx.rest_body = (
            b"wp_screen_options[option]=edit_post_per_page&wp_screen_options[value]=35&screenoptionnonce=bad&screen-options-apply=Apply".to_vec(),
            Some("application/x-www-form-urlencoded".into()),
        );
            let resp = crate::admin::serve(&mut sub_ctx, "/wp-admin/edit.php", "")
                .expect("serve")
                .expect("response");
            assert_eq!(resp.status, 403);

            // 3. Valid nonce + admin saves per-page and view mode, redirects 302.
            let mut nonce_ctx = site.ctx("GET", "/wp-admin/edit.php");
            nonce_ctx.cookies = admin_cookies.clone();
            nonce_ctx.current_user = 1;
            let screen_nonce = nonce(&mut nonce_ctx, "screen-options-nonce").expect("nonce");
            let mut post_ctx = site.ctx("POST", "/wp-admin/edit.php");
            post_ctx.cookies = admin_cookies.clone();
            post_ctx.rest_body = (
            format!("wp_screen_options[option]=edit_post_per_page&wp_screen_options[value]=35&mode=excerpt&screenoptionnonce={screen_nonce}&screen-options-apply=Apply").into_bytes(),
            Some("application/x-www-form-urlencoded".into()),
        );
            let resp = crate::admin::serve(&mut post_ctx, "/wp-admin/edit.php", "")
                .expect("serve")
                .expect("response");
            assert_eq!(resp.status, 302);

            // Verify persisted option is reflected on GET /wp-admin/edit.php.
            let mut get_ctx = site.ctx("GET", "/wp-admin/edit.php");
            get_ctx.cookies = admin_cookies.clone();
            let resp = crate::admin::serve(&mut get_ctx, "/wp-admin/edit.php", "")
                .expect("serve")
                .expect("response");
            assert_eq!(resp.status, 200);
            let html = String::from_utf8_lossy(&resp.body);
            assert!(html.contains("value=\"35\""));
            assert!(html.contains("table-view-excerpt"));

            // 4. Disallowed option key (arbitrary usermeta) is ignored.
            let mut bad_opt_ctx = site.ctx("POST", "/wp-admin/edit.php");
            bad_opt_ctx.cookies = admin_cookies;
            bad_opt_ctx.rest_body = (
            format!("wp_screen_options[option]=wp_capabilities&wp_screen_options[value]=99&screenoptionnonce={screen_nonce}&screen-options-apply=Apply").into_bytes(),
            Some("application/x-www-form-urlencoded".into()),
        );
            let resp = crate::admin::serve(&mut bad_opt_ctx, "/wp-admin/edit.php", "")
                .expect("serve")
                .expect("response");
            assert_eq!(resp.status, 302);
            let mut check_ctx = site.ctx("GET", "/");
            let caps_val = user_option(&mut check_ctx, 1, "wp_capabilities").expect("caps");
            assert!(matches!(caps_val, Value::Array(_)));
        }

        #[test]
        fn post_screens_support_bare_redirect_and_default_callbacks() {
            let site = TestSite::new("post-callbacks");
            let cookies = site.auth_cookies_for(b"admin");

            // 1. post.php with empty action redirects to edit.php (302 instead of 501).
            let mut post_ctx = site.ctx("GET", "/wp-admin/post.php");
            post_ctx.cookies = cookies.clone();
            let resp = crate::admin::serve(&mut post_ctx, "/wp-admin/post.php", "")
                .expect("post.php")
                .expect("matched");
            assert_eq!(resp.status, 302);
            let location = resp
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                .map(|(_, v)| v.as_str())
                .unwrap_or("");
            assert_eq!(location, "http://example.test/wp-admin/edit.php");

            // 2. post-new.php runs default_title/default_content/default_excerpt + load-post-new.php.
            let mut new_ctx = site.ctx("GET", "/wp-admin/post-new.php");
            new_ctx.cookies = cookies;
            let load_new_fired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let flag = std::sync::Arc::clone(&load_new_fired);
            new_ctx.hooks().add(
                "load-post-new.php",
                "test_load_post_new",
                10,
                wprs_hooks::Callback {
                    accepted_args: 0,
                    function: std::sync::Arc::new(move |_: &mut Ctx, _| {
                        flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        Value::Null
                    }),
                },
            );
            new_ctx.hooks().add(
                "default_title",
                "test_default_title",
                10,
                wprs_hooks::Callback {
                    accepted_args: 2,
                    function: std::sync::Arc::new(|_: &mut Ctx, _| {
                        Value::String(b"Hooked Default Title".to_vec())
                    }),
                },
            );
            let resp = crate::admin::serve(&mut new_ctx, "/wp-admin/post-new.php", "")
                .expect("post-new.php")
                .expect("matched");
            assert_eq!(resp.status, 200);
            assert!(load_new_fired.load(std::sync::atomic::Ordering::SeqCst));
            let html = String::from_utf8_lossy(&resp.body);
            assert!(html.contains("Hooked Default Title"));
        }
    }
}
