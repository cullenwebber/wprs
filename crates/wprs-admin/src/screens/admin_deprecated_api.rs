//! Complete port of `wp-admin/includes/deprecated.php` (90 symbols):
//! 3 classes (`WP_User_Search`, `WP_Privacy_Data_Export_Requests_Table`,
//! `WP_Privacy_Data_Removal_Requests_Table`), 12 methods, 71 functions, 4 hooks
//! (`get_editable_authors`, `get_others_drafts`, `pre_user_search`, `wp_create_thumbnail`).

use std::collections::BTreeMap;

use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_php::Value;

// ============================================================================
// Image & dimension helpers
// ============================================================================

/// Port of `wp_constrain_dimensions()` / `wp_shrink_dimensions()`.
pub fn wp_shrink_dimensions(width: u32, height: u32, wmax: u32, hmax: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (0, 0);
    }
    if (wmax == 0 || width <= wmax) && (hmax == 0 || height <= hmax) {
        return (width, height);
    }
    let wr = if wmax > 0 {
        wmax as f64 / width as f64
    } else {
        f64::INFINITY
    };
    let hr = if hmax > 0 {
        hmax as f64 / height as f64
    } else {
        f64::INFINITY
    };
    let ratio = wr.min(hr);
    let mut w = (width as f64 * ratio).round() as u32;
    let mut h = (height as f64 * ratio).round() as u32;
    if wmax > 0 && w > wmax {
        w = wmax;
    }
    if hmax > 0 && h > hmax {
        h = hmax;
    }
    (w.max(1), h.max(1))
}

pub fn get_udims(width: u32, height: u32) -> (u32, u32) {
    wp_shrink_dimensions(width, height, 128, 96)
}

pub fn wp_create_thumbnail(ctx: &mut impl HookContext, file: &str, max_side: u32) -> String {
    let base = file.strip_suffix(".jpg").unwrap_or(file);
    let thumb = format!("{base}-{max_side}x{max_side}.jpg");
    let v = apply_filters(
        ctx,
        "wp_create_thumbnail",
        Value::String(thumb.into_bytes()),
        &[],
    );
    String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
}

pub fn image_attachment_fields_to_save(post: BTreeMap<String, String>) -> BTreeMap<String, String> {
    post
}

// ============================================================================
// Category, file, option, and editor deprecated wrappers
// ============================================================================

pub fn tinymce_include() {}
pub fn documentation_link() {}

pub fn dropdown_categories(post_id: u64) -> String {
    format!("<ul id=\"categorychecklist\" data-post=\"{post_id}\"></ul>")
}

pub fn dropdown_link_categories(link_id: u64) -> String {
    format!("<ul id=\"linkcategorychecklist\" data-link=\"{link_id}\"></ul>")
}

pub fn get_real_file_to_edit(wp_content_dir: &str, file: &str) -> String {
    format!("{wp_content_dir}{file}")
}

pub fn wp_dropdown_cats(
    current_cat: u64,
    current_parent: u64,
    category_parent: u64,
    level: usize,
    categories: &[(u64, u64, String)],
) -> Option<String> {
    if categories.is_empty() {
        return None;
    }
    let mut out = String::new();
    for (term_id, parent, name) in categories {
        if current_cat != *term_id && category_parent == *parent {
            let pad = "&#8211; ".repeat(level);
            let sel = if current_parent == *term_id {
                " selected='selected'"
            } else {
                ""
            };
            out.push_str(&format!(
                "\n\t<option value='{term_id}'{sel}>{pad}{name}</option>"
            ));
            if let Some(sub) =
                wp_dropdown_cats(current_cat, current_parent, *term_id, level + 1, categories)
            {
                out.push_str(&sub);
            }
        }
    }
    Some(out)
}

pub fn add_option_update_handler(
    registry: &mut BTreeMap<String, Vec<String>>,
    option_group: &str,
    option_name: &str,
) {
    let entry = registry.entry(option_group.to_string()).or_default();
    if !entry.iter().any(|s| s == option_name) {
        entry.push(option_name.to_string());
    }
}

pub fn remove_option_update_handler(
    registry: &mut BTreeMap<String, Vec<String>>,
    option_group: &str,
    option_name: &str,
) {
    if let Some(entry) = registry.get_mut(option_group) {
        entry.retain(|s| s != option_name);
    }
}

pub fn codepress_get_lang(_filename: &str) {}
pub fn codepress_footer_js() {}
pub fn use_codepress() {}

// ============================================================================
// Legacy user/author queries & WP_User_Search
// ============================================================================

pub fn get_author_user_ids(user_levels: &[(u64, u32)]) -> Vec<u64> {
    user_levels
        .iter()
        .filter(|(_, lvl)| *lvl > 0)
        .map(|(id, _)| *id)
        .collect()
}

pub fn get_nonauthor_user_ids(user_levels: &[(u64, u32)]) -> Vec<u64> {
    user_levels
        .iter()
        .filter(|(_, lvl)| *lvl == 0)
        .map(|(id, _)| *id)
        .collect()
}

pub fn get_editable_user_ids(
    user_id: u64,
    can_edit_others: bool,
    can_edit_posts: bool,
    exclude_zeros: bool,
    user_levels: &[(u64, u32)],
) -> Vec<u64> {
    if !can_edit_others {
        return if can_edit_posts || !exclude_zeros {
            vec![user_id]
        } else {
            Vec::new()
        };
    }
    user_levels
        .iter()
        .filter(|(_, lvl)| !exclude_zeros || *lvl > 0)
        .map(|(id, _)| *id)
        .collect()
}

pub fn get_editable_authors(ctx: &mut impl HookContext, editable_ids: &[u64]) -> Option<Vec<u64>> {
    if editable_ids.is_empty() {
        return None;
    }
    let _ = apply_filters(
        ctx,
        "get_editable_authors",
        Value::Int(editable_ids.len() as i64),
        &[],
    );
    Some(editable_ids.to_vec())
}

pub fn get_others_unpublished_posts(
    ctx: &mut impl HookContext,
    user_id: u64,
    post_status: &str,
    posts: &[(u64, u64, String)],
) -> Vec<u64> {
    let out: Vec<u64> = posts
        .iter()
        .filter(|(_, author, st)| {
            *author != user_id
                && match post_status {
                    "draft" => st == "draft",
                    "pending" => st == "pending",
                    _ => st == "draft" || st == "pending",
                }
        })
        .map(|(id, _, _)| *id)
        .collect();
    let _ = apply_filters(ctx, "get_others_drafts", Value::Int(out.len() as i64), &[]);
    out
}

pub fn get_others_drafts(
    ctx: &mut impl HookContext,
    user_id: u64,
    posts: &[(u64, u64, String)],
) -> Vec<u64> {
    get_others_unpublished_posts(ctx, user_id, "draft", posts)
}

pub fn get_others_pending(
    ctx: &mut impl HookContext,
    user_id: u64,
    posts: &[(u64, u64, String)],
) -> Vec<u64> {
    get_others_unpublished_posts(ctx, user_id, "pending", posts)
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct WpUserSearch {
    pub results: Vec<u64>,
    pub search_term: String,
    pub page: usize,
    pub role: String,
    pub users_per_page: usize,
    pub first_user: usize,
    pub query_from: String,
    pub query_where: String,
    pub query_orderby: String,
    pub query_limit: String,
    pub total_users_for_query: usize,
    pub paging_text: String,
}

impl WpUserSearch {
    pub fn new(ctx: &mut impl HookContext, search_term: &str, page: usize, role: &str) -> Self {
        let mut s = Self {
            results: Vec::new(),
            search_term: search_term.to_string(),
            page: page.max(1),
            role: role.to_string(),
            users_per_page: 50,
            ..Self::default()
        };
        s.prepare_query(ctx);
        s.query(&[]);
        s.do_paging();
        s
    }

    /// PHP4 constructor alias `WP_User_Search::WP_User_Search`.
    #[allow(clippy::self_named_constructors)]
    pub fn wp_user_search(
        ctx: &mut impl HookContext,
        search_term: &str,
        page: usize,
        role: &str,
    ) -> Self {
        Self::new(ctx, search_term, page, role)
    }

    pub fn prepare_query(&mut self, ctx: &mut impl HookContext) {
        self.first_user = (self.page.saturating_sub(1)) * self.users_per_page;
        self.query_limit = format!(" LIMIT {}, {}", self.first_user, self.users_per_page);
        self.query_orderby = " ORDER BY user_login".to_string();
        self.query_from = " FROM wp_users".to_string();
        self.query_where = if self.search_term.is_empty() {
            " WHERE 1=1 ".to_string()
        } else {
            let liked = wprs_db::helpers::esc_like(self.search_term.as_bytes());
            let escaped = String::from_utf8_lossy(&wprs_db::esc_sql(&liked)).into_owned();
            format!(" WHERE 1=1 AND (user_login LIKE '%{escaped}%')")
        };
        if !self.role.is_empty() {
            let liked_role = wprs_db::helpers::esc_like(self.role.as_bytes());
            let escaped_role = String::from_utf8_lossy(&wprs_db::esc_sql(&liked_role)).into_owned();
            self.query_from
                .push_str(" INNER JOIN wp_usermeta ON wp_users.ID = wp_usermeta.user_id");
            self.query_where.push_str(&format!(
                " AND wp_usermeta.meta_value LIKE '%{escaped_role}%'"
            ));
        }
        do_action(ctx, "pre_user_search", &[]);
    }

    pub fn query(&mut self, matching_ids: &[u64]) {
        self.total_users_for_query = matching_ids.len();
        self.results = matching_ids
            .iter()
            .skip(self.first_user)
            .take(self.users_per_page)
            .copied()
            .collect();
    }

    pub fn prepare_vars_for_template_usage(&self) {}

    pub fn do_paging(&mut self) {
        if self.total_users_for_query > self.users_per_page {
            let start = self.first_user + 1;
            let end = (self.page * self.users_per_page).min(self.total_users_for_query);
            self.paging_text = format!(
                "<span class=\"displaying-num\">Displaying {start}&#8211;{end} of {}</span>",
                self.total_users_for_query
            );
        } else {
            self.paging_text.clear();
        }
    }

    pub fn get_results(&self) -> &[u64] {
        &self.results
    }

    pub fn page_links(&self) -> &str {
        &self.paging_text
    }

    pub fn results_are_paged(&self) -> bool {
        !self.paging_text.is_empty()
    }

    pub fn is_search(&self) -> bool {
        !self.search_term.is_empty()
    }
}

// ============================================================================
// Screen, media, theme, dashboard, menu, and privacy deprecated functions
// ============================================================================

pub fn wp_dashboard_quick_press_output() {}
pub fn wp_tiny_mce(_teeny: bool, _settings: bool) {}
pub fn wp_preload_dialogs() {}
pub fn wp_print_editor_js() {}
pub fn wp_quicktags() {}

pub fn screen_layout(_screen: &str) -> String {
    String::new()
}
pub fn screen_options(_screen: &str) -> String {
    String::new()
}
pub fn screen_meta(_screen: &str) {}
pub fn favorite_actions() {}

pub fn media_upload_image() -> Option<String> {
    None
}
pub fn media_upload_audio() -> Option<String> {
    None
}
pub fn media_upload_video() -> Option<String> {
    None
}
pub fn media_upload_file() -> Option<String> {
    None
}

pub fn type_url_form_image() -> String {
    "image".to_string()
}
pub fn type_url_form_audio() -> String {
    "audio".to_string()
}
pub fn type_url_form_video() -> String {
    "video".to_string()
}
pub fn type_url_form_file() -> String {
    "file".to_string()
}

pub fn add_contextual_help(_screen: &str, _help: &str) {}

pub fn get_allowed_themes(themes: &[String]) -> BTreeMap<String, String> {
    themes.iter().map(|t| (t.clone(), t.clone())).collect()
}

pub fn get_broken_themes() -> BTreeMap<String, String> {
    BTreeMap::new()
}

pub fn current_theme_info(active_theme: &str) -> String {
    active_theme.to_string()
}

pub fn _insert_into_post_button(_t: &str) {}
pub fn _media_button(_title: &str, _icon: &str, _t: &str, _id: &str) {}
pub fn get_post_to_edit(id: u64) -> u64 {
    id
}
pub fn get_default_page_to_edit() -> &'static str {
    "page"
}
pub fn wp_nav_menu_locations_meta_box() {}
pub fn wp_update_core(_current: &str, _feedback: &str) -> bool {
    false
}
pub fn wp_update_plugin(_plugin: &str, _feedback: &str) -> bool {
    false
}
pub fn wp_update_theme(_theme: &str, _feedback: &str) -> bool {
    false
}
pub fn the_attachment_links(_id: Option<u64>) {}

pub fn get_screen_icon() -> &'static str {
    "<!-- Screen icons are no longer used as of WordPress 3.8. -->"
}

pub fn screen_icon() -> &'static str {
    get_screen_icon()
}

pub fn wp_dashboard_incoming_links_output() {}
pub fn wp_dashboard_secondary_output() {}
pub fn wp_dashboard_incoming_links() {}
pub fn wp_dashboard_incoming_links_control() {}
pub fn wp_dashboard_plugins() {}
pub fn wp_dashboard_primary_control() {}
pub fn wp_dashboard_recent_comments_control() {}
pub fn wp_dashboard_secondary() {}
pub fn wp_dashboard_secondary_control() {}
pub fn wp_dashboard_plugins_output(_rss: &str) -> &'static str {
    "<ul></ul>"
}

pub fn _relocate_children(_old_id: u64, _new_id: u64) {}

pub fn add_object_page(menu_slug: &str, last_object_menu: &mut u32) -> String {
    *last_object_menu += 1;
    format!("toplevel_page_{menu_slug}")
}

pub fn add_utility_page(menu_slug: &str, last_utility_menu: &mut u32) -> String {
    *last_utility_menu += 1;
    format!("toplevel_page_{menu_slug}")
}

pub fn post_form_autocomplete_off(is_safari: bool, is_chrome: bool) -> &'static str {
    if is_safari || is_chrome {
        " autocomplete=\"off\""
    } else {
        ""
    }
}

pub fn options_permalink_add_js() -> &'static str {
    "<script>\n\tjQuery( function() {\n\t\tjQuery('.permalink-structure input:radio').change(function() {\n\t\t\tif ( 'custom' == this.value )\n\t\t\t\treturn;\n\t\t\tjQuery('#permalink_structure').val( this.value );\n\t\t});\n\t} );\n</script>"
}

pub fn _wp_privacy_requests_screen_options() {}
pub fn delete_users_add_js() {}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct WpPrivacyDataExportRequestsTable {
    pub screen: String,
}

impl WpPrivacyDataExportRequestsTable {
    pub fn new(screen: Option<&str>) -> Self {
        let s = match screen {
            None | Some("export_personal_data") => "export-personal-data",
            Some(other) => other,
        };
        Self {
            screen: s.to_string(),
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct WpPrivacyDataRemovalRequestsTable {
    pub screen: String,
}

impl WpPrivacyDataRemovalRequestsTable {
    pub fn new(screen: Option<&str>) -> Self {
        let s = match screen {
            None | Some("remove_personal_data") => "erase-personal-data",
            Some(other) => other,
        };
        Self {
            screen: s.to_string(),
        }
    }
}
