//! `wp-admin/includes/class-wp-comments-list-table.php` (`WP_Comments_List_Table`)
//! and `wp-admin/includes/class-wp-users-list-table.php` (`WP_Users_List_Table`).
//!
//! Ported from pinned WordPress 7.1.4 (52 symbols total):
//! - `WP_Comments_List_Table` (31 remaining): 21 methods (`__construct`,
//!   `floated_admin_avatar`, `ajax_user_can`, `prepare_items`, `get_per_page`,
//!   `no_items`, `get_bulk_actions`, `extra_tablenav`, `current_action`,
//!   `get_columns`, `comment_type_dropdown`, `get_sortable_columns`,
//!   `get_default_primary_column_name`, `display`, `handle_row_actions`,
//!   `column_cb`, `column_comment`, `column_author`, `column_date`,
//!   `column_response`, `column_default`) and 10 hooks
//!   (`admin_comment_types_dropdown`, `comment_edit_pre`, `comment_email`,
//!   `comment_row_actions`, `comment_status_links`,
//!   `comments_list_table_query_args`, `comments_per_page`,
//!   `manage_comments_custom_column`, `manage_comments_nav`,
//!   `restrict_manage_comments`).
//! - `WP_Users_List_Table` (21): class + 14 methods (`__construct`,
//!   `ajax_user_can`, `prepare_items`, `no_items`, `get_views`,
//!   `get_bulk_actions`, `extra_tablenav`, `current_action`, `get_columns`,
//!   `get_sortable_columns`, `display_rows`, `single_row`,
//!   `get_default_primary_column_name`, `get_role_list`) and 6 hooks
//!   (`get_role_list`, `manage_users_custom_column`,
//!   `manage_users_extra_tablenav`, `restrict_manage_users`,
//!   `user_row_actions`, `users_list_table_query_args`).

use crate::upgrade_helpers::{UpgradeDbContext, UpgradeRow};
use std::collections::{BTreeMap, HashMap};
use wprs_hooks::{apply_filters, do_action};
use wprs_model::ModelError;
use wprs_php::{Key, PhpArray, Value};

fn str_val(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn val_to_string(v: &Value) -> String {
    String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
}

fn esc_html_basic(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
}

fn esc_url_display<C: UpgradeDbContext>(ctx: &mut C, url: &str) -> String {
    let v = wprs_formatting::url::esc_url(ctx, str_val(url), Value::Null, str_val("display"))
        .unwrap_or_else(|_| str_val(url));
    val_to_string(&v)
}

fn row_str(row: &UpgradeRow, col: &str) -> String {
    row.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(col))
        .and_then(|(_, v)| v.as_ref())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default()
}

fn row_i64(row: &UpgradeRow, col: &str) -> i64 {
    row_str(row, col).trim().parse().unwrap_or(0)
}

fn number_format_i64(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if neg {
        out.push('-');
    }
    out.chars().rev().collect()
}

fn strip_url_scheme_www(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    let rest = if lower.starts_with("https://www.") {
        &url[12..]
    } else if lower.starts_with("http://www.") {
        &url[11..]
    } else if lower.starts_with("https://") {
        &url[8..]
    } else if lower.starts_with("http://") {
        &url[7..]
    } else {
        url
    };
    rest.trim_end_matches('/').to_owned()
}

// =========================================================================
// WP_Comments_List_Table
// =========================================================================

/// Comment record used by [`WpCommentsListTable`].
#[derive(Debug, Clone, Default)]
pub struct CommentRow {
    pub comment_id: i64,
    pub comment_post_id: i64,
    pub comment_author: String,
    pub comment_author_email: String,
    pub comment_author_url: String,
    pub comment_author_ip: String,
    pub comment_date: String,
    pub comment_content: String,
    pub comment_approved: String,
    pub comment_parent: i64,
    pub comment_type: String,
    pub post_title: String,
    pub post_type: String,
    pub post_permalink: String,
    pub post_edit_link: String,
    pub comment_link: String,
}

impl CommentRow {
    pub fn wp_status(&self) -> &'static str {
        match self.comment_approved.as_str() {
            "1" | "approve" => "approved",
            "0" | "hold" => "unapproved",
            "spam" => "spam",
            "trash" => "trash",
            _ => "unapproved",
        }
    }
}

/// Configuration for [`WpCommentsListTable`].
#[derive(Debug, Clone)]
pub struct CommentsTableConfig {
    pub post_id: i64,
    pub comment_status: String,
    pub comment_type: String,
    pub search: String,
    pub post_type: String,
    pub user_id: i64,
    pub page: usize,
    pub per_page_default: i64,
    pub checkbox: bool,
    pub can_edit_posts: bool,
    pub can_moderate_comments: bool,
    pub can_edit_comment: bool,
    pub empty_trash_days: i64,
    pub delete_all_requested: bool,
    pub request_action: Option<String>,
    pub admin_base_url: String,
    pub extra_columns: Vec<(String, String)>,
}

impl Default for CommentsTableConfig {
    fn default() -> Self {
        Self {
            post_id: 0,
            comment_status: "all".to_owned(),
            comment_type: String::new(),
            search: String::new(),
            post_type: String::new(),
            user_id: 0,
            page: 1,
            per_page_default: 20,
            checkbox: true,
            can_edit_posts: true,
            can_moderate_comments: true,
            can_edit_comment: true,
            empty_trash_days: 30,
            delete_all_requested: false,
            request_action: None,
            admin_base_url: "http://example.test/wp-admin".to_owned(),
            extra_columns: Vec::new(),
        }
    }
}

/// Port of `WP_Comments_List_Table` (`wp-admin/includes/class-wp-comments-list-table.php`).
#[derive(Debug, Clone)]
pub struct WpCommentsListTable {
    pub cfg: CommentsTableConfig,
    pub comment_status: String,
    pub comment_type: String,
    pub items: Vec<CommentRow>,
    pub extra_items: Vec<CommentRow>,
    pub total_items: i64,
    pub per_page: i64,
    pub pending_count: HashMap<i64, i64>,
}

impl WpCommentsListTable {
    /// `WP_Comments_List_Table::__construct()`.
    pub fn new(cfg: CommentsTableConfig) -> Self {
        let valid = ["all", "mine", "moderated", "approved", "spam", "trash"];
        let comment_status = if valid.contains(&cfg.comment_status.as_str()) {
            cfg.comment_status.clone()
        } else {
            "all".to_owned()
        };
        let comment_type = if !cfg.comment_type.is_empty()
            && !matches!(cfg.comment_type.as_str(), "note" | "reaction")
        {
            cfg.comment_type.clone()
        } else {
            String::new()
        };
        let per_page = cfg.per_page_default.max(1);
        Self {
            cfg,
            comment_status,
            comment_type,
            items: Vec::new(),
            extra_items: Vec::new(),
            total_items: 0,
            per_page,
            pending_count: HashMap::new(),
        }
    }

    /// `WP_Comments_List_Table::floated_admin_avatar()`.
    pub fn floated_admin_avatar(&self, name: &str, avatar_html: &str) -> String {
        format!("{avatar_html} {name}")
    }

    /// `WP_Comments_List_Table::ajax_user_can()`.
    pub fn ajax_user_can(&self) -> bool {
        self.cfg.can_edit_posts
    }

    /// `WP_Comments_List_Table::get_per_page()`.
    pub fn get_per_page<C: UpgradeDbContext>(&self, ctx: &mut C, comment_status: &str) -> i64 {
        let default_pp = self.cfg.per_page_default.max(1);
        apply_filters(
            ctx,
            "comments_per_page",
            Value::Int(default_pp),
            &[str_val(comment_status)],
        )
        .to_int()
    }

    /// `WP_Comments_List_Table::prepare_items()`.
    pub fn prepare_items<C: UpgradeDbContext>(&mut self, ctx: &mut C) -> Result<(), ModelError> {
        let pp = self.get_per_page(ctx, &self.comment_status);
        self.per_page = pp.max(1);
        let number = self.per_page + self.per_page.min(8);
        let start = ((self.cfg.page.max(1) - 1) as i64) * self.per_page;

        let mapped_status = match self.comment_status.as_str() {
            "mine" | "all" => "",
            "moderated" => "hold",
            "approved" => "approve",
            other => other,
        };
        let mut args = PhpArray::new();
        args.insert(key("status"), str_val(mapped_status));
        args.insert(key("search"), str_val(&self.cfg.search));
        args.insert(key("user_id"), Value::Int(self.cfg.user_id));
        args.insert(key("offset"), Value::Int(start));
        args.insert(key("number"), Value::Int(number));
        args.insert(key("post_id"), Value::Int(self.cfg.post_id));
        args.insert(key("type"), str_val(&self.comment_type));
        let mut not_in = PhpArray::new();
        not_in.insert(Key::Int(0), str_val("note"));
        not_in.insert(Key::Int(1), str_val("reaction"));
        args.insert(key("type__not_in"), Value::Array(not_in));
        args.insert(key("post_type"), str_val(&self.cfg.post_type));
        args.insert(key("update_comment_post_cache"), Value::Bool(true));

        let _filtered = apply_filters(
            ctx,
            "comments_list_table_query_args",
            Value::Array(args),
            &[],
        );

        let prefix = ctx.upgrade_prefix().to_owned();
        let mut where_parts = vec!["comment_type NOT IN ('note', 'reaction')".to_owned()];
        match self.comment_status.as_str() {
            "moderated" => where_parts.push("comment_approved = '0'".to_owned()),
            "approved" => where_parts.push("comment_approved = '1'".to_owned()),
            "spam" => where_parts.push("comment_approved = 'spam'".to_owned()),
            "trash" => where_parts.push("comment_approved = 'trash'".to_owned()),
            _ => where_parts.push("(comment_approved = '0' OR comment_approved = '1')".to_owned()),
        }
        if self.cfg.post_id > 0 {
            where_parts.push(format!("comment_post_ID = {}", self.cfg.post_id));
        }
        let where_sql = where_parts.join(" AND ");
        let rows = ctx.upgrade_query_rows(&format!(
            "SELECT comment_ID, comment_post_ID, comment_author, comment_author_email, comment_author_url, comment_author_IP, comment_date, comment_content, comment_approved, comment_parent, comment_type \
             FROM `{prefix}comments` WHERE {where_sql} ORDER BY comment_date_gmt DESC, comment_ID DESC LIMIT {start}, {number}"
        ))?;
        let cnt_rows = ctx.upgrade_query_rows(&format!(
            "SELECT COUNT(*) AS c FROM `{prefix}comments` WHERE {where_sql}"
        ))?;
        self.total_items = cnt_rows.first().map(|r| row_i64(r, "c")).unwrap_or(0);

        let base = self.cfg.admin_base_url.trim_end_matches('/');
        let mut all: Vec<CommentRow> = Vec::new();
        for r in rows {
            let cid = row_i64(&r, "comment_ID");
            let pid = row_i64(&r, "comment_post_ID");
            all.push(CommentRow {
                comment_id: cid,
                comment_post_id: pid,
                comment_author: row_str(&r, "comment_author"),
                comment_author_email: row_str(&r, "comment_author_email"),
                comment_author_url: row_str(&r, "comment_author_url"),
                comment_author_ip: row_str(&r, "comment_author_IP"),
                comment_date: row_str(&r, "comment_date"),
                comment_content: row_str(&r, "comment_content"),
                comment_approved: row_str(&r, "comment_approved"),
                comment_parent: row_i64(&r, "comment_parent"),
                comment_type: row_str(&r, "comment_type"),
                post_title: format!("Post {pid}"),
                post_type: "post".to_owned(),
                post_permalink: format!("{base}/../?p={pid}"),
                post_edit_link: format!("{base}/post.php?post={pid}&action=edit"),
                comment_link: format!("{base}/../?p={pid}#comment-{cid}"),
            });
        }
        let split_at = (self.per_page as usize).min(all.len());
        self.extra_items = all.split_off(split_at);
        self.items = all;
        Ok(())
    }

    /// `WP_Comments_List_Table::no_items()`.
    pub fn no_items(&self) -> &'static str {
        match self.comment_status.as_str() {
            "moderated" => "No comments awaiting moderation.",
            "trash" => "No comments found in Trash.",
            _ => "No comments found.",
        }
    }

    /// `WP_Comments_List_Table::get_views()`.
    pub fn get_views<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        counts: &BTreeMap<String, i64>,
    ) -> PhpArray {
        let base = self.cfg.admin_base_url.trim_end_matches('/');
        let mut statuses = vec![
            ("all", "All"),
            ("mine", "Mine"),
            ("moderated", "Pending"),
            ("approved", "Approved"),
            ("spam", "Spam"),
            ("trash", "Trash"),
        ];
        if self.cfg.empty_trash_days == 0 {
            statuses.retain(|(k, _)| *k != "trash");
        }
        let mut links = PhpArray::new();
        for (st, label) in statuses {
            let count = counts.get(st).copied().unwrap_or(0);
            let span_cls = if st == "moderated" { "pending" } else { st };
            let url = esc_url_display(
                ctx,
                &format!("{base}/edit-comments.php?comment_status={st}"),
            );
            let cur = if st == self.comment_status {
                " class=\"current\" aria-current=\"page\""
            } else {
                ""
            };
            let html = format!(
                "<a href=\"{url}\"{cur}>{label} <span class=\"count\">(<span class=\"{span_cls}-count\">{}</span>)</span></a>",
                number_format_i64(count)
            );
            links.insert(key(st), str_val(&html));
        }
        match apply_filters(ctx, "comment_status_links", Value::Array(links), &[]) {
            Value::Array(a) => a,
            _ => PhpArray::new(),
        }
    }

    /// `WP_Comments_List_Table::get_bulk_actions()`.
    pub fn get_bulk_actions(&self) -> Vec<(String, String)> {
        if !self.cfg.can_moderate_comments {
            return Vec::new();
        }
        let mut actions = Vec::new();
        let st = self.comment_status.as_str();
        if matches!(st, "all" | "approved") {
            actions.push(("unapprove".to_owned(), "Unapprove".to_owned()));
        }
        if matches!(st, "all" | "moderated") {
            actions.push(("approve".to_owned(), "Approve".to_owned()));
        }
        if matches!(st, "all" | "moderated" | "approved" | "trash") {
            actions.push(("spam".to_owned(), "Mark as spam".to_owned()));
        }
        if st == "trash" {
            actions.push(("untrash".to_owned(), "Restore".to_owned()));
        } else if st == "spam" {
            actions.push(("unspam".to_owned(), "Not spam".to_owned()));
        }
        if matches!(st, "trash" | "spam") || self.cfg.empty_trash_days == 0 {
            actions.push(("delete".to_owned(), "Delete permanently".to_owned()));
        } else {
            actions.push(("trash".to_owned(), "Move to Trash".to_owned()));
        }
        actions
    }

    /// `WP_Comments_List_Table::comment_type_dropdown()`.
    pub fn comment_type_dropdown<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        comment_type: &str,
        nonempty_types: &[String],
    ) -> String {
        let mut defaults = PhpArray::new();
        defaults.insert(key("comment"), str_val("Comments"));
        defaults.insert(key("pings"), str_val("Pings"));
        let filtered = apply_filters(
            ctx,
            "admin_comment_types_dropdown",
            Value::Array(defaults),
            &[],
        );
        let Value::Array(types) = filtered else {
            return String::new();
        };
        if types.iter().next().is_none() {
            return String::new();
        }
        let mut out = String::from(
            "<label class=\"screen-reader-text\" for=\"filter-by-comment-type\">Filter by comment type</label><select id=\"filter-by-comment-type\" name=\"comment_type\">\t<option value=''>All comment types</option>",
        );
        for (tk, tv) in types.iter() {
            let tslug = match tk {
                Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                Key::Int(n) => n.to_string(),
            };
            if nonempty_types.iter().any(|s| s == &tslug) {
                let sel = if comment_type == tslug {
                    " selected='selected'"
                } else {
                    ""
                };
                out.push_str(&format!(
                    "\t<option value='{}'{sel}>{}</option>\n",
                    esc_html_basic(&tslug),
                    esc_html_basic(&val_to_string(tv))
                ));
            }
        }
        out.push_str("</select>");
        out
    }

    /// `WP_Comments_List_Table::extra_tablenav()`.
    pub fn extra_tablenav<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        which: &str,
        nonempty_types: &[String],
    ) -> String {
        let mut out = String::from("<div class=\"alignleft actions\">");
        if which == "top" {
            let dd = self.comment_type_dropdown(ctx, &self.comment_type, nonempty_types);
            do_action(ctx, "restrict_manage_comments", &[]);
            if !dd.is_empty() && !self.items.is_empty() {
                out.push_str(&dd);
                out.push_str("<input type=\"submit\" name=\"filter_action\" id=\"post-query-submit\" class=\"button compact\" value=\"Filter\"  />");
            }
        }
        if (self.comment_status == "spam" || self.comment_status == "trash")
            && !self.items.is_empty()
            && self.cfg.can_moderate_comments
        {
            let title = if self.comment_status == "spam" {
                "Empty Spam"
            } else {
                "Empty Trash"
            };
            out.push_str(&format!(
                "<input type=\"submit\" name=\"delete_all\" id=\"delete_all\" class=\"button apply\" value=\"{title}\"  />"
            ));
        }
        do_action(
            ctx,
            "manage_comments_nav",
            &[str_val(&self.comment_status), str_val(which)],
        );
        out.push_str("</div>");
        out
    }

    /// `WP_Comments_List_Table::current_action()`.
    pub fn current_action(&self) -> Option<String> {
        if self.cfg.delete_all_requested {
            return Some("delete_all".to_owned());
        }
        self.cfg
            .request_action
            .as_deref()
            .filter(|a| !a.is_empty() && *a != "-1")
            .map(ToOwned::to_owned)
    }

    /// `WP_Comments_List_Table::get_columns()`.
    pub fn get_columns(&self) -> Vec<(String, String)> {
        let mut cols = Vec::new();
        if self.cfg.checkbox {
            cols.push(("cb".to_owned(), "<input type=\"checkbox\" />".to_owned()));
        }
        cols.push(("author".to_owned(), "Author".to_owned()));
        cols.push(("comment".to_owned(), "Comment".to_owned()));
        if self.cfg.post_id == 0 {
            cols.push(("response".to_owned(), "In response to".to_owned()));
        }
        cols.push(("date".to_owned(), "Submitted on".to_owned()));
        for (k, v) in &self.cfg.extra_columns {
            cols.push((k.clone(), v.clone()));
        }
        cols
    }

    /// `WP_Comments_List_Table::get_sortable_columns()`.
    pub fn get_sortable_columns(&self) -> Vec<String> {
        vec![
            "author".to_owned(),
            "response".to_owned(),
            "date".to_owned(),
        ]
    }

    /// `WP_Comments_List_Table::get_default_primary_column_name()`.
    pub fn get_default_primary_column_name(&self) -> &'static str {
        "comment"
    }

    /// `WP_Comments_List_Table::display()`.
    pub fn display<C: UpgradeDbContext>(&self, ctx: &mut C, nonempty_types: &[String]) -> String {
        let mut out = String::new();
        if !self.items.is_empty() {
            out.push_str(&self.extra_tablenav(ctx, "top", nonempty_types));
        }
        out.push_str(
            "<table class=\"wp-list-table widefat fixed striped table-view-list comments\">",
        );
        out.push_str(
            "<caption class=\"screen-reader-text\">Ordered by Comment Date, descending.</caption>",
        );
        out.push_str("<tbody id=\"the-comment-list\" data-wp-lists=\"list:comment\">");
        for item in &self.items {
            out.push_str(&self.single_row(ctx, item));
        }
        out.push_str("</tbody><tbody id=\"the-extra-comment-list\" data-wp-lists=\"list:comment\" style=\"display: none;\">");
        for item in &self.extra_items {
            out.push_str(&self.single_row(ctx, item));
        }
        out.push_str("</tbody></table>");
        out.push_str(&self.extra_tablenav(ctx, "bottom", nonempty_types));
        out
    }

    /// `WP_Comments_List_Table::single_row()`.
    pub fn single_row<C: UpgradeDbContext>(&self, ctx: &mut C, item: &CommentRow) -> String {
        let cls = item.wp_status();
        let mut out = format!("<tr id='comment-{}' class='{cls}'>", item.comment_id);
        let primary = self.get_default_primary_column_name();
        for (col, _) in self.get_columns() {
            match col.as_str() {
                "cb" => out.push_str(&format!(
                    "<th scope=\"row\" class=\"check-column\">{}</th>",
                    self.column_cb(item)
                )),
                "author" => out.push_str(&format!(
                    "<td class='author column-author'>{}</td>",
                    self.column_author(ctx, item)
                )),
                "comment" => {
                    out.push_str(
                        "<td class='comment column-comment has-row-actions column-primary'>",
                    );
                    out.push_str(&self.column_comment(ctx, item));
                    out.push_str(&self.handle_row_actions(ctx, item, "comment", primary));
                    out.push_str("</td>");
                }
                "response" => out.push_str(&format!(
                    "<td class='response column-response'>{}</td>",
                    self.column_response(item)
                )),
                "date" => out.push_str(&format!(
                    "<td class='date column-date'>{}</td>",
                    self.column_date(ctx, item)
                )),
                other => {
                    out.push_str(&format!("<td class='{other} column-{other}'>"));
                    self.column_default(ctx, item, other);
                    out.push_str("</td>");
                }
            }
        }
        out.push_str("</tr>\n");
        out
    }

    /// `WP_Comments_List_Table::handle_row_actions()`.
    pub fn handle_row_actions<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        item: &CommentRow,
        column_name: &str,
        primary: &str,
    ) -> String {
        if primary != column_name || !self.cfg.can_edit_comment {
            return String::new();
        }
        let st = item.wp_status();
        let mut actions = PhpArray::new();
        if st != "spam" && st != "trash" {
            actions.insert(
                key("approve"),
                str_val(&format!(
                    "<a href=\"comment.php?action=approvecomment&amp;c={}\">Approve</a>",
                    item.comment_id
                )),
            );
            actions.insert(
                key("unapprove"),
                str_val(&format!(
                    "<a href=\"comment.php?action=unapprovecomment&amp;c={}\">Unapprove</a>",
                    item.comment_id
                )),
            );
            actions.insert(
                key("edit"),
                str_val(&format!(
                    "<a href=\"comment.php?action=editcomment&amp;c={}\">Edit</a>",
                    item.comment_id
                )),
            );
            actions.insert(
                key("spam"),
                str_val(&format!(
                    "<a href=\"comment.php?action=spamcomment&amp;c={}\">Spam</a>",
                    item.comment_id
                )),
            );
            actions.insert(
                key("trash"),
                str_val(&format!(
                    "<a href=\"comment.php?action=trashcomment&amp;c={}\">Trash</a>",
                    item.comment_id
                )),
            );
        } else {
            actions.insert(
                key("delete"),
                str_val(&format!(
                    "<a href=\"comment.php?action=deletecomment&amp;c={}\">Delete Permanently</a>",
                    item.comment_id
                )),
            );
        }
        let filtered = apply_filters(
            ctx,
            "comment_row_actions",
            Value::Array(actions),
            &[Value::Int(item.comment_id)],
        );
        let mut out = String::from("<div class=\"row-actions\">");
        if let Value::Array(arr) = filtered {
            let mut i = 0;
            for (k, v) in arr.iter() {
                i += 1;
                let act = match k {
                    Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    Key::Int(n) => n.to_string(),
                };
                let sep = if ((act == "approve" || act == "unapprove") && i == 2) || i == 1 {
                    ""
                } else {
                    " | "
                };
                out.push_str(&format!(
                    "<span class='{act}'>{sep}{}</span>",
                    val_to_string(v)
                ));
            }
        }
        out.push_str("</div><button type=\"button\" class=\"toggle-row\"><span class=\"screen-reader-text\">Show more details</span></button>");
        out
    }

    /// `WP_Comments_List_Table::column_cb()`.
    pub fn column_cb(&self, item: &CommentRow) -> String {
        if !self.cfg.can_edit_comment {
            return String::new();
        }
        format!(
            "<input id=\"cb-select-{0}\" type=\"checkbox\" name=\"delete_comments[]\" value=\"{0}\" /><label for=\"cb-select-{0}\"><span class=\"screen-reader-text\">Select comment</span></label>",
            item.comment_id
        )
    }

    /// `WP_Comments_List_Table::column_comment()`.
    pub fn column_comment<C: UpgradeDbContext>(&self, ctx: &mut C, item: &CommentRow) -> String {
        let mut out = format!(
            "<div class=\"comment-author\">{}</div><p>{}</p>",
            self.column_author(ctx, item),
            esc_html_basic(&item.comment_content)
        );
        if self.cfg.can_edit_comment {
            let content = val_to_string(&apply_filters(
                ctx,
                "comment_edit_pre",
                str_val(&item.comment_content),
                &[],
            ));
            let author_url = esc_url_display(ctx, &item.comment_author_url);
            out.push_str(&format!(
                "<div id=\"inline-{}\" class=\"hidden\"><textarea class=\"comment\" rows=\"1\" cols=\"1\">{}</textarea><div class=\"author-email\">{}</div><div class=\"author\">{}</div><div class=\"author-url\">{author_url}</div><div class=\"comment_status\">{}</div></div>",
                item.comment_id,
                esc_html_basic(&content),
                esc_html_basic(&item.comment_author_email),
                esc_html_basic(&item.comment_author),
                item.comment_approved,
            ));
        }
        out
    }

    /// `WP_Comments_List_Table::column_author()`.
    pub fn column_author<C: UpgradeDbContext>(&self, ctx: &mut C, item: &CommentRow) -> String {
        let mut out = format!(
            "<strong>{}</strong><br />",
            esc_html_basic(&item.comment_author)
        );
        let url_disp = strip_url_scheme_www(&item.comment_author_url);
        if !url_disp.is_empty() {
            let href = esc_url_display(ctx, &item.comment_author_url);
            out.push_str(&format!(
                "<a href=\"{href}\" rel=\"noopener noreferrer\">{}</a><br />",
                esc_html_basic(&url_disp)
            ));
        }
        if self.cfg.can_edit_comment {
            if !item.comment_author_email.is_empty() {
                let email = val_to_string(&apply_filters(
                    ctx,
                    "comment_email",
                    str_val(&item.comment_author_email),
                    &[Value::Int(item.comment_id)],
                ));
                if !email.is_empty() && email != "@" {
                    let mailto = esc_url_display(ctx, &format!("mailto:{email}"));
                    out.push_str(&format!(
                        "<a href=\"{mailto}\">{}</a><br />",
                        esc_html_basic(&email)
                    ));
                }
            }
            if !item.comment_author_ip.is_empty() {
                let base = self.cfg.admin_base_url.trim_end_matches('/');
                let mut ip_url = format!(
                    "{base}/edit-comments.php?s={}&mode=detail",
                    item.comment_author_ip
                );
                if self.comment_status == "spam" {
                    ip_url.push_str("&comment_status=spam");
                }
                let href = esc_url_display(ctx, &ip_url);
                out.push_str(&format!(
                    "<a href=\"{href}\">{}</a>",
                    esc_html_basic(&item.comment_author_ip)
                ));
            }
        }
        out
    }

    /// `WP_Comments_List_Table::column_date()`.
    pub fn column_date<C: UpgradeDbContext>(&self, ctx: &mut C, item: &CommentRow) -> String {
        let submitted = esc_html_basic(&item.comment_date);
        if item.wp_status() == "approved" && item.comment_post_id != 0 {
            let href = esc_url_display(ctx, &item.comment_link);
            format!("<div class=\"submitted-on\"><a href=\"{href}\">{submitted}</a></div>")
        } else {
            format!("<div class=\"submitted-on\">{submitted}</div>")
        }
    }

    /// `WP_Comments_List_Table::column_response()`.
    pub fn column_response(&self, item: &CommentRow) -> String {
        if item.comment_post_id == 0 {
            return String::new();
        }
        format!(
            "<div class=\"response-links\"><a href='{}' class='comments-edit-item-link'>{}</a><a href='{}' class='comments-view-item-link'>View Post</a><span class=\"post-com-count-wrapper post-com-count-{}\"></span> </div>",
            item.post_edit_link,
            esc_html_basic(&item.post_title),
            item.post_permalink,
            item.comment_post_id
        )
    }

    /// `WP_Comments_List_Table::column_default()`.
    pub fn column_default<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        item: &CommentRow,
        column_name: &str,
    ) {
        do_action(
            ctx,
            "manage_comments_custom_column",
            &[str_val(column_name), str_val(&item.comment_id.to_string())],
        );
    }
}

// =========================================================================
// WP_Users_List_Table
// =========================================================================

/// User record used by [`WpUsersListTable`].
#[derive(Debug, Clone, Default)]
pub struct UserRow {
    pub id: i64,
    pub user_login: String,
    pub user_email: String,
    pub display_name: String,
    pub first_name: String,
    pub last_name: String,
    pub roles: Vec<String>,
    pub edit_link: String,
    pub author_posts_url: String,
}

/// Configuration for [`WpUsersListTable`].
#[derive(Debug, Clone)]
pub struct UsersTableConfig {
    pub screen_id: String,
    pub site_id: i64,
    pub is_multisite: bool,
    pub search: String,
    pub role: String,
    pub page: usize,
    pub per_page: i64,
    pub current_user_id: i64,
    pub can_list_users: bool,
    pub can_edit_users: bool,
    pub can_delete_users: bool,
    pub can_promote_users: bool,
    pub can_manage_sites: bool,
    pub changeit_requested: bool,
    pub request_action: Option<String>,
    pub role_names: BTreeMap<String, String>,
    pub extra_columns: Vec<(String, String)>,
}

impl Default for UsersTableConfig {
    fn default() -> Self {
        let mut role_names = BTreeMap::new();
        role_names.insert("administrator".to_owned(), "Administrator".to_owned());
        role_names.insert("editor".to_owned(), "Editor".to_owned());
        role_names.insert("author".to_owned(), "Author".to_owned());
        role_names.insert("contributor".to_owned(), "Contributor".to_owned());
        role_names.insert("subscriber".to_owned(), "Subscriber".to_owned());
        Self {
            screen_id: "users".to_owned(),
            site_id: 0,
            is_multisite: false,
            search: String::new(),
            role: String::new(),
            page: 1,
            per_page: 20,
            current_user_id: 1,
            can_list_users: true,
            can_edit_users: true,
            can_delete_users: true,
            can_promote_users: true,
            can_manage_sites: false,
            changeit_requested: false,
            request_action: None,
            role_names,
            extra_columns: Vec::new(),
        }
    }
}

/// Port of `WP_Users_List_Table` (`wp-admin/includes/class-wp-users-list-table.php`).
#[derive(Debug, Clone)]
pub struct WpUsersListTable {
    pub cfg: UsersTableConfig,
    pub is_site_users: bool,
    pub site_id: i64,
    pub items: Vec<UserRow>,
    pub total_items: i64,
}

impl WpUsersListTable {
    /// `WP_Users_List_Table::__construct()`.
    pub fn new(cfg: UsersTableConfig) -> Self {
        let is_site_users = cfg.screen_id == "site-users-network";
        let site_id = if is_site_users { cfg.site_id } else { 0 };
        Self {
            cfg,
            is_site_users,
            site_id,
            items: Vec::new(),
            total_items: 0,
        }
    }

    /// `WP_Users_List_Table::ajax_user_can()`.
    pub fn ajax_user_can(&self) -> bool {
        if self.is_site_users {
            self.cfg.can_manage_sites
        } else {
            self.cfg.can_list_users
        }
    }

    /// `WP_Users_List_Table::prepare_items()`.
    pub fn prepare_items<C: UpgradeDbContext>(&mut self, ctx: &mut C) -> Result<(), ModelError> {
        let per_page = self.cfg.per_page.max(1);
        let offset = ((self.cfg.page.max(1) - 1) as i64) * per_page;
        let search_arg = if self.cfg.search.trim().is_empty() {
            String::new()
        } else {
            format!("*{}*", self.cfg.search.trim())
        };
        let mut args = PhpArray::new();
        args.insert(key("number"), Value::Int(per_page));
        args.insert(key("offset"), Value::Int(offset));
        args.insert(key("role"), str_val(&self.cfg.role));
        args.insert(key("search"), str_val(&search_arg));
        args.insert(key("fields"), str_val("all_with_meta"));
        if self.is_site_users {
            args.insert(key("blog_id"), Value::Int(self.site_id));
        }
        let _filtered = apply_filters(ctx, "users_list_table_query_args", Value::Array(args), &[]);

        let prefix = ctx.upgrade_prefix().to_owned();
        let rows = ctx.upgrade_query_rows(&format!(
            "SELECT ID, user_login, user_email, display_name FROM `{prefix}users` ORDER BY user_login ASC LIMIT {offset}, {per_page}"
        ))?;
        let cnt_rows =
            ctx.upgrade_query_rows(&format!("SELECT COUNT(*) AS c FROM `{prefix}users`"))?;
        self.total_items = cnt_rows.first().map(|r| row_i64(r, "c")).unwrap_or(0);

        self.items = rows
            .into_iter()
            .map(|r| {
                let id = row_i64(&r, "ID");
                UserRow {
                    id,
                    user_login: row_str(&r, "user_login"),
                    user_email: row_str(&r, "user_email"),
                    display_name: row_str(&r, "display_name"),
                    first_name: String::new(),
                    last_name: String::new(),
                    roles: vec!["administrator".to_owned()],
                    edit_link: format!("user-edit.php?user_id={id}"),
                    author_posts_url: format!("http://example.test/?author={id}"),
                }
            })
            .collect();
        Ok(())
    }

    /// `WP_Users_List_Table::no_items()`.
    pub fn no_items(&self) -> &'static str {
        "No users found."
    }

    /// `WP_Users_List_Table::get_views()`.
    pub fn get_views<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        total_users: i64,
        avail_roles: Option<&BTreeMap<String, i64>>,
    ) -> Result<Vec<(String, String)>, ModelError> {
        let base_url = if self.is_site_users {
            format!("site-users.php?id={}", self.site_id)
        } else {
            "users.php".to_owned()
        };
        let owned_counts: BTreeMap<String, i64>;
        let role_counts: &BTreeMap<String, i64> = if let Some(m) = avail_roles {
            m
        } else {
            let prefix = ctx.upgrade_prefix().to_owned();
            let cap_key = format!("{prefix}capabilities");
            let m_rows = ctx.upgrade_query_rows(&format!(
                "SELECT m.meta_value FROM `{prefix}usermeta` m INNER JOIN `{prefix}users` u ON m.user_id = u.ID WHERE m.meta_key = '{cap_key}'"
            ))?;
            let mut counts: BTreeMap<String, i64> = BTreeMap::new();
            let role_order = [
                "administrator",
                "editor",
                "author",
                "contributor",
                "subscriber",
            ];
            for r_row in m_rows {
                let raw = row_str(&r_row, "meta_value");
                for r in role_order {
                    let needle = format!("\"{r}\"");
                    if raw.contains(&needle) {
                        *counts.entry(r.to_owned()).or_insert(0) += 1;
                    }
                }
                if raw == "a:0:{}" || raw == "[]" || raw == "{}" {
                    *counts.entry("none".to_owned()).or_insert(0) += 1;
                }
            }
            owned_counts = counts;
            &owned_counts
        };

        let mut out = Vec::new();
        let all_cur = if self.cfg.role.is_empty() {
            " class=\"current\" aria-current=\"page\""
        } else {
            ""
        };
        out.push((
            "all".to_owned(),
            format!(
                "<a href=\"{base_url}\"{all_cur}>All <span class=\"count\">({})</span></a>",
                number_format_i64(total_users)
            ),
        ));
        let ordered_roles = [
            ("administrator", "Administrator"),
            ("editor", "Editor"),
            ("author", "Author"),
            ("contributor", "Contributor"),
            ("subscriber", "Subscriber"),
        ];
        for (role_slug, role_name) in ordered_roles {
            let Some(&cnt) = role_counts.get(role_slug) else {
                continue;
            };
            let sep = if base_url.contains('?') { "&amp;" } else { "?" };
            let cur = if self.cfg.role == role_slug {
                " class=\"current\" aria-current=\"page\""
            } else {
                ""
            };
            out.push((
                role_slug.to_owned(),
                format!(
                    "<a href=\"{base_url}{sep}role={role_slug}\"{cur}>{role_name} <span class=\"count\">({})</span></a>",
                    number_format_i64(cnt)
                ),
            ));
        }
        if let Some(&none_cnt) = role_counts.get("none")
            && none_cnt > 0
        {
            let sep = if base_url.contains('?') { "&amp;" } else { "?" };
            let cur = if self.cfg.role == "none" {
                " class=\"current\" aria-current=\"page\""
            } else {
                ""
            };
            out.push((
                "none".to_owned(),
                format!(
                    "<a href=\"{base_url}{sep}role=none\"{cur}>No role <span class=\"count\">({})</span></a>",
                    number_format_i64(none_cnt)
                ),
            ));
        }
        Ok(out)
    }

    /// `WP_Users_List_Table::get_bulk_actions()`.
    pub fn get_bulk_actions(&self) -> Vec<(String, String)> {
        let mut actions = Vec::new();
        if self.cfg.is_multisite {
            if self.cfg.can_delete_users {
                actions.push(("remove".to_owned(), "Remove".to_owned()));
            }
        } else if self.cfg.can_delete_users {
            actions.push(("delete".to_owned(), "Delete".to_owned()));
        }
        if self.cfg.can_edit_users {
            actions.push(("resetpassword".to_owned(), "Send password reset".to_owned()));
        }
        actions
    }

    /// `WP_Users_List_Table::extra_tablenav()`.
    pub fn extra_tablenav<C: UpgradeDbContext>(&self, ctx: &mut C, which: &str) -> String {
        let id = if which == "bottom" {
            "new_role2"
        } else {
            "new_role"
        };
        let btn_id = if which == "bottom" {
            "changeit2"
        } else {
            "changeit"
        };
        let mut out = String::from("<div class=\"alignleft actions\">");
        if self.cfg.can_promote_users && !self.items.is_empty() {
            out.push_str(&format!(
                "<label class=\"screen-reader-text\" for=\"{id}\">Change role to&hellip;</label>\
                 <select name=\"{id}\" id=\"{id}\"><option value=\"\">Change role to&hellip;</option><option value=\"none\">&mdash; No role for this site &mdash;</option></select>\
                 <input type=\"submit\" name=\"{btn_id}\" id=\"{btn_id}\" class=\"button\" value=\"Change\"  />"
            ));
        }
        do_action(ctx, "restrict_manage_users", &[str_val(which)]);
        out.push_str("</div>");
        do_action(ctx, "manage_users_extra_tablenav", &[str_val(which)]);
        out
    }

    /// `WP_Users_List_Table::current_action()`.
    pub fn current_action(&self) -> Option<String> {
        if self.cfg.changeit_requested {
            return Some("promote".to_owned());
        }
        self.cfg
            .request_action
            .as_deref()
            .filter(|a| !a.is_empty() && *a != "-1")
            .map(ToOwned::to_owned)
    }

    /// `WP_Users_List_Table::get_columns()`.
    pub fn get_columns(&self) -> Vec<(String, String)> {
        let mut cols = vec![
            ("cb".to_owned(), "<input type=\"checkbox\" />".to_owned()),
            ("username".to_owned(), "Username".to_owned()),
            ("name".to_owned(), "Name".to_owned()),
            ("email".to_owned(), "Email".to_owned()),
            ("role".to_owned(), "Role".to_owned()),
        ];
        if !self.is_site_users {
            cols.push(("posts".to_owned(), "Posts".to_owned()));
        }
        for (k, v) in &self.cfg.extra_columns {
            cols.push((k.clone(), v.clone()));
        }
        cols
    }

    /// `WP_Users_List_Table::get_sortable_columns()`.
    pub fn get_sortable_columns(&self) -> Vec<String> {
        vec!["username".to_owned(), "email".to_owned()]
    }

    /// `WP_Users_List_Table::get_default_primary_column_name()`.
    pub fn get_default_primary_column_name(&self) -> &'static str {
        "username"
    }

    /// `WP_Users_List_Table::get_role_list()`.
    pub fn get_role_list<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        user: &UserRow,
    ) -> BTreeMap<String, String> {
        let mut arr = PhpArray::new();
        let mut any = false;
        for r in &user.roles {
            if let Some(name) = self.cfg.role_names.get(r) {
                arr.insert(key(r), str_val(name));
                any = true;
            }
        }
        if !any {
            arr.insert(key("none"), str_val("None"));
        }
        let filtered = apply_filters(
            ctx,
            "get_role_list",
            Value::Array(arr),
            &[Value::Int(user.id)],
        );
        let mut out = BTreeMap::new();
        if let Value::Array(fa) = filtered {
            for (k, v) in fa.iter() {
                let ks = match k {
                    Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                    Key::Int(n) => n.to_string(),
                };
                out.insert(ks, val_to_string(v));
            }
        }
        out
    }

    /// `WP_Users_List_Table::display_rows()`.
    pub fn display_rows<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        post_counts: &HashMap<i64, i64>,
    ) -> String {
        let mut out = String::new();
        for user in &self.items {
            let np = if self.is_site_users {
                0
            } else {
                post_counts.get(&user.id).copied().unwrap_or(0)
            };
            out.push_str("\n\t");
            out.push_str(&self.single_row(ctx, user, np));
        }
        out
    }

    /// `WP_Users_List_Table::single_row()`.
    pub fn single_row<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        user: &UserRow,
        numposts: i64,
    ) -> String {
        let user_roles = self.get_role_list(ctx, user);
        let mut actions = PhpArray::new();
        let edit_html = if self.cfg.can_list_users {
            if self.cfg.can_edit_users {
                let el = esc_url_display(ctx, &user.edit_link);
                actions.insert(key("edit"), str_val(&format!("<a href=\"{el}\">Edit</a>")));
                format!(
                    "<strong><a href=\"{el}\">{}</a></strong><br />",
                    esc_html_basic(&user.user_login)
                )
            } else {
                format!(
                    "<strong>{}</strong><br />",
                    esc_html_basic(&user.user_login)
                )
            }
        } else {
            format!("<strong>{}</strong>", esc_html_basic(&user.user_login))
        };

        let filtered_actions = if self.cfg.can_list_users {
            if !user.author_posts_url.is_empty() {
                let apu = esc_url_display(ctx, &user.author_posts_url);
                actions.insert(
                    key("view"),
                    str_val(&format!(
                        "<a href=\"{apu}\" aria-label=\"View posts by {}\">View</a>",
                        esc_html_basic(&user.display_name)
                    )),
                );
            }
            apply_filters(
                ctx,
                "user_row_actions",
                Value::Array(actions),
                &[Value::Int(user.id)],
            )
        } else {
            Value::Array(PhpArray::new())
        };

        let roles_list: Vec<&str> = user_roles.values().map(String::as_str).collect();
        let roles_text = roles_list.join(", ");
        let primary = self.get_default_primary_column_name();
        let mut row = format!("<tr id='user-{}'>", user.id);

        for (col_name, col_label) in self.get_columns() {
            if col_name == "cb" {
                let role_cls: Vec<&str> = user_roles.keys().map(String::as_str).collect();
                row.push_str(&format!(
                    "<td class='check-column'><input type=\"checkbox\" name=\"users[]\" id=\"user_{0}\" class=\"{1}\" value=\"{0}\" /></td>",
                    user.id,
                    esc_html_basic(&role_cls.join(" "))
                ));
                continue;
            }
            let is_primary = col_name == primary;
            let tag = if is_primary { "th" } else { "td" };
            let mut classes = format!("{col_name} column-{col_name}");
            if is_primary {
                classes.push_str(" has-row-actions column-primary");
            }
            if col_name == "posts" {
                classes.push_str(" num");
            }
            row.push_str(&format!(
                "<{tag} class='{classes}' data-colname=\"{}\">",
                esc_html_basic(&col_label)
            ));
            match col_name.as_str() {
                "username" => row.push_str(&edit_html),
                "name" => {
                    if !user.first_name.is_empty() && !user.last_name.is_empty() {
                        row.push_str(&format!("{} {}", user.first_name, user.last_name));
                    } else if !user.first_name.is_empty() {
                        row.push_str(&user.first_name);
                    } else if !user.last_name.is_empty() {
                        row.push_str(&user.last_name);
                    } else {
                        row.push_str("<span aria-hidden=\"true\">&#8212;</span><span class=\"screen-reader-text\">Unknown</span>");
                    }
                }
                "email" => {
                    let mailto = esc_url_display(ctx, &format!("mailto:{}", user.user_email));
                    row.push_str(&format!("<a href='{mailto}'>{}</a>", user.user_email));
                }
                "role" => row.push_str(&esc_html_basic(&roles_text)),
                "posts" => {
                    if numposts > 0 {
                        row.push_str(&format!(
                            "<a href=\"edit.php?author={}\" class=\"edit\"><span aria-hidden=\"true\">{numposts}</span></a>",
                            user.id
                        ));
                    } else {
                        row.push('0');
                    }
                }
                other => {
                    let custom = val_to_string(&apply_filters(
                        ctx,
                        "manage_users_custom_column",
                        str_val(""),
                        &[str_val(other), Value::Int(user.id)],
                    ));
                    row.push_str(&custom);
                }
            }
            if is_primary && let Value::Array(act_arr) = &filtered_actions {
                let parts: Vec<String> = act_arr
                    .iter()
                    .map(|(k, v)| {
                        let ks = match k {
                            Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                            Key::Int(n) => n.to_string(),
                        };
                        format!("<span class='{ks}'>{}</span>", val_to_string(v))
                    })
                    .collect();
                if !parts.is_empty() {
                    row.push_str(&format!(
                        "<div class=\"row-actions\">{}</div>",
                        parts.join(" | ")
                    ));
                }
            }
            row.push_str(&format!("</{tag}>"));
        }
        row.push_str("</tr>");
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_url_scheme_removes_protocol_and_www() {
        assert_eq!(
            strip_url_scheme_www("https://www.example.com/"),
            "example.com"
        );
        assert_eq!(
            strip_url_scheme_www("http://example.org/a/"),
            "example.org/a"
        );
    }

    #[test]
    fn users_table_primary_and_bulk_actions() {
        let t = WpUsersListTable::new(UsersTableConfig::default());
        assert_eq!(t.get_default_primary_column_name(), "username");
        assert_eq!(t.get_bulk_actions().len(), 2);
        assert!(t.ajax_user_can());
    }

    #[test]
    fn comments_table_excludes_note_and_reaction_comment_types() {
        let t_reaction = WpCommentsListTable::new(CommentsTableConfig {
            comment_type: "reaction".to_owned(),
            ..Default::default()
        });
        assert!(t_reaction.comment_type.is_empty());

        let t_note = WpCommentsListTable::new(CommentsTableConfig {
            comment_type: "note".to_owned(),
            ..Default::default()
        });
        assert!(t_note.comment_type.is_empty());

        let t_pings = WpCommentsListTable::new(CommentsTableConfig {
            comment_type: "pings".to_owned(),
            ..Default::default()
        });
        assert_eq!(t_pings.comment_type, "pings");
    }
}
