//! wp-admin/edit-comments.php without a bulk action: WP_Comments_List_Table
//! (views, search box, tablenav, rows with their row actions), the inline
//! reply form (wp_comment_reply) and the trash/spam undo notices.
use super::page::{Admin, esc_attr, esc_html, esc_url, lossy, nonce, option_bytes};
use super::profile::nonce_field;
use super::{Result, require_unhooked};
use crate::Ctx;
use wprs_php::Value;
use wprs_query::{QueryContext as _, Row};

const COMMENT_REPLY: &str = include_str!("../templates/comment_reply_table.html");

fn field(row: &Row, name: &str) -> Vec<u8> {
    row.iter()
        .find(|(column, _)| column == name)
        .and_then(|(_, value)| value.clone())
        .unwrap_or_default()
}
fn int(bytes: &[u8]) -> i64 {
    Value::String(bytes.to_vec()).to_int()
}
fn theme(error: wprs_theme::ThemeError) -> String {
    error.to_string()
}
fn can(ctx: &mut Ctx, cap: &str, args: &[Value]) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), args).map_err(|e| e.to_string())
}

/// number_format_i18n() for the default locale.
fn number(n: i64) -> String {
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

pub struct CommentsTable {
    comments: Vec<Row>,
    extra: Vec<Row>,
    pending: Vec<(i64, i64)>,
    total_items: i64,
    total_pages: i64,
    per_page: i64,
    pagenum: i64,
    counts: (i64, i64, i64, i64, i64),
    mine: i64,
    types: Vec<(&'static str, &'static str)>,
    /// The global $comment_status.
    status: &'static str,
    /// The global $post_id and its post row.
    post: Option<(i64, Row)>,
    search: String,
    comment_type: String,
    orderby: Option<&'static str>,
    order_asc: bool,
    notices: String,
}

const STATUSES: [&str; 6] = ["all", "mine", "moderated", "approved", "spam", "trash"];

/// The request arguments the screen accepts.
struct Query {
    /// $comment_status.
    status: &'static str,
    user: Option<i64>,
    /// The global $post_id: absint( $_REQUEST['p'] ).
    post: i64,
    paged: i64,
    search: String,
    comment_type: String,
    orderby: Option<&'static str>,
    order_asc: bool,
    /// The notice arguments that are present, as (key, value).
    notices: Vec<(&'static str, Vec<u8>)>,
}

const NOTICE_KEYS: [&str; 10] = [
    "approved",
    "deleted",
    "trashed",
    "untrashed",
    "spammed",
    "unspammed",
    "same",
    "ids",
    "error",
    "unapproved",
];

fn sql_escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\\\\\"),
            '\'' => out.push_str("\\'"),
            '%' => out.push_str("\\%"),
            '_' => out.push_str("\\_"),
            '\0' => {}
            c => out.push(c),
        }
    }
    out
}

fn check_query(query: &str) -> Query {
    let parsed = wprs_php::functions::parse_str_arrays(query.as_bytes());
    let mut status: Option<Vec<u8>> = None;
    let mut user: Option<Vec<u8>> = None;
    let mut post: Option<Vec<u8>> = None;
    let mut paged: i64 = 1;
    let mut search = String::new();
    let mut comment_type = String::new();
    let mut orderby: Option<&'static str> = None;
    let mut order_asc = false;
    let mut notices: Vec<(&'static str, Vec<u8>)> = Vec::new();
    for (key, value) in parsed.iter() {
        let (wprs_php::Key::String(k), Value::String(v)) = (key, value) else {
            continue;
        };
        let key_str = std::str::from_utf8(k).unwrap_or("");
        match key_str {
            "comment_status" => status = Some(v.clone()),
            "user_id" => user = Some(v.clone()),
            "p" => post = Some(v.clone()),
            "s" => search = lossy(v).trim().to_string(),
            "comment_type" => {
                let t = lossy(v).trim().to_string();
                if matches!(t.as_str(), "all" | "note" | "reaction") {
                    comment_type.clear();
                } else if t
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                {
                    comment_type = t;
                }
            }
            "orderby" => {
                orderby = match lossy(v).as_str() {
                    "comment_author" => Some("comment_author"),
                    "comment_post_ID" => Some("comment_post_ID"),
                    "comment_date" | "comment_date_gmt" => Some("comment_date_gmt"),
                    "comment_author_email" => Some("comment_author_email"),
                    "comment_author_url" => Some("comment_author_url"),
                    "comment_author_IP" => Some("comment_author_IP"),
                    "comment_ID" => Some("comment_ID"),
                    "comment_approved" => Some("comment_approved"),
                    "comment_type" => Some("comment_type"),
                    _ => None,
                };
            }
            "order" => {
                order_asc = lossy(v).eq_ignore_ascii_case("asc");
            }
            "paged" => {
                paged = int(v).max(1);
            }
            _ => {
                if let Some(n) = NOTICE_KEYS.iter().find(|n| **n == key_str) {
                    notices.retain(|(existing, _)| existing != n);
                    notices.push((n, v.clone()));
                }
            }
        }
    }
    let status = STATUSES
        .iter()
        .find(|s| status.as_deref() == Some(s.as_bytes()))
        .copied()
        .unwrap_or("all");
    let user = user
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(|v| int(v).abs());
    let post = post.as_deref().map_or(0, |v| int(v).abs());
    Query {
        status,
        user,
        post,
        paged,
        search,
        comment_type,
        orderby,
        order_asc,
        notices,
    }
}

/// WP_Comment_Query's 'status' clause for the list table's status map,
/// then post_id, type__not_in, comment_type, search, and user_id.
fn status_where(
    status: &str,
    post: i64,
    user: Option<i64>,
    comment_type: &str,
    search: &str,
) -> String {
    let approved = match status {
        "moderated" => "( comment_approved = '0' )",
        "approved" => "( comment_approved = '1' )",
        "spam" => "( comment_approved = 'spam' )",
        "trash" => "( comment_approved = 'trash' )",
        _ => "( comment_approved = '0' OR comment_approved = '1' )",
    };
    let mut out = approved.to_string();
    if post != 0 {
        out.push_str(&format!(" AND comment_post_ID = {post}"));
    }
    match comment_type {
        "" | "all" => {}
        "comment" => out.push_str(" AND comment_type IN ('', 'comment')"),
        "pings" => out.push_str(" AND comment_type IN ('pingback', 'trackback')"),
        custom => {
            let escaped = super::customize::sql_escape(custom);
            out.push_str(&format!(" AND comment_type = '{escaped}'"));
        }
    }
    out.push_str(" AND comment_type NOT IN ('note', 'reaction')");
    if let Some(user) = user {
        out.push_str(&format!(" AND user_id = {user}"));
    }
    if !search.is_empty() {
        let like = sql_escape_like(search);
        out.push_str(&format!(
            " AND (comment_author LIKE '%{like}%' OR comment_author_email LIKE '%{like}%' OR comment_author_url LIKE '%{like}%' OR comment_author_IP LIKE '%{like}%' OR comment_content LIKE '%{like}%')"
        ));
    }
    out
}

/// wp_html_excerpt( $str, 50, '&hellip;' ).
fn html_excerpt(text: &[u8]) -> Result<String> {
    html_excerpt_len(text, 50)
}

/// wp_html_excerpt( $str, $count, '&hellip;' ).
pub fn html_excerpt_len(text: &[u8], count: usize) -> Result<String> {
    let text = wprs_formatting::text::strip_all_tags::<String>(&Value::String(text.to_vec()), true)
        .map_err(|e| format!("{e:?}"))?;
    let text = lossy(&text);
    let mut excerpt: String = text.chars().take(count).collect();
    if let Some(at) = excerpt.rfind('&') {
        let tail = &excerpt[at + 1..];
        if tail.chars().count() <= 6 && !tail.contains([';', ' ', '\t', '\n', '\r', '\x0b', '\x0c'])
        {
            excerpt.truncate(at);
        }
    }
    if excerpt != text {
        excerpt = format!(
            "{}&hellip;",
            excerpt.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0b'])
        );
    }
    Ok(excerpt)
}

/// The edit-comments.php notices for the moderation results in the query.
fn notices(ctx: &mut Ctx, args: &[(&'static str, Vec<u8>)]) -> Result<String> {
    let get = |key: &str| args.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone());
    let mut out = String::new();
    if let Some(error) = get("error") {
        let message = match int(&error) {
            1 => "Invalid comment ID.",
            2 => "Sorry, you are not allowed to edit comments on this post.",
            _ => "",
        };
        if !message.is_empty() {
            out.push_str(&format!(
                "<div id=\"moderated\" class=\"notice error\"><p>{message}</p></div>"
            ));
        }
    }
    let keys = [
        "approved",
        "deleted",
        "trashed",
        "untrashed",
        "spammed",
        "unspammed",
        "same",
    ];
    if !keys.iter().any(|k| get(k).is_some()) {
        return Ok(out);
    }
    let n = |key: &str| get(key).map_or(0, |v| int(&v));
    let plural = |count: i64, one: &str, many: &str| {
        let form = if count == 1 { one } else { many };
        form.replace("%s", &count.to_string())
    };
    let (approved, deleted, trashed, untrashed, spammed, unspammed, same) = (
        n("approved"),
        n("deleted"),
        n("trashed"),
        n("untrashed"),
        n("spammed"),
        n("unspammed"),
        n("same"),
    );
    if [
        approved, deleted, trashed, untrashed, spammed, unspammed, same,
    ]
    .iter()
    .all(|v| *v <= 0)
    {
        return Ok(out);
    }
    let ids = lossy(&get("ids").unwrap_or_else(|| b"0".to_vec()));
    let mut messages = Vec::new();
    if approved > 0 {
        messages.push(plural(
            approved,
            "%s comment approved.",
            "%s comments approved.",
        ));
    }
    let undo = |ctx: &mut Ctx, action: &str| -> Result<String> {
        // esc_url( wp_nonce_url( ... ) ): add_query_arg() rebuilds the query.
        let value = nonce(ctx, "bulk-comments")?;
        let url = format!("edit-comments.php?doaction=undo&action={action}&ids={ids}");
        let url = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"_wpnonce".to_vec(), Value::String(value.into_bytes()))],
            url.as_bytes(),
        )
        .map_err(|e| e.to_string())?;
        let url = esc_html(ctx, &url)?;
        Ok(format!(
            " <a href=\"{}\">Undo</a><br />",
            esc_url(ctx, url.as_bytes())?
        ))
    };
    if spammed > 0 {
        let link = undo(ctx, "unspam")?;
        messages.push(
            plural(
                spammed,
                "%s comment marked as spam.",
                "%s comments marked as spam.",
            ) + &link,
        );
    }
    if unspammed > 0 {
        messages.push(plural(
            unspammed,
            "%s comment restored from the spam.",
            "%s comments restored from the spam.",
        ));
    }
    if trashed > 0 {
        let link = undo(ctx, "untrash")?;
        messages.push(
            plural(
                trashed,
                "%s comment moved to the Trash.",
                "%s comments moved to the Trash.",
            ) + &link,
        );
    }
    if untrashed > 0 {
        messages.push(plural(
            untrashed,
            "%s comment restored from the Trash.",
            "%s comments restored from the Trash.",
        ));
    }
    if deleted > 0 {
        messages.push(plural(
            deleted,
            "%s comment permanently deleted.",
            "%s comments permanently deleted.",
        ));
    }
    if same > 0
        && let Some(comment) = comment_row(ctx, same)?
    {
        let status = status_name(&field(&comment, "comment_approved"));
        let msg = match status {
            "spam" => "This comment is already marked as spam.",
            "trash" => "This comment is already in the Trash.",
            "approved" => "This comment is already approved.",
            "unapproved" => "This comment is already unapproved.",
            _ => "This comment is already in the requested status.",
        };
        messages.push(msg.to_string());
    }
    if messages.is_empty() {
        return Ok(out);
    }
    out.push_str(&format!(
        "<div id=\"moderated\" class=\"notice is-dismissible updated\"><p>{}</p></div>",
        messages.join("<br />\n")
    ));
    Ok(out)
}

/// edit-comments.php up to admin-header.php. Err(message) is the
/// wp_die() for users without edit_posts.
pub fn prepare(
    ctx: &mut Ctx,
    admin: &mut Admin,
    query: &str,
) -> Result<std::result::Result<CommentsTable, String>> {
    let Query {
        status,
        user,
        post: post_id,
        paged: requested_page,
        search,
        comment_type,
        orderby,
        order_asc,
        notices: notice_args,
    } = check_query(query);
    if !admin.can(ctx, "edit_posts")? {
        return Ok(Err("<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to edit comments.</p>".into()));
    }
    for hook in [
        "comments_list_table_query_args",
        "comments_per_page",
        "edit_comments_per_page",
        "comment_status_links",
        "admin_comment_types_dropdown",
        "restrict_manage_comments",
        "manage_comments_nav",
        "comment_row_actions",
        "manage_edit-comments_columns",
        "manage_comments_custom_column",
        "comment_author",
        "comment_email",
        "comment_edit_pre",
        "comments_clauses",
        "pre_get_comments",
        "the_comments",
        "comments_pre_query",
        "get_comment_date",
        "get_comment_time",
        "get_comment_author_IP",
        "get_edit_post_link",
        "get_comment_metadata",
        "wp_admin_notice_args",
        "wp_admin_notice_markup",
        "wp_admin_notice",
    ] {
        require_unhooked(ctx, hook)?;
    }
    // get_items_per_page( 'edit_comments_per_page' ).
    let stored = super::page::user_option(ctx, ctx.current_user, "edit_comments_per_page")?;
    let per_page = match stored {
        Value::Bool(false) | Value::Null => 20,
        Value::String(s) if s.is_empty() => 20,
        other => {
            let n = other.to_int();
            if n < 1 { 20 } else { n }
        }
    };
    let prefix = ctx.table_prefix();
    let number_wanted = per_page + per_page.min(8);
    let where_clause = status_where(status, post_id, user, &comment_type, &search);
    let total_items = ctx
        .query_column(&format!(
            "SELECT COUNT(*) FROM {prefix}comments WHERE {where_clause}"
        ))
        .map_err(|e| e.to_string())?
        .first()
        .map_or(0, |n| int(n));
    let total_pages = if per_page > 0 {
        (total_items + per_page - 1) / per_page
    } else {
        0
    };
    let pagenum = if total_pages > 0 {
        requested_page.clamp(1, total_pages)
    } else {
        1
    };
    let offset = (pagenum - 1) * per_page;
    let order_col = orderby.unwrap_or("comment_date_gmt");
    let order_dir = if orderby.is_some() && order_asc {
        "ASC"
    } else {
        "DESC"
    };
    // WP_Comment_Query with an empty orderby: comment_date_gmt only, IDs
    // first, then each comment.
    let ids = ctx
        .query_column(&format!(
            "SELECT {prefix}comments.comment_ID FROM {prefix}comments WHERE {where_clause} ORDER BY {prefix}comments.{order_col} {order_dir} LIMIT {offset},{number_wanted}"
        ))
        .map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    for id in ids {
        if let Some(row) = comment_row(ctx, int(&id))? {
            rows.push(row);
        }
    }
    let split = rows
        .len()
        .min(usize::try_from(per_page).unwrap_or(usize::MAX));
    let (comments, extra) = (rows[..split].to_vec(), rows[split..].to_vec());
    let mut post_ids: Vec<i64> = Vec::new();
    for row in &rows {
        let id = int(&field(row, "comment_post_ID"));
        if !post_ids.contains(&id) {
            post_ids.push(id);
        }
    }
    let pending = pending_counts(ctx, &post_ids)?;
    let counts = super::dashboard::post_comment_counts(ctx, post_id)?;
    let post = if post_id != 0 {
        let prefix = ctx.table_prefix();
        if let Some(row) = ctx
            .query_rows(&format!("SELECT * FROM {prefix}posts WHERE ID = {post_id}"))
            .map_err(|e| e.to_string())?
            .into_iter()
            .next()
        {
            if !can(ctx, "edit_post", &[Value::Int(post_id)])? {
                return Ok(Err(
                    "Sorry, you are not allowed to edit comments on this post.".into(),
                ));
            }
            // wp_admin_bar_edit_menu() on edit-comments with a $post_id.
            if let Some(ty) = super::editor::editor_type(&field(&row, "post_type")) {
                admin.toolbar_edit_node = super::editor::toolbar_edit_node(ctx, ty, &row)?;
            }
            Some((post_id, row))
        } else {
            None
        }
    } else {
        None
    };
    let notices = notices(ctx, &notice_args)?;
    let mine = ctx
        .query_column(&format!(
            "SELECT COUNT(*) FROM {prefix}comments WHERE {}",
            status_where("all", post_id, Some(ctx.current_user as i64), "", "")
        ))
        .map_err(|e| e.to_string())?
        .first()
        .map_or(0, |n| int(n));
    let mut types = Vec::new();
    for (kind, label, sql) in [
        ("comment", "Comments", "('', 'comment')"),
        ("pings", "Pings", "('pingback', 'trackback')"),
    ] {
        let found = ctx
            .query_column(&format!(
                "SELECT COUNT(*) FROM {prefix}comments WHERE ( comment_approved = '0' OR comment_approved = '1' ) AND comment_type IN {sql} AND comment_type NOT IN ('note', 'reaction')"
            ))
            .map_err(|e| e.to_string())?
            .first()
            .map_or(0, |n| int(n));
        if found > 0 {
            types.push((kind, label));
        }
    }
    // Title, help tabs, screen reader headings, the per_page screen option.
    let moderated = counts.1;
    admin.title = match &post {
        Some((_, row)) => {
            let title = draft_or_post_title(ctx, row)?;
            if moderated > 0 {
                format!("Comments ({}) on &#8220;{title}&#8221;", number(moderated))
            } else {
                format!("Comments on &#8220;{title}&#8221;")
            }
        }
        None if moderated > 0 => format!("Comments ({})", number(moderated)),
        None => "Comments".into(),
    };
    admin.parent_file = "edit-comments.php".into();
    admin.submenu_file = Some("edit-comments.php".into());
    for (id, title, content) in HELP {
        admin
            .screen
            .add_help((id.into(), title.into(), content.into()));
    }
    admin.screen.set_help_sidebar(HELP_SIDEBAR.into());
    admin.enqueue_script("admin-comments")?;
    // enqueue_comment_hotkeys_js(): only the string 'true' turns them on.
    if matches!(
        super::page::user_option(ctx, ctx.current_user, "comment_shortcuts")?,
        Value::String(ref s) if s == b"true"
    ) {
        let _ = admin.enqueue_script("jquery-table-hotkeys");
    }
    admin.list_tables += 1;
    Ok(Ok(CommentsTable {
        comments,
        extra,
        pending,
        total_items,
        total_pages,
        per_page,
        pagenum,
        counts,
        mine,
        types,
        status,
        post,
        search,
        comment_type,
        orderby,
        order_asc,
        notices,
    }))
}

const HELP: [(&str, &str, &str); 2] = [
    (
        "overview",
        "Overview",
        "<p>You can manage comments made on your site similar to the way you manage posts and other content. This screen is customizable in the same ways as other management screens, and you can act on comments using the on-hover action links or the bulk actions.</p>",
    ),
    (
        "moderating-comments",
        "Moderating Comments",
        "<p>A red bar on the left means the comment is waiting for you to moderate it.</p><p>In the <strong>Author</strong> column, in addition to the author&#8217;s name, email address, and site URL, the commenter&#8217;s IP address is shown. Clicking on this link will show you all the comments made from this IP address.</p><p>In the <strong>Comment</strong> column, hovering over any comment gives you options to approve, reply (and approve), quick edit, edit, spam mark, or trash that comment.</p><p>In the <strong>In response to</strong> column, there are three elements. The text is the name of the post that inspired the comment, and links to the post editor for that entry. The View Post link leads to that post on your live site. The small bubble with the number in it shows the number of approved comments that post has received. If there are pending comments, a red notification circle with the number of pending comments is displayed. Clicking the notification circle will filter the comments screen to show only pending comments on that post.</p><p>In the <strong>Submitted on</strong> column, the date and time the comment was left on your site appears. Clicking on the date/time link will take you to that comment on your live site.</p><p>Many people take advantage of keyboard shortcuts to moderate their comments more quickly. Use the link to the side to learn more.</p>",
    ),
];

const HELP_SIDEBAR: &str = "<p><strong>For more information:</strong></p><p><a href=\"https://wordpress.org/documentation/article/comments-screen/\">Documentation on Comments</a></p><p><a href=\"https://wordpress.org/documentation/article/understand-comment-spam/\">Documentation on Comment Spam</a></p><p><a href=\"https://wordpress.org/documentation/article/keyboard-shortcuts-classic-editor/#keyboard-shortcuts-for-comments\">Documentation on Keyboard Shortcuts</a></p><p><a href=\"https://wordpress.org/support/forums/\">Support forums</a></p>";

/// get_pending_comments_num( $post_ids ).
fn pending_counts(ctx: &mut Ctx, ids: &[i64]) -> Result<Vec<(i64, i64)>> {
    let mut out: Vec<(i64, i64)> = ids.iter().map(|id| (*id, 0)).collect();
    if ids.is_empty() {
        return Ok(out);
    }
    let prefix = ctx.table_prefix();
    let list: Vec<String> = ids.iter().map(i64::to_string).collect();
    let rows = ctx
        .query_rows(&format!("SELECT comment_post_ID, COUNT(comment_ID) as num_comments FROM {prefix}comments WHERE comment_post_ID IN ( '{}' ) AND comment_approved = '0' AND comment_type NOT IN ('note', 'reaction') GROUP BY comment_post_ID", list.join("', '")))
        .map_err(|e| e.to_string())?;
    for row in rows {
        let id = int(&field(&row, "comment_post_ID"));
        let n = int(&field(&row, "num_comments"));
        if let Some(slot) = out.iter_mut().find(|(p, _)| *p == id) {
            slot.1 = n;
        }
    }
    Ok(out)
}

/// The screen options: the hidable columns, per page and the view mode.
pub fn screen_options(table: &CommentsTable) -> String {
    let response = if table.post.is_none() {
        "<label><input class=\"hide-column-tog\" name=\"response-hide\" type=\"checkbox\" id=\"response-hide\" value=\"response\" checked='checked' />In response to</label>\n"
    } else {
        ""
    };
    format!(
        "\t\t<fieldset class=\"metabox-prefs\">\n\t\t<legend>Columns</legend>\n\t\t<label><input class=\"hide-column-tog\" name=\"author-hide\" type=\"checkbox\" id=\"author-hide\" value=\"author\" checked='checked' />Author</label>\n{response}<label><input class=\"hide-column-tog\" name=\"date-hide\" type=\"checkbox\" id=\"date-hide\" value=\"date\" checked='checked' />Submitted on</label>\n\t\t</fieldset>\n\t\t\t\t<fieldset class=\"screen-options\">\n\t\t<legend>Pagination</legend>\n\t\t\t\t\t\t\t<label for=\"edit_comments_per_page\">Number of items per page:</label>\n\t\t\t\t<input type=\"number\" step=\"1\" min=\"1\" max=\"999\" class=\"screen-per-page small-text\" name=\"wp_screen_options[value]\"\n\t\t\t\t\tid=\"edit_comments_per_page\"\n\t\t\t\t\tvalue=\"{}\" />\n\t\t\t\t\t\t\t<input type=\"hidden\" name=\"wp_screen_options[option]\" value=\"edit_comments_per_page\" />\n\t\t</fieldset>\n\t\t\t\t<fieldset class=\"metabox-prefs view-mode\">\n\t\t\t<legend>View mode</legend>\n\t\t\t<label for=\"list-view-mode\">\n\t\t\t\t<input id=\"list-view-mode\" type=\"radio\" name=\"mode\" value=\"list\"  checked='checked' />\n\t\t\t\tCompact view\t\t\t</label>\n\t\t\t<label for=\"excerpt-view-mode\">\n\t\t\t\t<input id=\"excerpt-view-mode\" type=\"radio\" name=\"mode\" value=\"excerpt\"  />\n\t\t\t\tExtended view\t\t\t</label>\n\t\t</fieldset>\n\t\t<p class=\"submit\"><input type=\"submit\" name=\"screen-options-apply\" id=\"screen-options-apply\" class=\"button button-primary\" value=\"Apply\"  /></p>",
        table.per_page
    )
}

fn views(ctx: &mut Ctx, table: &CommentsTable) -> Result<String> {
    let (approved, moderated, spam, trash, all) = table.counts;
    let user = ctx.current_user;
    let rows = [
        ("all", "All", all, "all"),
        ("mine", "Mine", table.mine, "mine"),
        ("moderated", "Pending", moderated, "pending"),
        ("approved", "Approved", approved, "approved"),
        ("spam", "Spam", spam, "spam"),
        ("trash", "Trash", trash, "trash"),
    ];
    let add = wprs_formatting::query_arg::add_query_arg;
    let arg = |k: &str, v: Value| vec![(k.as_bytes().to_vec(), v)];
    let mut link = crate::login::admin_url(ctx, "edit-comments.php", "admin")?;
    let mut items = Vec::new();
    for (status, label, n, class) in rows {
        let user_arg = if status == "mine" {
            Value::String(user.to_string().into_bytes())
        } else {
            Value::Bool(false)
        };
        link = add(ctx, &arg("user_id", user_arg), &link).map_err(|e| e.to_string())?;
        link = add(
            ctx,
            &arg("comment_status", Value::String(status.as_bytes().to_vec())),
            &link,
        )
        .map_err(|e| e.to_string())?;
        if let Some((post, _)) = &table.post {
            link = add(ctx, &arg("p", Value::Int(*post)), &link).map_err(|e| e.to_string())?;
        }
        let url = esc_url(ctx, &link)?;
        let current = if status == table.status {
            " class=\"current\" aria-current=\"page\""
        } else {
            ""
        };
        items.push(format!("\t<li class='{status}'><a href=\"{url}\"{current}>{label} <span class=\"count\">(<span class=\"{class}-count\">{}</span>)</span></a>", number(n)));
    }
    Ok(format!(
        "<h2 class='screen-reader-text'>Filter comments list</h2><ul class='subsubsub'>\n{}</li>\n</ul>\n",
        items.join(" |</li>\n")
    ))
}

/// _draft_or_post_title().
fn draft_or_post_title(ctx: &mut Ctx, post: &Row) -> Result<String> {
    let title = wprs_feeds::content::get_the_title(ctx, post).map_err(|e| e.to_string())?;
    let title = if title.is_empty() {
        b"(no title)".to_vec()
    } else {
        title
    };
    let title = esc_html(ctx, &title)?;
    html_excerpt(title.as_bytes())
}

/// get_bulk_actions() for a status (EMPTY_TRASH_DAYS is set).
fn bulk_actions(status: &str) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    if matches!(status, "all" | "approved") {
        out.push(("unapprove", "Unapprove"));
    }
    if matches!(status, "all" | "moderated") {
        out.push(("approve", "Approve"));
    }
    if matches!(status, "all" | "moderated" | "approved" | "trash") {
        out.push(("spam", "Mark as spam"));
    }
    if status == "trash" {
        out.push(("untrash", "Restore"));
    } else if status == "spam" {
        out.push(("unspam", "Not spam"));
    }
    if matches!(status, "trash" | "spam") {
        out.push(("delete", "Delete permanently"));
    } else {
        out.push(("trash", "Move to Trash"));
    }
    out
}

fn tablenav(ctx: &mut Ctx, table: &CommentsTable, which: &str) -> Result<String> {
    let mut out = String::new();
    if which == "top" {
        out.push_str(&nonce_field(ctx, "bulk-comments", "_wpnonce")?);
    }
    out.push_str(&format!("\t<div class=\"tablenav {which}\">\n\n"));
    let visibility = if table.comments.is_empty() {
        " hidden"
    } else {
        ""
    };
    out.push_str(&format!(
        "\t\t\t\t<div class=\"alignleft actions bulkactions{visibility}\">\n\t\t\t"
    ));
    if can(ctx, "moderate_comments", &[])? {
        let (suffix, name, id) = if which == "top" {
            ("top", "action", "doaction")
        } else {
            ("bottom", "action2", "doaction2")
        };
        out.push_str(&format!("<label for=\"bulk-action-selector-{suffix}\" class=\"screen-reader-text\">Select bulk action</label><select name=\"{name}\" id=\"bulk-action-selector-{suffix}\">\n<option value=\"-1\">Bulk actions</option>\n"));
        for (value, label) in bulk_actions(table.status) {
            out.push_str(&format!("\t<option value=\"{value}\">{label}</option>\n"));
        }
        out.push_str(&format!("</select>\n<input type=\"submit\" name=\"bulk_action\" id=\"{id}\" class=\"button action button-compact\" value=\"Apply\"  />\n"));
    }
    out.push_str("\t\t</div>\n\t\t");
    out.push_str("<div class=\"alignleft actions\">");
    if which == "top" && (!table.comments.is_empty() || !table.comment_type.is_empty()) {
        out.push_str("<label class=\"screen-reader-text\" for=\"filter-by-comment-type\">Filter by comment type</label><select id=\"filter-by-comment-type\" name=\"comment_type\">\t<option value=''>All comment types</option>");
        for (kind, label) in &table.types {
            let sel = if table.comment_type == *kind {
                " selected='selected'"
            } else {
                ""
            };
            out.push_str(&format!("\t<option value='{kind}'{sel}>{label}</option>\n"));
        }
        out.push_str("</select><input type=\"submit\" name=\"filter_action\" id=\"post-query-submit\" class=\"button button-compact\" value=\"Filter\"  />");
    }
    if matches!(table.status, "spam" | "trash")
        && !table.comments.is_empty()
        && can(ctx, "moderate_comments", &[])?
    {
        out.push_str(&nonce_field(ctx, "bulk-destroy", "_destroy_nonce")?);
        let title = if table.status == "spam" {
            "Empty Spam"
        } else {
            "Empty Trash"
        };
        out.push_str(&format!("<input type=\"submit\" name=\"delete_all\" id=\"delete_all\" class=\"button apply\" value=\"{title}\"  />"));
    }
    out.push_str("</div>");
    out.push_str(&super::edit::pagination_html(
        ctx,
        (table.total_items, table.total_pages, table.pagenum),
        "Comments list navigation",
        which,
    )?);
    out.push_str("\n\t\t<br class=\"clear\" />\n\t</div>\n\t\t");
    Ok(out)
}

fn column_headers(ctx: &mut Ctx, table: &CommentsTable, n: u32) -> Result<String> {
    // The current URL without paged; each sortable header adds its orderby.
    let site = option_bytes(ctx, "siteurl")?;
    let origin_end = site
        .iter()
        .enumerate()
        .skip(8)
        .find(|(_, b)| **b == b'/')
        .map_or(site.len(), |(at, _)| at);
    let current = [&site[..origin_end], ctx.request_uri.as_slice()].concat();
    let current = wprs_formatting::query_arg::add_query_arg(
        ctx,
        &[(b"paged".to_vec(), Value::Bool(false))],
        &current,
    )
    .map_err(|e| e.to_string())?;
    let mut links = Vec::new();
    for col_orderby in ["comment_author", "comment_post_ID", "comment_date"] {
        let is_current = match (table.orderby, col_orderby) {
            (Some("comment_date_gmt"), "comment_date") => true,
            (Some(active), col) => active == col,
            _ => false,
        };
        let next_order = if is_current && table.order_asc {
            "desc"
        } else {
            "asc"
        };
        let link = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[
                (
                    b"orderby".to_vec(),
                    Value::String(col_orderby.as_bytes().to_vec()),
                ),
                (
                    b"order".to_vec(),
                    Value::String(next_order.as_bytes().to_vec()),
                ),
            ],
            &current,
        )
        .map_err(|e| e.to_string())?;
        links.push((col_orderby, is_current, next_order, esc_url(ctx, &link)?));
    }
    let id = |key: &str| {
        if n == 1 {
            format!("id='{key}'")
        } else {
            String::new()
        }
    };
    let sortable = |key: &str, orderby: &str, label: &str, abbr: Option<&str>| {
        let abbr = abbr.map_or(String::new(), |a| format!("   abbr=\"{a}\""));
        let space = if abbr.is_empty() { "  " } else { "" };
        let (_, is_current, next_order, href) = links
            .iter()
            .find(|(o, _, _, _)| *o == orderby)
            .map_or(("", false, "asc", ""), |(o, c, nx, l)| {
                (*o, *c, *nx, l.as_str())
            });
        let (sort_class, aria, sr_text) = if is_current {
            if table.order_asc {
                ("sorted asc", " aria-sort=\"ascending\"", "Sort descending.")
            } else {
                (
                    "sorted desc",
                    " aria-sort=\"descending\"",
                    "Sort ascending.",
                )
            }
        } else {
            let _ = next_order;
            ("sortable desc", "", "Sort ascending.")
        };
        format!(
            "<th scope=\"col\" {} class='manage-column column-{key} {sort_class}' {space}{abbr}{aria}><a href=\"{href}\"><span>{label}</span><span class=\"sorting-indicators\"><span class=\"sorting-indicator asc\" aria-hidden=\"true\"></span><span class=\"sorting-indicator desc\" aria-hidden=\"true\"></span></span> <span class=\"screen-reader-text\">{sr_text}</span></a></th>",
            id(key),
        )
    };
    let mut out = format!(
        "<td  {} class='manage-column column-cb check-column'  ><input id=\"cb-select-all-{n}\" type=\"checkbox\" />\n\t\t\t<label for=\"cb-select-all-{n}\"><span class=\"screen-reader-text\">Select All</span></label></td>",
        id("cb")
    );
    out.push_str(&sortable(
        "author",
        "comment_author",
        "Author",
        Some("Author"),
    ));
    out.push_str(&format!(
        "<th scope=\"col\" {} class='manage-column column-comment column-primary'  >Comment</th>",
        id("comment")
    ));
    if table.post.is_none() {
        out.push_str(&sortable(
            "response",
            "comment_post_ID",
            "In response to",
            Some("In Response To"),
        ));
    }
    out.push_str(&sortable("date", "comment_date", "Submitted on", None));
    Ok(out)
}

pub fn render(ctx: &mut Ctx, admin: &mut Admin, table: &CommentsTable) -> Result<String> {
    let mut out = String::from("<div class=\"wrap\">\n<h1 class=\"wp-heading-inline\">\n");
    let mut view_link = String::new();
    if let Some((id, post)) = &table.post {
        let site = lossy(&option_bytes(ctx, "siteurl")?);
        let title = draft_or_post_title(ctx, post)?;
        out.push_str(&format!(
            "Comments on &#8220;<a href=\"{site}/wp-admin/post.php?post={id}&amp;action=edit\">{title}</a>&#8221;"
        ));
        let view = match field(post, "post_type").as_slice() {
            b"page" => "View Page",
            b"attachment" => "View Attachment",
            _ => "View Post",
        };
        let permalink = wprs_feeds::content::get_permalink(ctx, post).map_err(|e| e.to_string())?;
        view_link = format!(
            "<a href=\"{}\" class=\"comments-view-item-link\">{view}</a>",
            lossy(&permalink)
        );
    } else {
        out.push_str("Comments");
    }
    let search_subtitle = if table.search.is_empty() {
        String::new()
    } else {
        format!(
            "\n<span class=\"subtitle\">Search results for: <strong>{}</strong></span>",
            esc_html(ctx, table.search.as_bytes())?
        )
    };
    out.push_str(&format!(
        "</h1>{search_subtitle}\n\n{view_link}\n<hr class=\"wp-header-end\">\n\n{}\n",
        table.notices
    ));
    out.push_str(&views(ctx, table)?);
    out.push_str("<form id=\"comments-form\" method=\"get\">\n");
    out.push('\n');
    if !table.comments.is_empty() || !table.search.is_empty() {
        let search_attr = esc_attr(ctx, table.search.as_bytes())?;
        out.push_str(&format!("<p class=\"search-box\">\n\t<label class=\"screen-reader-text\" for=\"comment-search-input\">Search Comments:</label>\n\t<input type=\"search\" id=\"comment-search-input\" name=\"s\" value=\"{search_attr}\" />\n\t\t<input type=\"submit\" id=\"search-submit\" class=\"button button-compact\" value=\"Search Comments\"  /></p>\n\t\t"));
    }
    out.push('\n');
    let now = chrono::DateTime::from_timestamp(wprs_auth::cookie::AuthContext::now(ctx), 0)
        .ok_or("timestamp out of range")?;
    out.push_str(&format!("{}<input type=\"hidden\" name=\"comment_status\" value=\"{}\" />\n<input type=\"hidden\" name=\"pagegen_timestamp\" value=\"{}\" />\n\n<input type=\"hidden\" name=\"_total\" value=\"{}\" />\n<input type=\"hidden\" name=\"_per_page\" value=\"{}\" />\n<input type=\"hidden\" name=\"_page\" value=\"{}\" />\n\n\n", table.post.as_ref().map_or(String::new(), |(id, _)| format!("<input type=\"hidden\" name=\"p\" value=\"{id}\" />\n")), table.status, now.format("%Y-%m-%d %H:%M:%S"), table.total_items, table.per_page, table.pagenum));
    // display(): the fetch-list nonce, then the top tablenav with items.
    out.push_str(&nonce_field(
        ctx,
        "fetch-list-WP_Comments_List_Table",
        "_ajax_fetch_list_nonce",
    )?);
    if !table.comments.is_empty() {
        out.push_str(&tablenav(ctx, table, "top")?);
    }
    out.push_str("<h2 class='screen-reader-text'>Comments list</h2><table class=\"wp-list-table widefat fixed striped table-view-list comments\">\n\t\t<caption class=\"screen-reader-text\">Ordered by Comment Date, descending.</caption>\t<thead>\n\t<tr>\n\t\t");
    out.push_str(&column_headers(ctx, table, 1)?);
    out.push_str("\t</tr>\n\t</thead>\n\n\t<tbody id=\"the-comment-list\" data-wp-lists=\"list:comment\">\n\t\t");
    out.push_str(&rows(ctx, table, &table.comments)?);
    out.push_str("\t</tbody>\n\n\t<tbody id=\"the-extra-comment-list\" data-wp-lists=\"list:comment\" style=\"display: none;\">\n\t\t");
    out.push_str(&rows(ctx, table, &table.extra)?);
    out.push_str("\t</tbody>\n\n\t<tfoot>\n\t<tr>\n\t\t");
    out.push_str(&column_headers(ctx, table, 2)?);
    out.push_str("\t</tr>\n\t</tfoot>\n\n</table>\n\t\t");
    if !table.comments.is_empty() {
        out.push_str(&tablenav(ctx, table, "bottom")?);
    }
    out.push_str("</form>\n</div>\n\n<div id=\"ajax-response\"></div>\n\n");
    out.push_str(&comment_reply(ctx, admin, table)?);
    Ok(out)
}

/// wp_comment_reply( '-1', true, 'detail' ) and wp_comment_trashnotice().
fn comment_reply(ctx: &mut Ctx, admin: &mut Admin, table: &CommentsTable) -> Result<String> {
    admin.editor_used = true;
    admin.enqueue_script("quicktags")?;
    admin.enqueue_script("wplink")?;
    admin.enqueue_script("jquery-ui-autocomplete")?;
    let mut out = super::dashboard::fill(ctx, COMMENT_REPLY)?;
    let unfiltered = if admin.can(ctx, "unfiltered_html")? {
        let value = nonce(ctx, "unfiltered-html-comment")?;
        format!(
            "<input type=\"hidden\" id=\"_wp_unfiltered_html_comment\" name=\"_wp_unfiltered_html_comment\" value=\"{value}\" />"
        )
    } else {
        String::new()
    };
    out = out.replace("{unfiltered}", &unfiltered);
    out = out.replace("{colspan}", if table.post.is_some() { "4" } else { "5" });
    Ok(out)
}

fn rows(ctx: &mut Ctx, table: &CommentsTable, comments: &[Row]) -> Result<String> {
    if comments.is_empty() {
        let message = match table.status {
            "moderated" => "No comments awaiting moderation.",
            "trash" => "No comments found in Trash.",
            _ => "No comments found.",
        };
        return Ok(format!(
            "<tr class=\"no-items\"><td class=\"colspanchange\" colspan=\"{}\">{message}</td></tr>",
            if table.post.is_some() { 4 } else { 5 }
        ));
    }
    let mut out = String::new();
    for comment in comments {
        out.push_str(&row(ctx, table, comment)?);
    }
    Ok(out)
}

/// wp_get_comment_status().
fn status_name(approved: &[u8]) -> &'static str {
    match approved {
        b"1" => "approved",
        b"0" => "unapproved",
        b"spam" => "spam",
        b"trash" => "trash",
        _ => "",
    }
}

fn row(ctx: &mut Ctx, table: &CommentsTable, comment: &Row) -> Result<String> {
    row_inner(
        ctx,
        comment,
        table.status,
        table.post.is_some(),
        false,
        false,
        &table.pending,
    )
}

/// WP_Comments_List_Table::single_row() or WP_Post_Comments_List_Table::single_row()
/// for admin-ajax.php (`get-comments`, `replyto-comment`, `edit-comment`).
pub fn single_row_ajax(
    ctx: &mut Ctx,
    comment: &Row,
    post_comments_table: bool,
    status: &'static str,
) -> Result<String> {
    let pending = if post_comments_table {
        Vec::new()
    } else {
        let post_id = int(&field(comment, "comment_post_ID"));
        if post_id > 0 {
            let (_, moderated, _, _, _) = super::dashboard::post_comment_counts(ctx, post_id)?;
            vec![(post_id, moderated)]
        } else {
            Vec::new()
        }
    };
    row_inner(
        ctx,
        comment,
        status,
        false,
        post_comments_table,
        true,
        &pending,
    )
}

fn row_inner(
    ctx: &mut Ctx,
    comment: &Row,
    table_status: &'static str,
    hide_response: bool,
    post_comments_table: bool,
    doing_ajax: bool,
    pending: &[(i64, i64)],
) -> Result<String> {
    let id = int(&field(comment, "comment_ID"));
    let post_id = int(&field(comment, "comment_post_ID"));
    let post = if post_id > 0 {
        let prefix = ctx.table_prefix();
        ctx.query_rows(&format!("SELECT * FROM {prefix}posts WHERE ID = {post_id}"))
            .map_err(|e| e.to_string())?
            .into_iter()
            .next()
    } else {
        None
    };
    let edit_cap = if post.is_some() {
        "edit_post"
    } else {
        "edit_posts"
    };
    // single_row(): no row for comments on posts the user can neither
    // edit nor read.
    if !can(ctx, edit_cap, &[Value::Int(post_id)])?
        && (post
            .as_ref()
            .is_some_and(|p| wprs_feeds::content::post_password_required(ctx, p))
            || !can(ctx, "read_post", &[Value::Int(post_id)])?)
    {
        return Ok(String::new());
    }
    let status = status_name(&field(comment, "comment_approved"));
    let classes = wprs_theme::comments::comment_classes(ctx, comment, Some(status.as_bytes()))
        .map_err(theme)?;
    let classes = lossy(&classes.join(&b' '));
    let user_can = can(ctx, "edit_comment", &[Value::Int(id)])?;
    let mut out = format!("<tr id='comment-{id}' class='{classes}'>");
    // cb (not in WP_Post_Comments_List_Table).
    if !post_comments_table {
        if !user_can {
            out.push_str("<td class=\"check-column\"></td>");
        } else {
            out.push_str(&format!("<td class=\"check-column\">\t\t<input id=\"cb-select-{id}\" type=\"checkbox\" name=\"delete_comments[]\" value=\"{id}\" />\n\t\t<label for=\"cb-select-{id}\">\n\t\t\t<span class=\"screen-reader-text\">\n\t\t\tSelect comment\t\t\t</span>\n\t\t</label>\n\t\t\t</td>"));
        }
    }
    // author.
    let author = author_column(ctx, table_status, comment, user_can)?;
    out.push_str(&format!(
        "<td class='author column-author' data-colname=\"Author\">{author}</td>"
    ));
    // comment (primary).
    out.push_str("<th class='comment column-comment has-row-actions column-primary' data-colname=\"Comment\" scope=\"row\">");
    out.push_str(&format!("<div class=\"comment-author\">{author}</div>"));
    let parent = int(&field(comment, "comment_parent"));
    if parent != 0
        && let Some(parent_row) = comment_row(ctx, parent)?
    {
        let link = wprs_theme::comments::comment_link(ctx, &parent_row).map_err(theme)?;
        let link = esc_url(ctx, &link)?;
        let name = wprs_theme::comments::comment_author(ctx, &parent_row).map_err(theme)?;
        out.push_str(&format!(
            "In reply to <a href=\"{link}\">{}</a>.",
            lossy(&name)
        ));
    }
    let text = wprs_feeds::content::comment_text(
        ctx,
        &field(comment, "comment_content"),
        wprs_theme::comments::comment_value(comment),
    )
    .map_err(|e| e.to_string())?;
    out.push_str(&lossy(&text));
    if user_can {
        let content = lossy(&super::edit::esc_textarea(&field(
            comment,
            "comment_content",
        ))?);
        out.push_str(&format!("\t\t<div id=\"inline-{id}\" class=\"hidden\">\n\t\t\t<textarea class=\"comment\" rows=\"1\" cols=\"1\">{content}</textarea>\n\t\t\t<div class=\"author-email\">{}</div>\n\t\t\t<div class=\"author\">{}</div>\n\t\t\t<div class=\"author-url\">{}</div>\n\t\t\t<div class=\"comment_status\">{}</div>\n\t\t</div>\n\t\t\t",
        esc_html(ctx, &field(comment, "comment_author_email"))?,
        esc_html(ctx, &field(comment, "comment_author"))?,
        esc_url(ctx, &field(comment, "comment_author_url"))?,
        lossy(&field(comment, "comment_approved"))));
        // handle_row_actions() prints nothing without edit_comment.
        out.push_str(&row_actions(
            ctx,
            table_status,
            id,
            post_id,
            status,
            doing_ajax,
        )?);
    }
    out.push_str("</th>");
    if !post_comments_table {
        // response, unless the list is for one post.
        if !hide_response {
            out.push_str("<td class='response column-response' data-colname=\"In response to\">");
            if let Some(post) = &post {
                out.push_str(&response_column(ctx, pending, post)?);
            }
            out.push_str("</td>");
        }
        // date.
        let date = wprs_theme::comments::comment_date(ctx, "Y/m/d", comment).map_err(theme)?;
        let time = wprs_theme::comments::comment_date(ctx, "g:i a", comment).map_err(theme)?;
        let submitted = format!("{} at {}", lossy(&date), lossy(&time));
        out.push_str(
            "<td class='date column-date' data-colname=\"Submitted on\"><div class=\"submitted-on\">",
        );
        if status == "approved" && post_id != 0 {
            let link = wprs_theme::comments::comment_link(ctx, comment).map_err(theme)?;
            out.push_str(&format!(
                "<a href=\"{}\">{submitted}</a>",
                esc_url(ctx, &link)?
            ));
        } else {
            out.push_str(&submitted);
        }
        out.push_str("</div></td>");
    }
    out.push_str("</tr>\n");
    Ok(out)
}

fn comment_row(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!(
            "SELECT * FROM {prefix}comments WHERE comment_ID = {id}"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

/// column_author(): the avatar and name, URL, email and IP.
fn author_column(
    ctx: &mut Ctx,
    table_status: &str,
    comment: &Row,
    user_can: bool,
) -> Result<String> {
    let url = wprs_theme::comments::comment_author_url(ctx, comment).map_err(theme)?;
    let mut display = lossy(&url);
    for prefix in ["https://www.", "http://www.", "https://", "http://"] {
        if display.len() >= prefix.len() && display[..prefix.len()].eq_ignore_ascii_case(prefix) {
            display = display[prefix.len()..].to_string();
            break;
        }
    }
    let display = display.trim_end_matches(['/', '\\']).to_string();
    let display_html = if display.chars().count() > 50 {
        let truncated: String = display.chars().take(49).collect();
        format!("{}&hellip;", esc_html(ctx, truncated.as_bytes())?)
    } else {
        esc_html(ctx, display.as_bytes())?
    };
    let show_avatars = wprs_options::get(ctx, "show_avatars", None)
        .map_err(|e| e.to_string())?
        .to_bool();
    let avatar = if show_avatars {
        lossy(&wprs_theme::comments::get_avatar(ctx, comment, 32, b"", b"").map_err(theme)?)
    } else {
        String::new()
    };
    let name = wprs_theme::comments::comment_author(ctx, comment).map_err(theme)?;
    // comment_author filters: wptexturize, convert_chars, esc_html.
    let name = wprs_formatting::texturize::wptexturize(ctx, &name).map_err(|e| format!("{e:?}"))?;
    let name = wprs_formatting::chars::convert_chars(&name).map_err(|e| format!("{e:?}"))?;
    let name = esc_html(ctx, &name)?;
    let mut out = if avatar.is_empty() {
        format!("<strong>{name}</strong><br />")
    } else {
        format!("<strong>{avatar} {name}</strong><br />")
    };
    if !display.is_empty() {
        out.push_str(&format!(
            "<a href=\"{}\" rel=\"noopener noreferrer\">{display_html}</a><br />",
            esc_url(ctx, &url)?,
        ));
    }
    if !user_can {
        return Ok(out);
    }
    let email = field(comment, "comment_author_email");
    if !email.is_empty() && email != b"@" {
        // antispambot() encodes at random; the decoded text is the address.
        let mailto = esc_url(ctx, &[b"mailto:".as_slice(), &email].concat())?;
        out.push_str(&format!(
            "<a href=\"{mailto}\">{}</a><br />",
            esc_html(ctx, &email)?
        ));
    }
    let ip = field(comment, "comment_author_IP");
    if !ip.is_empty() {
        let base = crate::login::admin_url(ctx, "edit-comments.php", "admin")?;
        let add = wprs_formatting::query_arg::add_query_arg;
        let mut link = add(
            ctx,
            &[
                (b"s".to_vec(), Value::String(ip.clone())),
                (b"mode".to_vec(), Value::String(b"detail".to_vec())),
            ],
            &base,
        )
        .map_err(|e| e.to_string())?;
        if table_status == "spam" {
            link = add(
                ctx,
                &[(b"comment_status".to_vec(), Value::String(b"spam".to_vec()))],
                &link,
            )
            .map_err(|e| e.to_string())?;
        }
        out.push_str(&format!(
            "<a href=\"{}\">{}</a>",
            esc_url(ctx, &link)?,
            esc_html(ctx, &ip)?
        ));
    }
    Ok(out)
}

/// get_comment_meta( $id, '_wp_trash_meta_status', true ).
fn trash_meta_status(ctx: &mut Ctx, id: i64) -> Result<Vec<u8>> {
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_column(&format!(
            "SELECT meta_value FROM {prefix}commentmeta WHERE comment_id = {id} AND meta_key = '_wp_trash_meta_status' ORDER BY meta_id ASC LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .unwrap_or_default())
}

/// handle_row_actions() for the primary column.
fn row_actions(
    ctx: &mut Ctx,
    view: &str,
    id: i64,
    post_id: i64,
    status: &str,
    doing_ajax: bool,
) -> Result<String> {
    let approve_nonce = nonce(ctx, &format!("approve-comment_{id}"))?;
    let del_nonce = nonce(ctx, &format!("delete-comment_{id}"))?;
    let url = |action: &str, nonce: &str| {
        format!("comment.php?action={action}&#038;c={id}&#038;_wpnonce={nonce}")
    };
    // Preordered: approve, unapprove, reply, quickedit, edit, spam,
    // unspam, trash, untrash, delete; empty ones are filtered out.
    let mut slots: [(&str, String); 10] = [
        ("approve", String::new()),
        ("unapprove", String::new()),
        ("reply", String::new()),
        ("quickedit", String::new()),
        ("edit", String::new()),
        ("spam", String::new()),
        ("unspam", String::new()),
        ("trash", String::new()),
        ("untrash", String::new()),
        ("delete", String::new()),
    ];
    if view != "all" {
        if status == "approved" {
            slots[1].1 = format!(
                "<a href=\"{}\" data-wp-lists=\"delete:the-comment-list:comment-{id}:e7e7d3:action=dim-comment&amp;new=unapproved\" class=\"vim-u vim-destructive aria-button-if-js\" aria-label=\"Unapprove this comment\">Unapprove</a>",
                url("unapprovecomment", &approve_nonce)
            );
        } else if status == "unapproved" {
            slots[0].1 = format!(
                "<a href=\"{}\" data-wp-lists=\"delete:the-comment-list:comment-{id}:e7e7d3:action=dim-comment&amp;new=approved\" class=\"vim-a vim-destructive aria-button-if-js\" aria-label=\"Approve this comment\">Approve</a>",
                url("approvecomment", &approve_nonce)
            );
        }
    } else {
        slots[0].1 = format!(
            "<a href=\"{}\" data-wp-lists=\"dim:the-comment-list:comment-{id}:unapproved:e7e7d3:e7e7d3:new=approved\" class=\"vim-a aria-button-if-js\" aria-label=\"Approve this comment\">Approve</a>",
            url("approvecomment", &approve_nonce)
        );
        slots[1].1 = format!(
            "<a href=\"{}\" data-wp-lists=\"dim:the-comment-list:comment-{id}:unapproved:e7e7d3:e7e7d3:new=unapproved\" class=\"vim-u aria-button-if-js\" aria-label=\"Unapprove this comment\">Unapprove</a>",
            url("unapprovecomment", &approve_nonce)
        );
    }
    if status != "spam" {
        slots[5].1 = format!(
            "<a href=\"{}\" data-wp-lists=\"delete:the-comment-list:comment-{id}::spam=1\" class=\"vim-s vim-destructive aria-button-if-js\" aria-label=\"Mark this comment as spam\">Spam</a>",
            url("spamcomment", &del_nonce)
        );
    } else {
        slots[6].1 = format!(
            "<a href=\"{}\" data-wp-lists=\"delete:the-comment-list:comment-{id}:66cc66:unspam=1\" class=\"vim-z vim-destructive aria-button-if-js\" aria-label=\"Restore this comment from the spam\">Not Spam</a>",
            url("unspamcomment", &del_nonce)
        );
    }
    if status == "trash" {
        slots[8].1 = format!(
            "<a href=\"{}\" data-wp-lists=\"delete:the-comment-list:comment-{id}:66cc66:untrash=1\" class=\"vim-z vim-destructive aria-button-if-js\" aria-label=\"Restore this comment from the Trash\">Restore</a>",
            url("untrashcomment", &del_nonce)
        );
    }
    if matches!(status, "spam" | "trash") {
        slots[9].1 = format!(
            "<a href=\"{}\" data-wp-lists=\"delete:the-comment-list:comment-{id}::delete=1\" class=\"delete vim-d vim-destructive aria-button-if-js\" aria-label=\"Delete this comment permanently\">Delete Permanently</a>",
            url("deletecomment", &del_nonce)
        );
    } else {
        slots[7].1 = format!(
            "<a href=\"{}\" data-wp-lists=\"delete:the-comment-list:comment-{id}::trash=1\" class=\"delete vim-d vim-destructive aria-button-if-js\" aria-label=\"Move this comment to the Trash\">Trash</a>",
            url("trashcomment", &del_nonce)
        );
        slots[4].1 = format!(
            "<a href=\"comment.php?action=editcomment&amp;c={id}\" aria-label=\"Edit this comment\">Edit</a>"
        );
        slots[3].1 = format!(
            "<button type=\"button\" data-comment-id=\"{id}\" data-post-id=\"{post_id}\" data-action=\"edit\" class=\"vim-q comment-inline button-link\" aria-expanded=\"false\" aria-label=\"Quick edit this comment inline\">Quick&nbsp;Edit</button>"
        );
        slots[2].1 = format!(
            "<button type=\"button\" data-comment-id=\"{id}\" data-post-id=\"{post_id}\" data-action=\"replyto\" class=\"vim-r comment-inline button-link\" aria-expanded=\"false\" aria-label=\"Reply to this comment\">Reply</button>"
        );
    }
    let mut out = String::from("<div class=\"row-actions\">");
    let mut i = 0;
    for (action, link) in slots.iter().filter(|(_, link)| !link.is_empty()) {
        i += 1;
        let separator = if (matches!(*action, "approve" | "unapprove") && i == 2) || i == 1 {
            ""
        } else {
            " | "
        };
        let class = if matches!(*action, "reply" | "quickedit") && !doing_ajax {
            format!("{action} hide-if-no-js")
        } else if (*action == "untrash" && status == "trash")
            || (*action == "unspam" && status == "spam")
        {
            if trash_meta_status(ctx, id)? == b"1" {
                format!("{action} approve")
            } else {
                format!("{action} unapprove")
            }
        } else {
            (*action).to_string()
        };
        out.push_str(&format!("<span class='{class}'>{separator}{link}</span>"));
    }
    out.push_str("</div><button type=\"button\" class=\"toggle-row\"><span class=\"screen-reader-text\">Show more details</span></button>");
    Ok(out)
}

fn response_column(ctx: &mut Ctx, pending_list: &[(i64, i64)], post: &Row) -> Result<String> {
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let id = int(&field(post, "ID"));
    let pending = pending_list
        .iter()
        .find(|(p, _)| *p == id)
        .map_or(0, |(_, n)| *n);
    let title = wprs_feeds::content::get_the_title(ctx, post).map_err(|e| e.to_string())?;
    let title = esc_html(ctx, &title)?;
    let kind = lossy(&field(post, "post_type"));
    let view = match kind.as_str() {
        "page" => "View Page",
        "attachment" => "View Attachment",
        _ => "View Post",
    };
    let post_link = if can(ctx, "edit_post", &[Value::Int(id)])? {
        format!(
            "<a href='{site}/wp-admin/post.php?post={id}&amp;action=edit' class='comments-edit-item-link'>{title}</a>"
        )
    } else {
        title
    };
    let permalink = wprs_feeds::content::get_permalink(ctx, post).map_err(|e| e.to_string())?;
    let mut out = format!(
        "<div class=\"response-links\">{post_link}<a href='{}' class='comments-view-item-link'>{view}</a><span class=\"post-com-count-wrapper post-com-count-{id}\">",
        lossy(&permalink)
    );
    out.push_str(&comments_bubble(
        &site,
        id,
        int(&field(post, "comment_count")),
        pending,
    ));
    out.push_str("</span> </div>");
    Ok(out)
}

/// WP_List_Table::comments_bubble().
fn comments_bubble(site: &str, id: i64, approved: i64, pending: i64) -> String {
    let plural = |n: i64, one: &str, many: &str| {
        if n == 1 {
            format!("{} {one}", number(n))
        } else {
            format!("{} {many}", number(n))
        }
    };
    let mut out = String::new();
    if approved == 0 && pending == 0 {
        return "<span aria-hidden=\"true\">&#8212;</span><span class=\"screen-reader-text\">No comments</span>".into();
    }
    if approved != 0 {
        let phrase = if pending != 0 {
            plural(approved, "approved comment", "approved comments")
        } else {
            plural(approved, "comment", "comments")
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
        out.push_str(&format!("<a href=\"{site}/wp-admin/edit-comments.php?p={id}&#038;comment_status=moderated\" class=\"post-com-count post-com-count-pending\"><span class=\"comment-count-pending\" aria-hidden=\"true\">{}</span><span class=\"screen-reader-text\">{}</span></a>", number(pending), plural(pending, "pending comment", "pending comments")));
    } else {
        let phrase = if approved != 0 {
            "No pending comments"
        } else {
            "No comments"
        };
        out.push_str(&format!("<span class=\"post-com-count post-com-count-pending post-com-count-no-pending\"><span class=\"comment-count comment-count-no-pending\" aria-hidden=\"true\">{}</span><span class=\"screen-reader-text\">{phrase}</span></span>", number(pending)));
    }
    out
}

/// WP_Comments_List_Table::ajax_response() / WP_Post_Comments_List_Table::ajax_response()
/// for `wp_ajax_fetch_list()`.
pub fn fetch_list_ajax(
    ctx: &mut Ctx,
    status_param: Option<&[u8]>,
    post_id: i64,
    paged: i64,
    post_comments: bool,
    no_placeholder: bool,
) -> Result<(String, i64, i64)> {
    let status = status_param
        .and_then(|s| STATUSES.iter().copied().find(|v| v.as_bytes() == s))
        .unwrap_or("all");
    let user = if status == "mine" {
        Some(ctx.current_user as i64)
    } else {
        None
    };
    let stored = super::page::user_option(ctx, ctx.current_user, "edit_comments_per_page")?;
    let per_page = match stored {
        Value::Bool(false) | Value::Null => 20,
        Value::String(s) if s.is_empty() => 20,
        other => {
            let n = other.to_int();
            if n < 1 { 20 } else { n }
        }
    };
    let offset = (paged.max(1) - 1) * per_page;
    let prefix = ctx.table_prefix();
    let where_sql = status_where(status, post_id, user, "", "");
    let ids = ctx
        .query_column(&format!(
            "SELECT {prefix}comments.comment_ID FROM {prefix}comments WHERE {where_sql} ORDER BY {prefix}comments.comment_date_gmt DESC LIMIT {offset},{per_page}"
        ))
        .map_err(|e| e.to_string())?;
    let mut rows_vec = Vec::new();
    for id in ids {
        if let Some(row) = comment_row(ctx, int(&id))? {
            rows_vec.push(row);
        }
    }
    let mut post_ids: Vec<i64> = Vec::new();
    for row in &rows_vec {
        let id = int(&field(row, "comment_post_ID"));
        if !post_ids.contains(&id) {
            post_ids.push(id);
        }
    }
    let pending = if post_comments {
        Vec::new()
    } else {
        pending_counts(ctx, &post_ids)?
    };
    let total_items = ctx
        .query_column(&format!(
            "SELECT COUNT(*) FROM {prefix}comments WHERE {where_sql}"
        ))
        .map_err(|e| e.to_string())?
        .first()
        .map_or(0, |n| int(n));
    let total_pages = if per_page > 0 {
        (total_items + per_page - 1) / per_page
    } else {
        0
    };
    let mut html = String::new();
    if rows_vec.is_empty() {
        if !no_placeholder {
            let message = match status {
                "moderated" => "No comments awaiting moderation.",
                "trash" => "No comments found in Trash.",
                _ => "No comments found.",
            };
            let colspan = if post_comments || post_id != 0 { 4 } else { 5 };
            html.push_str(&format!(
                "<tr class=\"no-items\"><td class=\"colspanchange\" colspan=\"{colspan}\">{message}</td></tr>"
            ));
        }
    } else {
        for comment in &rows_vec {
            html.push_str(&row_inner(
                ctx,
                comment,
                status,
                post_comments || post_id != 0,
                post_comments,
                true,
                &pending,
            )?);
        }
    }
    Ok((html, total_items, total_pages))
}
