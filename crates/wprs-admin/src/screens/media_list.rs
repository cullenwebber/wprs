//! upload.php's list mode: WP_Media_List_Table (wp-admin/includes/
//! class-wp-media-list-table.php, class-wp-list-table.php) and the list
//! branch of wp-admin/upload.php after the bulk-action handling, which
//! refuses (no bulk action, message or referer arguments are accepted).
use super::edit::{
    Column, column_headers_html, draft_or_post_title, months_dropdown, pagination_html,
    table_description_html,
};
use super::page::{Admin, esc_attr, esc_html, esc_url, lossy, nonce, option, user_option};
use super::profile::nonce_field;
use super::{Result, require_unhooked, text, unsupported};
use crate::{Ctx, login};
use wprs_auth::cookie::AuthContext as _;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{QueryContext as _, Row};

fn field(row: &Row, name: &str) -> Vec<u8> {
    wprs_feeds::content::field(row, name)
}
fn int(bytes: &[u8]) -> i64 {
    text(bytes).to_int()
}
fn can(ctx: &mut Ctx, cap: &str, args: &[Value]) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), args).map_err(|e| e.to_string())
}

/// `$_REQUEST` (a GET request) as upload.php read it.
fn arg(args: &PhpArray, name: &str) -> Option<Vec<u8>> {
    match args.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}
/// PHP empty() of a request argument.
fn empty(args: &PhpArray, name: &str) -> bool {
    arg(args, name).is_none_or(|v| v.is_empty() || v == b"0")
}

pub(crate) struct Table {
    args: PhpArray,
    /// The `$mode` global prepare_items() sets from `$_REQUEST['mode']`.
    mode: Vec<u8>,
    detached: bool,
    is_trash: bool,
    posts: Vec<Row>,
    total_items: i64,
    total_pages: i64,
    pagenum: i64,
    per_page: i64,
    /// get_available_post_mime_types( 'attachment' ).
    available: Vec<Vec<u8>>,
    /// get_query_var( 's' ) after the query.
    search: Vec<u8>,
}

const HELP: [(&str, &str, &str); 3] = [
    (
        "overview",
        "Overview",
        "<p>All the files you&#8217;ve uploaded are listed in the Media Library, with the most recent uploads listed first. You can use the Screen Options tab to customize the display of this screen.</p><p>You can narrow the list by file type/status or by date using the dropdown menus above the media table.</p><p>You can view your media in a simple visual grid or a list with columns. Switch between these views using the icons to the left above the media.</p>",
    ),
    (
        "actions-links",
        "Available Actions",
        "<p>Hovering over a row reveals action links that allow you to manage media items. You can perform the following actions:</p><ul><li><strong>Edit</strong> takes you to a simple screen to edit that individual file&#8217;s metadata. You can also reach that screen by clicking on the media file name or thumbnail.</li><li><strong>Delete Permanently</strong> will delete the file from the media library (as well as from any posts to which it is currently attached).</li><li><strong>View</strong> will take you to a public display page for that file.</li><li><strong>Copy URL</strong> copies the URL for the media file to your clipboard.</li><li><strong>Download file</strong> downloads the original media file to your device.</li></ul>",
    ),
    (
        "attaching-files",
        "Attaching Files",
        "<p>If a media file has not been attached to any content, you will see that in the Uploaded To column, and can click on Attach to launch a small popup that will allow you to search for existing content and attach the file.</p>",
    ),
];

/// get_columns() and get_sortable_columns() with no attachment taxonomy
/// columns and attachment pages (the comments column) disabled.
fn columns(table: &Table) -> Vec<Column> {
    let mut list: Vec<Column> = vec![
        ("cb", "", None),
        (
            "title",
            "File",
            Some(("title", false, "File", "Table ordered by File Name.", "")),
        ),
        (
            "author",
            "Author",
            Some(("author", false, "Author", "Table ordered by Author.", "")),
        ),
    ];
    if !table.detached {
        list.push((
            "parent",
            "Uploaded to",
            Some((
                "parent",
                false,
                "Uploaded to",
                "Table ordered by Uploaded To.",
                "",
            )),
        ));
    }
    list.push((
        "date",
        "Date",
        Some(("date", true, "Date", "Table ordered by Date.", "desc")),
    ));
    list
}

fn current_sort(table: &Table) -> (String, String) {
    let orderby = arg(&table.args, "orderby").map_or(String::new(), |o| lossy(&o));
    let order = if arg(&table.args, "order").as_deref() == Some(b"desc") {
        "desc"
    } else {
        "asc"
    };
    (orderby, order.to_string())
}

/// The list branch of upload.php up to admin-header.php.
pub(crate) fn prepare(ctx: &mut Ctx, admin: &mut Admin, args: &PhpArray) -> Result<Table> {
    for (_, value) in args.iter() {
        if let Value::String(v) = value
            && v.iter().any(|b| matches!(b, b'\'' | b'"' | b'\\' | 0))
        {
            // wp_magic_quotes() slashes these; the slashed paths are not ported.
            return unsupported("upload.php list arguments with quotes or backslashes");
        }
    }
    for hook in [
        "manage_media_columns",
        "manage_upload_columns",
        "manage_upload_sortable_columns",
        "manage_taxonomies_for_attachment_columns",
        "manage_media_custom_column",
        "default_hidden_columns",
        "hidden_columns",
        "list_table_primary_column",
        "media_row_actions",
        "media_date_column_time",
        "human_time_diff",
        "bulk_actions-upload",
        "views_upload",
        "disable_months_dropdown",
        "pre_months_dropdown_query",
        "months_dropdown_results",
        "restrict_manage_posts",
        "post_mime_types",
        "pre_get_available_post_mime_types",
        "the_post",
        "get_edit_post_link",
        "post_thumbnail_id",
        "has_post_thumbnail",
        "get_attached_file",
        "screen_settings",
        "screen_options_show_screen",
        "screen_options_show_submit",
    ] {
        require_unhooked(ctx, hook)?;
    }
    if option(ctx, "wp_attachment_pages_enabled")?.to_bool() {
        return unsupported("the media list comments column (attachment pages enabled)");
    }
    if !wprs_model::registry::TAXONOMIES
        .iter()
        .all(|t| !t.object_type.iter().any(|o| o.starts_with("attachment")))
    {
        return unsupported("attachment taxonomy columns");
    }
    let uid = admin.user_id;
    match user_option(ctx, uid, "manageuploadcolumnshidden")? {
        Value::Bool(false) | Value::Null => {}
        Value::Array(hidden) if hidden.is_empty() => {}
        _ => return unsupported("hidden media list columns"),
    }
    let settings = match user_option(ctx, uid, "user-settings")? {
        Value::String(s) => lossy(&s),
        _ => String::new(),
    };
    if settings
        .split('&')
        .any(|pair| pair.starts_with("posts_list_mode="))
    {
        return unsupported("the posts list mode user setting");
    }
    let filter = arg(args, "attachment-filter");
    let detached = filter.as_deref() == Some(b"detached");
    // prepare_items(): `$mode = empty( $_REQUEST['mode'] ) ? 'list' : ...`.
    let mode = if empty(args, "mode") {
        b"list".to_vec()
    } else {
        arg(args, "mode").unwrap_or_default()
    };
    // _get_cron_array(): attachments of interrupted updates are excluded.
    if let Value::Array(crons) = option(ctx, "cron")?
        && crons.iter().any(|(_, events)| {
            matches!(events, Value::Array(e) if e.get(&Key::from_bytes(b"upgrader_scheduled_cleanup".to_vec())).is_some())
        })
    {
        return unsupported("upgrader_scheduled_cleanup cron events");
    }
    // wp_edit_attachments_query_vars( $_REQUEST ).
    let mut status = String::from("inherit");
    if can(ctx, "read_private_posts", &[])? {
        status.push_str(",private");
    }
    let is_trash = filter.as_deref() == Some(b"trash");
    if is_trash {
        status = "trash".into();
    }
    let per_page = match user_option(ctx, uid, "upload_per_page")? {
        Value::Bool(false) => 20,
        v => {
            let n = v.to_int();
            if n < 1 { 20 } else { n }
        }
    };
    let per_page = {
        let filtered =
            wprs_hooks::apply_filters(ctx, "upload_per_page", Value::Int(per_page), &[]).to_int();
        if filtered < 1 { 20 } else { filtered }
    };
    let mut mime_type: Option<&str> = None;
    for (key, _) in super::media_enqueue::POST_MIME_TYPES {
        if filter.as_deref() == Some(format!("post_mime_type:{key}").as_bytes()) {
            mime_type = Some(key);
            break;
        }
    }
    let author = if filter.as_deref() == Some(b"mine") {
        Some(Value::Int(
            i64::try_from(uid).map_err(|_| "user IDs past i64")?,
        ))
    } else {
        arg(args, "author").map(Value::String)
    };
    // WP::parse_request() with these as the extra query variables: the
    // public ones first (non-empty values as strings), then the private.
    let m = arg(args, "m").map_or(0, |m| text(&m).to_int());
    let mut vars = PhpArray::new();
    let mut public: Vec<(&str, Value)> = vec![("m", Value::Int(m)), ("cat", Value::Int(0))];
    if let Some(s) = arg(args, "s") {
        public.push(("s", Value::String(s)));
    }
    if let Some(paged) = arg(args, "paged") {
        public.push(("paged", Value::String(paged)));
    }
    if let Some(author) = author {
        public.push(("author", author));
    }
    for name in ["order", "orderby"] {
        if let Some(value) = arg(args, name) {
            public.push((name, Value::String(value)));
        }
    }
    public.push(("post_type", text(b"attachment")));
    for (name, value) in public {
        let value = match value {
            Value::Int(n) if n != 0 => Value::String(n.to_string().into_bytes()),
            v => v,
        };
        vars.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
    }
    let mut private: Vec<(&str, Value)> = vec![
        ("posts_per_page", Value::Int(per_page)),
        ("post_type", text(b"attachment")),
        ("post_status", text(status.as_bytes())),
    ];
    if let Some(mime) = mime_type {
        private.push(("post_mime_type", text(mime.as_bytes())));
    }
    if detached {
        private.push(("post_parent", Value::Int(0)));
    }
    for (name, value) in private {
        vars.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
    }
    let vars = super::apply_request_filter(ctx, vars)?;
    let mut query = wprs_query::wp_query::WpQuery::new_main(false);
    query.admin = true;
    query.get_s_nonempty = !empty(args, "s");
    // add_filter( 'wp_allow_query_attachment_by_filename', '__return_true' ).
    query.allow_query_attachment_by_filename = arg(args, "s").is_some();
    query.query(ctx, vars).map_err(|e| e.to_string())?;
    let p = ctx.table_prefix();
    let available: Vec<Vec<u8>> = ctx
        .query_column(&format!("SELECT DISTINCT post_mime_type FROM {p}posts WHERE post_type = 'attachment' AND post_mime_type != ''"))
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|m| !m.is_empty() && m != b"0")
        .collect();
    // set_pagination_args(): a page past the end finds no posts, so
    // found_posts and the page count are 0 and nothing redirects.
    let total_items = query.found_posts;
    let mut total_pages = query.max_num_pages;
    if total_pages == 0 && per_page > 0 {
        total_pages = (total_items + per_page - 1) / per_page;
    }
    let requested = arg(args, "paged").map_or(0, |p| text(&p).to_int().abs());
    if total_pages > 0 && requested.max(1) > total_pages {
        return unsupported("the media list page redirect");
    }
    let pagenum = requested.min(total_pages).max(1);
    let search = match query.vars.get(&Key::from_bytes(b"s".to_vec())) {
        Some(Value::String(s)) => s.clone(),
        _ => Vec::new(),
    };
    admin.title = "Media Library".into();
    admin.parent_file = "upload.php".into();
    admin.enqueue_script("media")?;
    for (id, title, content) in HELP {
        admin
            .screen
            .add_help((id.into(), title.into(), content.into()));
    }
    admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wprs.dev/\">Documentation on Media Library</a></p><p><a href=\"https://wprs.dev/\">Support forums</a></p>".into());
    let table = Table {
        args: args.clone(),
        mode,
        detached,
        is_trash,
        posts: query.posts,
        total_items,
        total_pages,
        pagenum,
        per_page,
        available,
        search,
    };
    admin.screen.options = Some(screen_options(&table));
    Ok(table)
}

/// WP_Screen::render_screen_options() fieldsets: the column toggles and
/// the per-page option.
fn screen_options(table: &Table) -> String {
    let labels: Vec<String> = columns(table)
        .into_iter()
        .filter(|(key, _, _)| !matches!(*key, "cb" | "title"))
        .map(|(id, label, _)| format!("<label><input class=\"hide-column-tog\" name=\"{id}-hide\" type=\"checkbox\" id=\"{id}-hide\" value=\"{id}\" checked='checked' />{label}</label>"))
        .collect();
    format!(
        "\t\t<fieldset class=\"metabox-prefs\">\n\t\t<legend>Columns</legend>\n\t\t{}\n\t\t</fieldset>\n\t\t\t\t<fieldset class=\"screen-options\">\n\t\t<legend>Pagination</legend>\n\t\t\t\t\t\t\t<label for=\"upload_per_page\">Number of items per page:</label>\n\t\t\t\t<input type=\"number\" step=\"1\" min=\"1\" max=\"999\" class=\"screen-per-page small-text\" name=\"wp_screen_options[value]\"\n\t\t\t\t\tid=\"upload_per_page\"\n\t\t\t\t\tvalue=\"{}\" />\n\t\t\t\t\t\t\t<input type=\"hidden\" name=\"wp_screen_options[option]\" value=\"upload_per_page\" />\n\t\t</fieldset>\n\t\t<p class=\"submit\"><input type=\"submit\" name=\"screen-options-apply\" id=\"screen-options-apply\" class=\"button button-primary\" value=\"Apply\"  /></p>",
        labels.join("\n"),
        table.per_page
    )
}

/// wp_match_mime_types( $wildcard, $real ) is non-empty: some
/// comma-separated wildcard matches one of the real types.
fn mime_types_match(wildcard: &str, real: &[Vec<u8>]) -> Result<bool> {
    for mime in wildcard.split(',').map(str::trim) {
        if mime.contains('*') {
            return unsupported("wildcard media type filters");
        }
        for real in real {
            let real = lossy(real);
            let matched = if mime.contains('/') {
                real == mime
            } else {
                // "^$regex$", "^$regex/" and the unanchored "$regex".
                real.contains(mime)
            };
            if matched {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// WP_Media_List_Table::views() with get_views() and extra_tablenav( 'bar' ).
fn views(ctx: &mut Ctx, table: &Table) -> Result<String> {
    let filter = arg(&table.args, "attachment-filter").unwrap_or_default();
    let filter = lossy(&filter);
    let sel = |on: bool| if on { " selected='selected'" } else { "" };
    let mut options = vec![format!(
        "<option value=\"\"{}>All media items</option>",
        sel(filter == "1")
    )];
    for (mime, label) in super::media_enqueue::POST_MIME_TYPES {
        if !mime_types_match(mime, &table.available)? {
            continue;
        }
        let selected = match filter.strip_prefix("post_mime_type:") {
            Some(chosen) if !filter.is_empty() && filter != "0" => mime_types_match(
                mime,
                &chosen
                    .split(',')
                    .map(|s| s.trim().as_bytes().to_vec())
                    .collect::<Vec<_>>(),
            )?,
            _ => false,
        };
        options.push(format!(
            "<option value=\"post_mime_type:{}\"{}>{label}</option>",
            esc_attr(ctx, mime.as_bytes())?,
            sel(selected)
        ));
    }
    options.push(format!(
        "<option value=\"detached\"{}>Unattached</option>",
        if table.detached {
            " selected=\"selected\""
        } else {
            ""
        }
    ));
    options.push(format!(
        "<option value=\"mine\"{}>Mine</option>",
        sel(filter == "mine")
    ));
    if table.is_trash {
        options.push(format!(
            "<option value=\"trash\"{}>Trash</option>",
            sel(filter == "trash")
        ));
    }
    // view_switcher( $mode ).
    let mode = lossy(&table.mode);
    let mut out = format!(
        "<h2 class='screen-reader-text'>Filter media items list</h2>\t\t<div class=\"wp-filter\">\n\t\t\t<div class=\"filter-items\">\n\t\t\t\t\t\t<input type=\"hidden\" name=\"mode\" value=\"{}\" />\n\t\t<div class=\"view-switch\">\n\t\t",
        esc_attr(ctx, &table.mode)?
    );
    let uri = ctx.request_uri.clone();
    for (name, title) in [("list", "List view"), ("grid", "Grid view")] {
        let url = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"mode".to_vec(), text(name.as_bytes()))],
            &uri,
        )
        .map_err(|e| e.to_string())?;
        let url = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"attachment-filter".to_vec(), Value::Bool(false))],
            &url,
        )
        .map_err(|e| e.to_string())?;
        let url = esc_url(ctx, &url)?;
        let (class, current) = if mode == name {
            (format!("view-{name} current"), " aria-current=\"page\"")
        } else {
            (format!("view-{name}"), "")
        };
        out.push_str(&format!("<a href='{url}' class='{class}' id='view-switch-{name}'{current}><span class='screen-reader-text'>{title}</span></a>\n"));
    }
    out.push_str("\t\t</div>\n\t\t\n\t\t\t\t<label for=\"attachment-filter\" class=\"screen-reader-text\">\n\t\t\t\t\tFilter by type\t\t\t\t</label>\n\t\t\t\t<select class=\"attachment-filters\" name=\"attachment-filter\" id=\"attachment-filter\">\n\t\t\t\t\t");
    for option in options {
        out.push_str(&format!("\t{option}\n"));
    }
    out.push_str("\t\t\t\t</select>\n\n\t\t\t\t");
    // extra_tablenav( 'bar' ).
    out.push_str("\t\t<div class=\"actions\">\n\t\t\t");
    if !table.is_trash {
        out.push_str(&months_dropdown(
            ctx,
            "attachment",
            None,
            arg(&table.args, "m").as_deref(),
        )?);
    }
    out.push_str("<input type=\"submit\" name=\"filter_action\" id=\"post-query-submit\" class=\"button button-compact\" value=\"Filter\"  />");
    if table.is_trash && !table.posts.is_empty() && can(ctx, "edit_others_posts", &[])? {
        out.push_str("<input type=\"submit\" name=\"delete_all\" id=\"delete_all\" class=\"button apply button-compact\" value=\"Empty Trash\"  />");
    }
    out.push_str("\t\t</div>\n\t\t");
    // _admin_search_query().
    let search = match arg(&table.args, "s") {
        Some(s) => esc_attr(ctx, &s)?,
        None => String::new(),
    };
    out.push_str(&format!("\t\t\t</div>\n\n\t\t\t<div class=\"search-form\">\n\t\t\t\t<p class=\"search-box\">\n\t\t\t\t\t<label class=\"screen-reader-text\" for=\"media-search-input\">\n\t\t\t\t\tSearch Media\t\t\t\t\t</label>\n\t\t\t\t\t<input type=\"search\" id=\"media-search-input\" class=\"search\" name=\"s\" value=\"{search}\">\n\t\t\t\t\t<input id=\"search-submit\" type=\"submit\" class=\"button button-compact\" value=\"Search Media\">\n\t\t\t\t</p>\n\t\t\t</div>\n\t\t</div>\n\t\t"));
    Ok(out)
}

/// display_tablenav( $which ).
fn tablenav(ctx: &mut Ctx, table: &Table, which: &str) -> Result<String> {
    let has_items = !table.posts.is_empty();
    let mut out = String::new();
    if which == "top" {
        out.push_str(&nonce_field(ctx, "bulk-media", "_wpnonce")?);
    }
    let visibility = if has_items { "" } else { " hidden" };
    out.push_str(&format!(
        "\t<div class=\"tablenav {which}\">\n\n\t\t\t\t<div class=\"alignleft actions bulkactions{visibility}\">\n\t\t\t"
    ));
    // get_bulk_actions() with MEDIA_TRASH off.
    let mut actions = vec![("delete", "Delete permanently")];
    if table.detached {
        actions.push(("attach", "Attach"));
    }
    let (name, id) = if which == "top" {
        ("action", "doaction")
    } else {
        ("action2", "doaction2")
    };
    out.push_str(&format!("<label for=\"bulk-action-selector-{which}\" class=\"screen-reader-text\">Select bulk action</label><select name=\"{name}\" id=\"bulk-action-selector-{which}\">\n<option value=\"-1\">Bulk actions</option>\n"));
    for (value, label) in actions {
        out.push_str(&format!("\t<option value=\"{value}\">{label}</option>\n"));
    }
    out.push_str(&format!("</select>\n<input type=\"submit\" name=\"bulk_action\" id=\"{id}\" class=\"button action button-compact\" value=\"Apply\"  />\n"));
    out.push_str("\t\t</div>\n\t\t");
    out.push_str(&pagination_html(
        ctx,
        (table.total_items, table.total_pages, table.pagenum),
        "Media items list navigation",
        which,
    )?);
    out.push_str("\n\t\t<br class=\"clear\" />\n\t</div>\n\t\t");
    Ok(out)
}

/// _draft_or_post_title( $post_id ) inside display_rows(): `0` is the
/// current row's post, a missing post has no title.
fn parent_title(ctx: &mut Ctx, current: &Row, id: i64) -> Result<String> {
    if id == 0 {
        return draft_or_post_title(ctx, current);
    }
    match wprs_theme::comments::get_post(ctx, id).map_err(|e| e.to_string())? {
        Some(post) => draft_or_post_title(ctx, &post),
        None => Ok("(no title)".into()),
    }
}

/// wp_basename().
fn basename(path: &[u8]) -> Vec<u8> {
    let path: Vec<u8> = path
        .iter()
        .map(|b| if *b == b'\\' { b'/' } else { *b })
        .collect();
    let trimmed = path
        .iter()
        .rposition(|b| *b != b'/')
        .map_or(&path[..0], |end| &path[..=end]);
    trimmed
        .rsplit(|b| *b == b'/')
        .next()
        .unwrap_or_default()
        .to_vec()
}

/// sanitize_html_class() for ASCII input.
fn sanitize_html_class(class: &[u8]) -> String {
    class
        .iter()
        .filter(|b| b.is_ascii_alphanumeric() || **b == b'_' || **b == b'-')
        .map(|b| *b as char)
        .collect()
}

/// human_time_diff( $from ) under a day.
fn human_time_diff(diff: i64) -> String {
    let unit = |n: f64, one: &str, many: &str| {
        let n = (n.round() as i64).max(1);
        if n == 1 {
            format!("{n} {one}")
        } else {
            format!("{n} {many}")
        }
    };
    if diff < 60 {
        let n = diff.max(1);
        if n == 1 {
            "1 second".into()
        } else {
            format!("{n} seconds")
        }
    } else if diff < 3600 {
        unit(diff as f64 / 60.0, "minute", "minutes")
    } else {
        unit(diff as f64 / 3600.0, "hour", "hours")
    }
}

/// One display_rows() row.
fn row(ctx: &mut Ctx, admin: &Admin, table: &Table, post: &Row) -> Result<String> {
    let id = wprs_query::wp_query::post_id(post);
    let status = lossy(&field(post, "post_status"));
    let author = int(&field(post, "post_author"));
    let parent = int(&field(post, "post_parent"));
    let owner = if u64::try_from(author).ok() == Some(admin.user_id) {
        "self"
    } else {
        "other"
    };
    let can_edit = can(ctx, "edit_post", &[Value::Int(id)])?;
    let title = draft_or_post_title(ctx, post)?;
    let mut out = format!(
        "\t\t\t<tr id=\"post-{id}\" class=\"{}\">\n\t\t\t\t",
        format!(" author-{owner} status-{status}").trim()
    );
    // column_cb().
    out.push_str("<td class=\"check-column\">");
    if can_edit {
        out.push_str(&format!("\t\t\t<input type=\"checkbox\" name=\"media[]\" id=\"cb-select-{id}\" value=\"{id}\" />\n\t\t\t<label for=\"cb-select-{id}\">\n\t\t\t\t<span class=\"screen-reader-text\">\n\t\t\t\tSelect {title}\t\t\t\t</span>\n\t\t\t</label>\n\t\t\t"));
    }
    out.push_str("</td>");
    // get_primary_column_aria_label().
    let decoded = wprs_scripts::html_entity_decode(&title).map_err(|e| format!("{e:?}"))?;
    let label = wprs_formatting::text::strip_all_tags::<()>(&text(decoded.as_bytes()), false)
        .map_err(|_| "wp_strip_all_tags")?;
    let aria = if label.is_empty() {
        String::new()
    } else {
        format!(" aria-label=\"{}\"", esc_attr(ctx, &label)?)
    };
    out.push_str(&format!(
        "<th class='title column-title has-row-actions column-primary' data-colname=\"File\" scope=\"row\"{aria}>"
    ));
    // column_title().
    let mime = field(post, "post_mime_type");
    let group = mime
        .split(|b| *b == b'/')
        .next()
        .unwrap_or_default()
        .to_vec();
    let thumbnail = wprs_query::QueryContext::query_column(
        ctx,
        &format!(
            "SELECT meta_value FROM {}postmeta WHERE post_id = {id} AND meta_key = '_thumbnail_id' ORDER BY meta_id ASC LIMIT 1",
            ctx.table_prefix()
        ),
    )
    .map_err(|e| e.to_string())?
    .first()
    .map_or(0, |v| int(v));
    let image_id = if thumbnail != 0 { thumbnail } else { id };
    let (image_file, image_mime) = if image_id == id {
        (
            wprs_theme::attachment::attached_file(ctx, id)
                .map_err(|e| e.to_string())?
                .unwrap_or_default(),
            mime.clone(),
        )
    } else {
        match wprs_theme::comments::get_post(ctx, image_id).map_err(|e| e.to_string())? {
            Some(image) => (
                wprs_theme::attachment::attached_file(ctx, image_id)
                    .map_err(|e| e.to_string())?
                    .unwrap_or_default(),
                field(&image, "post_mime_type"),
            ),
            None => (Vec::new(), Vec::new()),
        }
    };
    let icon = super::media_ajax::mime_type_icon(ctx, &image_file, &image_mime)?;
    let thumb = wprs_theme::attachment::wp_get_attachment_image_dims(
        ctx,
        image_id,
        (60, 60),
        Some(icon.into_bytes()),
        &[(b"alt".to_vec(), Vec::new())],
    )
    .map_err(|e| e.to_string())?;
    let (link_start, link_end) = if can_edit && !table.is_trash {
        let site = lossy(&login::admin_url(ctx, "", "admin")?);
        (
            format!("<a href=\"{site}post.php?post={id}&amp;action=edit\">"),
            "</a>",
        )
    } else {
        (String::new(), "")
    };
    out.push_str(&format!(
        "\t\t<strong{}>\n\t\t\t{link_start}",
        if thumb.is_empty() {
            ""
        } else {
            " class=\"has-media-icon\""
        }
    ));
    if !thumb.is_empty() {
        out.push_str(&format!(
            "\t\t\t\t<span class=\"media-icon {}\">{}</span>\n\t\t\t\t",
            sanitize_html_class(&[group.as_slice(), b"-icon"].concat()),
            lossy(&thumb)
        ));
    }
    out.push_str(&title);
    out.push_str(link_end);
    let states = super::media_ajax::media_states(ctx, id)?;
    if !states.is_empty() {
        out.push_str(" &mdash; ");
        let n = states.len();
        for (i, state) in states.iter().enumerate() {
            let suffix = if i + 1 < n { ", " } else { "" };
            out.push_str(&format!("<span class='post-state'>{state}{suffix}</span>"));
        }
    }
    let file = wprs_theme::attachment::attached_file(ctx, id)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    out.push_str(&format!("\t\t</strong>\n\t\t<p class=\"filename\">\n\t\t\t<span class=\"screen-reader-text\">\n\t\t\t\tFile name:\t\t\t</span>\n\t\t\t{}\t\t</p>\n\t\t", esc_html(ctx, &basename(&file))?));
    // handle_row_actions(): _get_row_actions() with MEDIA_TRASH off.
    let mut actions: Vec<(&str, String)> = Vec::new();
    if !table.is_trash && can_edit {
        let site = lossy(&login::admin_url(ctx, "", "admin")?);
        actions.push((
            "edit",
            format!(
                "<a href=\"{site}post.php?post={id}&#038;action=edit\" aria-label=\"{}\">Edit</a>",
                esc_attr(ctx, format!("Edit &#8220;{title}&#8221;").as_bytes())?
            ),
        ));
    }
    if can(ctx, "delete_post", &[Value::Int(id)])? {
        if table.is_trash {
            let n = nonce(ctx, &format!("untrash-post_{id}"))?;
            actions.push(("untrash", format!("<a href=\"post.php?action=untrash&#038;post={id}&#038;_wpnonce={n}\" class=\"submitdelete aria-button-if-js\" aria-label=\"{}\">Restore</a>", esc_attr(ctx, format!("Restore &#8220;{title}&#8221; from the Trash").as_bytes())?)));
        }
        let confirm = if table.is_trash {
            ""
        } else {
            " onclick='return showNotice.warn();'"
        };
        let n = nonce(ctx, &format!("delete-post_{id}"))?;
        actions.push(("delete", format!("<a href=\"post.php?action=delete&#038;post={id}&#038;_wpnonce={n}\" class=\"submitdelete aria-button-if-js\"{confirm} aria-label=\"{}\">Delete Permanently</a>", esc_attr(ctx, format!("Delete &#8220;{title}&#8221; permanently").as_bytes())?)));
    }
    let url = wprs_theme::attachment::wp_get_attachment_url(ctx, id).map_err(|e| e.to_string())?;
    if !table.is_trash {
        let permalink = wprs_feeds::content::get_permalink(ctx, post).map_err(|e| e.to_string())?;
        if !permalink.is_empty() {
            actions.push((
                "view",
                format!(
                    "<a href=\"{}\" aria-label=\"{}\" rel=\"bookmark\">View</a>",
                    esc_url(ctx, &permalink)?,
                    esc_attr(ctx, format!("View &#8220;{title}&#8221;").as_bytes())?
                ),
            ));
        }
        if let Some(url) = &url {
            actions.push(("copy", format!("<span class=\"copy-to-clipboard-container\"><button type=\"button\" class=\"button-link copy-attachment-url media-library\" data-clipboard-text=\"{}\" aria-label=\"{}\">Copy URL</button><span class=\"success hidden\" aria-hidden=\"true\">Copied!</span></span>", esc_url(ctx, url)?, esc_attr(ctx, format!("Copy &#8220;{title}&#8221; URL to clipboard").as_bytes())?)));
        }
    }
    if let Some(url) = &url {
        actions.push((
            "download",
            format!(
                "<a href=\"{}\" aria-label=\"{}\" download>Download file</a>",
                esc_url(ctx, url)?,
                esc_attr(ctx, format!("Download &#8220;{title}&#8221;").as_bytes())?
            ),
        ));
    }
    if table.detached && can_edit {
        actions.push(("attach", format!("<a href=\"#the-list\" onclick=\"findPosts.open( 'media[]', '{id}' ); return false;\" class=\"hide-if-no-js aria-button-if-js\" aria-label=\"{}\">Attach</a>", esc_attr(ctx, format!("Attach &#8220;{title}&#8221; to existing content").as_bytes())?)));
    }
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
    // column_author().
    let author_name = wprs_query::QueryContext::query_column(
        ctx,
        &format!(
            "SELECT display_name FROM {}users WHERE ID = {author} LIMIT 1",
            ctx.table_prefix()
        ),
    )
    .map_err(|e| e.to_string())?
    .into_iter()
    .next()
    .unwrap_or_default();
    // get_the_author(): the `the_author` filters (ent2ncr) on the name.
    let author_name =
        match wprs_hooks::apply_filters(ctx, "the_author", Value::String(author_name), &[]) {
            Value::String(s) => s,
            _ => return unsupported("non-string the_author results"),
        };
    out.push_str("<td class='author column-author' data-colname=\"Author\">");
    if author_name.is_empty() {
        out.push_str("<span aria-hidden=\"true\">&#8212;</span><span class=\"screen-reader-text\">(no author)</span>");
    } else {
        out.push_str(&format!(
            "<a href=\"upload.php?author={author}\">{}</a>",
            esc_html(ctx, &author_name)?
        ));
    }
    out.push_str("</td>");
    // column_parent().
    if !table.detached {
        out.push_str("<td class='parent column-parent' data-colname=\"Uploaded to\">");
        let parent_post = if parent > 0 {
            wprs_theme::comments::get_post(ctx, parent).map_err(|e| e.to_string())?
        } else {
            None
        };
        if let Some(parent_post) = parent_post {
            let parent_title = draft_or_post_title(ctx, &parent_post)?;
            let parent_type = field(&parent_post, "post_type");
            // get_post_type_object( ... )->show_ui for the core types.
            if !matches!(
                parent_type.as_slice(),
                b"post" | b"page" | b"attachment" | b"wp_block"
            ) {
                return unsupported("media attached to other post types");
            }
            if can(ctx, "edit_post", &[Value::Int(parent)])? {
                let site = lossy(&login::admin_url(ctx, "", "admin")?);
                out.push_str(&format!("<strong><a href=\"{site}post.php?post={parent}&amp;action=edit\">{parent_title}</a></strong>"));
            } else if can(ctx, "read_post", &[Value::Int(parent)])? {
                out.push_str(&format!("<strong>{parent_title}</strong>"));
            } else {
                out.push_str("(Private post)");
            }
            if can_edit {
                let n = nonce(ctx, "bulk-media")?;
                out.push_str(&format!("<br /><a href=\"upload.php?parent_post_id={parent}&media[]={id}&_wpnonce={n}\" class=\"hide-if-no-js detach-from-parent\" aria-label=\"{}\">Detach</a>", esc_attr(ctx, format!("Detach from &#8220;{parent_title}&#8221;").as_bytes())?));
            }
        } else {
            out.push_str("(Unattached)\t\t\t");
            if can_edit {
                let attach_title = parent_title(ctx, post, parent)?;
                out.push_str(&format!("<br /><a href=\"#the-list\" onclick=\"findPosts.open( 'media[]', '{id}' ); return false;\" class=\"hide-if-no-js aria-button-if-js\" aria-label=\"{}\">Attach</a>", esc_attr(ctx, format!("Attach &#8220;{attach_title}&#8221; to existing content").as_bytes())?));
            }
        }
        out.push_str("</td>");
    }
    // column_date().
    let date = field(post, "post_date");
    let h_time = if date == b"0000-00-00 00:00:00" {
        "Unpublished".to_string()
    } else {
        let local = wprs_theme::date::post_datetime(ctx, &date).map_err(|e| e.to_string())?;
        let diff = ctx.now() - local.timestamp();
        if diff > 0 && diff < 86400 {
            format!("{} ago", human_time_diff(diff))
        } else {
            local.format("%Y/%m/%d").to_string()
        }
    };
    out.push_str(&format!(
        "<td class='date column-date' data-colname=\"Date\">{h_time}</td>\t\t\t</tr>\n\t\t\t"
    ));
    Ok(out)
}

/// The list branch of upload.php between admin-header.php and
/// admin-footer.php.
pub(crate) fn render(
    ctx: &mut Ctx,
    admin: &mut Admin,
    table: &Table,
    message: Option<&str>,
) -> Result<String> {
    let mut out = String::from(
        "\n<div class=\"wrap\">\n<h1 class=\"wp-heading-inline\">Media Library</h1>\n\n",
    );
    if admin.can(ctx, "upload_files")? {
        let new = lossy(&login::admin_url(ctx, "media-new.php", "admin")?);
        out.push_str(&format!(
            "\t<a href=\"{new}\" class=\"page-title-action\">Add Media File</a>\n\t\t\t\t\t\t"
        ));
    }
    if arg(&table.args, "s").is_some_and(|s| !s.is_empty()) {
        require_unhooked(ctx, "get_search_query")?;
        out.push_str(&format!(
            "<span class=\"subtitle\">Search results for: <strong>{}</strong></span>",
            esc_attr(ctx, &table.search)?
        ));
    }
    out.push_str("\n<hr class=\"wp-header-end\">\n\n");
    if let Some(message) = message {
        out.push_str(&super::upload::notice(message));
    }
    out.push_str("\n<form id=\"posts-filter\" method=\"get\">\n\n");
    out.push_str(&views(ctx, table)?);
    out.push('\n');
    // display().
    out.push_str(&tablenav(ctx, table, "top")?);
    out.push_str(&format!("<h2 class='screen-reader-text'>Media items list</h2><table class=\"wp-list-table widefat fixed striped table-view-list media\">\n\t\t{}\t<thead>\n\t<tr>\n\t\t", table_description_html(&columns(table), current_sort(table))));
    out.push_str(&column_headers_html(
        ctx,
        &columns(table),
        current_sort(table),
        1,
    )?);
    out.push_str("\t</tr>\n\t</thead>\n\n\t<tbody id=\"the-list\"\n\t\t\t\t>\n\t\t");
    if table.posts.is_empty() {
        let message = if table.is_trash {
            "No media files found in Trash."
        } else {
            "No media files found."
        };
        out.push_str(&format!(
            "<tr class=\"no-items\"><td class=\"colspanchange\" colspan=\"{}\">{message}</td></tr>",
            columns(table).len()
        ));
    } else {
        for post in &table.posts {
            // Rows whose trash state differs from the view are skipped.
            let trashed = field(post, "post_status") == b"trash";
            if trashed != table.is_trash {
                continue;
            }
            out.push_str(&row(ctx, admin, table, post)?);
        }
    }
    out.push_str("\t</tbody>\n\n\t<tfoot>\n\t<tr>\n\t\t");
    out.push_str(&column_headers_html(
        ctx,
        &columns(table),
        current_sort(table),
        2,
    )?);
    out.push_str("\t</tr>\n\t</tfoot>\n\n</table>\n\t\t");
    if !table.posts.is_empty() {
        out.push_str(&tablenav(ctx, table, "bottom")?);
    }
    // find_posts_div().
    let ajax_nonce = nonce(ctx, "find-posts")?;
    out.push_str(&format!("\n<div id=\"ajax-response\"></div>\n\t<div id=\"find-posts\" class=\"find-box\" style=\"display: none;\">\n\t\t<div id=\"find-posts-head\" class=\"find-box-head\">\n\t\t\tAttach to existing content\t\t\t<button type=\"button\" id=\"find-posts-close\"><span class=\"screen-reader-text\">\n\t\t\t\tClose media attachment panel\t\t\t</span></button>\n\t\t</div>\n\t\t<div class=\"find-box-inside\">\n\t\t\t<div class=\"find-box-search\">\n\t\t\t\t\t\t\t\t<input type=\"hidden\" name=\"affected\" id=\"affected\" value=\"\" />\n\t\t\t\t<input type=\"hidden\" id=\"_ajax_nonce\" name=\"_ajax_nonce\" value=\"{ajax_nonce}\" />\t\t\t\t<label class=\"screen-reader-text\" for=\"find-posts-input\">\n\t\t\t\t\tSearch\t\t\t\t</label>\n\t\t\t\t<input type=\"text\" id=\"find-posts-input\" name=\"ps\" value=\"\" />\n\t\t\t\t<span class=\"spinner\"></span>\n\t\t\t\t<input type=\"button\" id=\"find-posts-search\" value=\"Search\" class=\"button\" />\n\t\t\t\t<div class=\"clear\"></div>\n\t\t\t</div>\n\t\t\t<div id=\"find-posts-response\"></div>\n\t\t</div>\n\t\t<div class=\"find-box-buttons\">\n\t\t\t<input type=\"submit\" name=\"find-posts-submit\" id=\"find-posts-submit\" class=\"button button-primary alignright\" value=\"Select\"  />\t\t\t<div class=\"clear\"></div>\n\t\t</div>\n\t</div>\n\t</form>\n</div>\n\n"));
    Ok(out)
}
