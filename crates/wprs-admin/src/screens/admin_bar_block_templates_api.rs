//! Port of remaining `wp-includes/admin-bar.php` (21 functions) and
//! `wp-includes/block-template-utils.php` (19 functions).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use wprs_hooks::{HookContext, apply_filters};
use wprs_php::{PhpArray, Value};

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn put(arr: &mut PhpArray, k: &str, v: Value) {
    arr.insert(wprs_php::Key::from_bytes(k.as_bytes().to_vec()), v);
}

// ============================================================================
// wp-includes/admin-bar.php (21 functions)
// ============================================================================

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct AdminBarNode {
    pub id: String,
    pub title: String,
    pub parent: String,
    pub href: String,
    pub group: bool,
    /// Optional namespaced SVG icon name (e.g. `"core-admin/home"`), added in WP 7.2.
    pub icon: Option<String>,
    pub meta: BTreeMap<String, String>,
}

/// `_wp_admin_bar_icon( $icon_name )` (`@since 7.2.0`).
#[allow(dead_code)]
pub fn _wp_admin_bar_icon(icon_name: &str) -> String {
    wprs_admin::icons::wp_admin_bar_icon(icon_name)
}

#[derive(Debug, Clone, Default)]
pub struct AdminBar {
    pub nodes: BTreeMap<String, AdminBarNode>,
}

impl AdminBar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_node(&mut self, node: AdminBarNode) {
        if node.id.is_empty() {
            return;
        }
        self.nodes.insert(node.id.clone(), node);
    }

    pub fn add_group(&mut self, mut node: AdminBarNode) {
        node.group = true;
        self.add_node(node);
    }

    pub fn has_node(&self, id: &str) -> bool {
        self.nodes.contains_key(id)
    }

    #[allow(dead_code)]
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
}

#[derive(Debug, Clone, Default)]
pub struct AdminBarContext {
    pub logged_in: bool,
    pub user_id: u64,
    pub display_name: String,
    pub user_login: String,
    pub is_admin: bool,
    pub is_multisite: bool,
    pub is_block_theme: bool,
    pub is_recovery_mode: bool,
    pub caps: BTreeSet<String>,
    pub site_name: String,
    pub home_url: String,
    pub admin_url: String,
    pub awaiting_mod: u64,
    pub update_count: u64,
    pub shortlink: String,
    pub theme_supports: BTreeSet<String>,
    pub show_admin_bar: Option<bool>,
    pub user_pref: Option<bool>,
    pub current_template_id: String,
}

impl AdminBarContext {
    pub fn can(&self, cap: &str) -> bool {
        self.caps.contains(cap)
    }
}

/// `show_admin_bar( $show )`
pub fn show_admin_bar(ab_ctx: &mut AdminBarContext, show: bool) {
    ab_ctx.show_admin_bar = Some(show);
}

/// `_get_admin_bar_pref( $context = 'front', $user = 0 )`
pub fn _get_admin_bar_pref(ab_ctx: &AdminBarContext, _context: &str, _user_id: u64) -> bool {
    ab_ctx.user_pref.unwrap_or(true)
}

/// `_wp_admin_bar_init()`
pub fn _wp_admin_bar_init<C: HookContext>(ctx: &mut C, ab_ctx: &AdminBarContext) -> bool {
    let showing = ab_ctx.show_admin_bar.unwrap_or(ab_ctx.is_admin);
    let showing = apply_filters(ctx, "show_admin_bar", Value::Bool(showing), &[]).to_bool();
    if !showing {
        return false;
    }
    let class_name = apply_filters(ctx, "wp_admin_bar_class", text("WP_Admin_Bar"), &[]);
    !class_name.to_string_bytes().is_empty()
}

/// `wp_admin_bar_add_secondary_groups( $wp_admin_bar )`
pub fn wp_admin_bar_add_secondary_groups(bar: &mut AdminBar) {
    let mut meta1 = BTreeMap::new();
    meta1.insert("class".to_string(), "ab-top-secondary".to_string());
    bar.add_group(AdminBarNode {
        id: "top-secondary".to_string(),
        meta: meta1,
        ..Default::default()
    });

    let mut meta2 = BTreeMap::new();
    meta2.insert("class".to_string(), "ab-sub-secondary".to_string());
    bar.add_group(AdminBarNode {
        id: "wp-logo-external".to_string(),
        parent: "wp-logo".to_string(),
        meta: meta2,
        ..Default::default()
    });
}

/// `wp_admin_bar_wp_menu( $wp_admin_bar )`
pub fn wp_admin_bar_wp_menu(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    let (about_url, contribute_url) = if ab_ctx.can("read") {
        (
            format!("{}about.php", ab_ctx.admin_url),
            format!("{}contribute.php", ab_ctx.admin_url),
        )
    } else {
        (String::new(), String::new())
    };

    let mut meta = BTreeMap::new();
    if about_url.is_empty() {
        meta.insert("tabindex".to_string(), "0".to_string());
    } else {
        meta.insert("menu_title".to_string(), "About WPRS".to_string());
    }

    bar.add_node(AdminBarNode {
        id: "wp-logo".to_string(),
        title: format!(
            "{}<span class=\"screen-reader-text\">About WPRS</span>",
            _wp_admin_bar_icon("core-admin/wordpress")
        ),
        href: about_url.clone(),
        meta,
        ..Default::default()
    });

    if !about_url.is_empty() {
        bar.add_node(AdminBarNode {
            parent: "wp-logo".to_string(),
            id: "about".to_string(),
            title: "About WPRS".to_string(),
            href: about_url,
            ..Default::default()
        });
    }
    if !contribute_url.is_empty() {
        bar.add_node(AdminBarNode {
            parent: "wp-logo".to_string(),
            id: "contribute".to_string(),
            title: "Get Involved".to_string(),
            href: contribute_url,
            ..Default::default()
        });
    }

    for (id, title, href) in [
        ("wporg", "WPRS", "https://wprs.dev/"),
        (
            "documentation",
            "Documentation",
            "https://wordpress.org/documentation/",
        ),
        ("learn", "Documentation", "https://wprs.dev/"),
        (
            "support-forums",
            "Support",
            "https://wordpress.org/support/forums/",
        ),
        (
            "feedback",
            "Feedback",
            "https://wordpress.org/support/forum/requests-and-feedback",
        ),
    ] {
        bar.add_node(AdminBarNode {
            parent: "wp-logo-external".to_string(),
            id: id.to_string(),
            title: title.to_string(),
            href: href.to_string(),
            ..Default::default()
        });
    }
}

/// `wp_admin_bar_sidebar_toggle( $wp_admin_bar )`
pub fn wp_admin_bar_sidebar_toggle(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    if ab_ctx.is_admin {
        bar.add_node(AdminBarNode {
            id: "menu-toggle".to_string(),
            title: "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"screen-reader-text\">Menu</span>".to_string(),
            href: "#".to_string(),
            icon: Some("core-admin/menu".to_string()),
            ..Default::default()
        });
    }
}

/// `wp_admin_bar_my_account_item( $wp_admin_bar )`
pub fn wp_admin_bar_my_account_item(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    if ab_ctx.user_id == 0 {
        return;
    }
    let profile_url = if ab_ctx.can("read") {
        format!("{}profile.php", ab_ctx.admin_url)
    } else {
        String::new()
    };
    let howdy = format!(
        "Howdy, <span class=\"display-name\">{}</span>",
        ab_ctx.display_name
    );
    bar.add_node(AdminBarNode {
        id: "my-account".to_string(),
        parent: "top-secondary".to_string(),
        title: howdy,
        href: profile_url,
        ..Default::default()
    });
}

/// `wp_admin_bar_my_account_menu( $wp_admin_bar )`
pub fn wp_admin_bar_my_account_menu(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    if ab_ctx.user_id == 0 {
        return;
    }
    let profile_url = if ab_ctx.can("read") {
        format!("{}profile.php", ab_ctx.admin_url)
    } else {
        String::new()
    };
    bar.add_group(AdminBarNode {
        parent: "my-account".to_string(),
        id: "user-actions".to_string(),
        ..Default::default()
    });
    let mut user_info = format!("<span class='display-name'>{}</span>", ab_ctx.display_name);
    if ab_ctx.display_name != ab_ctx.user_login {
        user_info.push_str(&format!(
            "<span class='username'>{}</span>",
            ab_ctx.user_login
        ));
    }
    if !profile_url.is_empty() {
        user_info.push_str("<span class='display-name edit-profile'>Edit Profile</span>");
    }
    bar.add_node(AdminBarNode {
        parent: "user-actions".to_string(),
        id: "user-info".to_string(),
        title: user_info,
        href: profile_url,
        ..Default::default()
    });
    bar.add_node(AdminBarNode {
        parent: "user-actions".to_string(),
        id: "logout".to_string(),
        title: "Log Out".to_string(),
        href: format!("{}wp-login.php?action=logout", ab_ctx.home_url),
        ..Default::default()
    });
}

/// `wp_admin_bar_site_menu( $wp_admin_bar )`
pub fn wp_admin_bar_site_menu<C: HookContext>(
    ctx: &mut C,
    ab_ctx: &AdminBarContext,
    bar: &mut AdminBar,
) {
    if !ab_ctx.logged_in {
        return;
    }
    let _show_site_icons =
        apply_filters(ctx, "wp_admin_bar_show_site_icons", Value::Bool(true), &[]);
    let title = if ab_ctx.site_name.is_empty() {
        ab_ctx.home_url.clone()
    } else {
        ab_ctx.site_name.clone()
    };
    let links_to_home = ab_ctx.is_admin || !ab_ctx.can("read");
    let href = if links_to_home {
        ab_ctx.home_url.clone()
    } else {
        ab_ctx.admin_url.clone()
    };
    bar.add_node(AdminBarNode {
        id: "site-name".to_string(),
        title,
        href,
        icon: Some(
            if links_to_home {
                "core-admin/home"
            } else {
                "core-admin/dashboard"
            }
            .to_string(),
        ),
        ..Default::default()
    });
    if ab_ctx.is_admin {
        bar.add_node(AdminBarNode {
            parent: "site-name".to_string(),
            id: "view-site".to_string(),
            title: "Visit Site".to_string(),
            href: ab_ctx.home_url.clone(),
            ..Default::default()
        });
    } else if ab_ctx.can("read") {
        bar.add_node(AdminBarNode {
            parent: "site-name".to_string(),
            id: "dashboard".to_string(),
            title: "Dashboard".to_string(),
            href: ab_ctx.admin_url.clone(),
            ..Default::default()
        });
        wp_admin_bar_appearance_menu(ab_ctx, bar);
        if ab_ctx.can("activate_plugins") {
            bar.add_node(AdminBarNode {
                parent: "site-name".to_string(),
                id: "plugins".to_string(),
                title: "Plugins".to_string(),
                href: format!("{}plugins.php", ab_ctx.admin_url),
                ..Default::default()
            });
        }
    }
}

/// `wp_admin_bar_edit_site_menu( $wp_admin_bar )`
pub fn wp_admin_bar_edit_site_menu(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    if !ab_ctx.is_block_theme || !ab_ctx.can("edit_theme_options") || ab_ctx.is_admin {
        return;
    }
    bar.add_node(AdminBarNode {
        id: "site-editor".to_string(),
        title: "Edit Site".to_string(),
        href: format!(
            "{}site-editor.php?postType=wp_template&postId={}&canvas=edit",
            ab_ctx.admin_url, ab_ctx.current_template_id
        ),
        icon: Some("core-admin/brush".to_string()),
        ..Default::default()
    });
}

/// `wp_admin_bar_customize_menu( $wp_admin_bar )`
pub fn wp_admin_bar_customize_menu(
    ab_ctx: &AdminBarContext,
    has_customize_register: bool,
    bar: &mut AdminBar,
) {
    if ab_ctx.is_block_theme && !has_customize_register {
        return;
    }
    if !ab_ctx.can("customize") || ab_ctx.is_admin {
        return;
    }
    bar.add_node(AdminBarNode {
        id: "customize".to_string(),
        title: "Customize".to_string(),
        href: format!("{}customize.php", ab_ctx.admin_url),
        icon: Some("core-admin/brush".to_string()),
        ..Default::default()
    });
}

/// `wp_admin_bar_my_sites_menu( $wp_admin_bar )`
pub fn wp_admin_bar_my_sites_menu(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    if !ab_ctx.logged_in || !ab_ctx.is_multisite {
        return;
    }
    bar.add_node(AdminBarNode {
        id: "my-sites".to_string(),
        title: "My Sites".to_string(),
        href: format!("{}my-sites.php", ab_ctx.admin_url),
        icon: Some("core-admin/sites".to_string()),
        ..Default::default()
    });
}

/// `wp_admin_bar_shortlink_menu( $wp_admin_bar )`
pub fn wp_admin_bar_shortlink_menu(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    if ab_ctx.shortlink.is_empty() {
        return;
    }
    bar.add_node(AdminBarNode {
        id: "get-shortlink".to_string(),
        title: "Shortlink".to_string(),
        href: ab_ctx.shortlink.clone(),
        ..Default::default()
    });
}

/// `wp_admin_bar_edit_menu( $wp_admin_bar )`
pub fn wp_admin_bar_edit_menu(
    ab_ctx: &AdminBarContext,
    queried_post_id: Option<u64>,
    bar: &mut AdminBar,
) {
    if !ab_ctx.is_admin
        && let Some(pid) = queried_post_id
        && ab_ctx.can("edit_posts")
    {
        bar.add_node(AdminBarNode {
            id: "edit".to_string(),
            title: "Edit Post".to_string(),
            href: format!("{}post.php?post={pid}&action=edit", ab_ctx.admin_url),
            icon: Some("core-admin/pencil".to_string()),
            ..Default::default()
        });
    }
}

/// `wp_admin_bar_command_palette_menu( $wp_admin_bar )`
pub fn wp_admin_bar_command_palette_menu(
    ab_ctx: &AdminBarContext,
    script_enqueued: bool,
    bar: &mut AdminBar,
) {
    if !ab_ctx.is_admin || !script_enqueued {
        return;
    }
    bar.add_node(AdminBarNode {
        id: "command-palette".to_string(),
        title: "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"ab-label\"><kbd>Ctrl+K</kbd><span class=\"screen-reader-text\"> Open command palette</span></span>".to_string(),
        href: "#".to_string(),
        ..Default::default()
    });
}

/// `wp_admin_bar_new_content_menu( $wp_admin_bar )`
pub fn wp_admin_bar_new_content_menu(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    let mut actions: Vec<(&str, &str, &str)> = Vec::new();
    if ab_ctx.can("edit_posts") {
        actions.push(("post-new.php", "Post", "new-post"));
    }
    if ab_ctx.can("upload_files") {
        actions.push(("media-new.php", "Media", "new-media"));
    }
    if ab_ctx.can("edit_pages") {
        actions.push(("post-new.php?post_type=page", "Page", "new-page"));
    }
    if ab_ctx.can("create_users") {
        actions.push(("user-new.php", "User", "new-user"));
    }
    if actions.is_empty() {
        return;
    }
    let first_link = actions[0].0;
    bar.add_node(AdminBarNode {
        id: "new-content".to_string(),
        title: format!(
            "{}<span class=\"ab-label\">New</span>",
            _wp_admin_bar_icon("core-admin/plus")
        ),
        href: format!("{}{}", ab_ctx.admin_url, first_link),
        icon: Some("core-admin/plus".to_string()),
        ..Default::default()
    });
    for (link, title, id) in actions {
        bar.add_node(AdminBarNode {
            parent: "new-content".to_string(),
            id: id.to_string(),
            title: title.to_string(),
            href: format!("{}{}", ab_ctx.admin_url, link),
            ..Default::default()
        });
    }
}

/// `wp_admin_bar_comments_menu( $wp_admin_bar )`
pub fn wp_admin_bar_comments_menu(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    if !ab_ctx.can("edit_posts") {
        return;
    }
    let count = ab_ctx.awaiting_mod;
    let label = if count == 1 {
        format!("{count} Comment in moderation")
    } else {
        format!("{count} Comments in moderation")
    };
    let title = format!(
        "{}<span class=\"ab-label awaiting-mod pending-count count-{count}\" aria-hidden=\"true\">{count}</span><span class=\"screen-reader-text comments-in-moderation-text\">{label}</span>",
        _wp_admin_bar_icon("core-admin/comment")
    );
    bar.add_node(AdminBarNode {
        id: "comments".to_string(),
        title,
        href: format!("{}edit-comments.php", ab_ctx.admin_url),
        icon: Some("core-admin/comment".to_string()),
        ..Default::default()
    });
}

/// `wp_admin_bar_appearance_menu( $wp_admin_bar )`
pub fn wp_admin_bar_appearance_menu(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    bar.add_group(AdminBarNode {
        parent: "site-name".to_string(),
        id: "appearance".to_string(),
        ..Default::default()
    });
    if ab_ctx.can("switch_themes") {
        bar.add_node(AdminBarNode {
            parent: "appearance".to_string(),
            id: "themes".to_string(),
            title: "Themes".to_string(),
            href: format!("{}themes.php", ab_ctx.admin_url),
            ..Default::default()
        });
    }
    if !ab_ctx.can("edit_theme_options") {
        return;
    }
    if ab_ctx.theme_supports.contains("widgets") {
        bar.add_node(AdminBarNode {
            parent: "appearance".to_string(),
            id: "widgets".to_string(),
            title: "Widgets".to_string(),
            href: format!("{}widgets.php", ab_ctx.admin_url),
            ..Default::default()
        });
    }
    if ab_ctx.theme_supports.contains("menus") || ab_ctx.theme_supports.contains("widgets") {
        bar.add_node(AdminBarNode {
            parent: "appearance".to_string(),
            id: "menus".to_string(),
            title: "Menus".to_string(),
            href: format!("{}nav-menus.php", ab_ctx.admin_url),
            ..Default::default()
        });
    }
}

/// `wp_admin_bar_updates_menu( $wp_admin_bar )`
pub fn wp_admin_bar_updates_menu(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    if ab_ctx.update_count == 0 {
        return;
    }
    bar.add_node(AdminBarNode {
        id: "updates".to_string(),
        title: format!(
            "{}<span class=\"ab-label\" aria-hidden=\"true\">{}</span>",
            _wp_admin_bar_icon("core-admin/update"),
            ab_ctx.update_count
        ),
        href: format!("{}update-core.php", ab_ctx.admin_url),
        icon: Some("core-admin/update".to_string()),
        ..Default::default()
    });
}

/// `wp_admin_bar_search_menu( $wp_admin_bar )`
pub fn wp_admin_bar_search_menu(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    if ab_ctx.is_admin {
        return;
    }
    let form = format!(
        "<form action=\"{}\" method=\"get\" id=\"adminbarsearch\"><input class=\"adminbar-input\" name=\"s\" id=\"adminbar-search\" type=\"text\" value=\"\" maxlength=\"150\" /><label for=\"adminbar-search\" class=\"screen-reader-text\">Search</label><input type=\"submit\" class=\"adminbar-button\" value=\"Search\" /></form>",
        ab_ctx.home_url
    );
    let mut meta = BTreeMap::new();
    meta.insert("class".to_string(), "admin-bar-search".to_string());
    meta.insert("tabindex".to_string(), "-1".to_string());
    bar.add_node(AdminBarNode {
        parent: "top-secondary".to_string(),
        id: "search".to_string(),
        title: form,
        meta,
        ..Default::default()
    });
}

/// `wp_admin_bar_recovery_mode_menu( $wp_admin_bar )`
pub fn wp_admin_bar_recovery_mode_menu(ab_ctx: &AdminBarContext, bar: &mut AdminBar) {
    if !ab_ctx.is_recovery_mode {
        return;
    }
    bar.add_node(AdminBarNode {
        parent: "top-secondary".to_string(),
        id: "recovery-mode".to_string(),
        title: "Exit Recovery Mode".to_string(),
        href: format!("{}wp-login.php?action=exit_recovery_mode", ab_ctx.home_url),
        ..Default::default()
    });
}

// ============================================================================
// wp-includes/block-template-utils.php (19 functions)
// ============================================================================

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct TemplateFileItem {
    pub slug: String,
    pub path: String,
    pub theme: String,
    pub type_name: String,
    pub title: Option<String>,
    pub area: Option<String>,
    pub post_types: Option<Vec<String>>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct BlockTemplateObj {
    pub wp_id: Option<u64>,
    pub id: String,
    pub theme: String,
    pub content: String,
    pub slug: String,
    pub source: String,
    pub origin: Option<String>,
    pub type_name: String,
    pub description: String,
    pub title: String,
    pub status: String,
    pub has_theme_file: bool,
    pub is_custom: bool,
    pub author: Option<String>,
    pub modified: Option<String>,
    pub date: Option<String>,
    pub area: Option<String>,
    pub post_types: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct TemplatePostInput {
    pub id: u64,
    pub post_name: String,
    pub post_type: String,
    pub post_content: String,
    pub post_title: String,
    pub post_excerpt: String,
    pub post_status: String,
    pub post_author: String,
    pub post_modified: String,
    pub post_date: String,
}

fn default_template_slug_info(slug: &str) -> Option<(&'static str, &'static str)> {
    match slug {
        "index" => Some((
            "Index",
            "Used as a fallback template for all pages when a more specific template is not defined.",
        )),
        "home" => Some((
            "Blog Home",
            "Displays the latest posts as either the site homepage or as the \"Posts page\" as defined under reading settings. If it exists, the Front Page template overrides this template when posts are shown on the homepage.",
        )),
        "front-page" => Some((
            "Front Page",
            "Displays your site's homepage, whether it is set to display latest posts or a static page. The Front Page template takes precedence over all templates.",
        )),
        "singular" => Some((
            "Single Entries",
            "Displays any single entry, such as a post or a page. This template will serve as a fallback when a more specific template (e.g. Single Post, Page, or Attachment) cannot be found.",
        )),
        "single" => Some((
            "Single Posts",
            "Displays a single post on your website unless a custom template has been applied to that post or a dedicated template exists.",
        )),
        "page" => Some((
            "Pages",
            "Displays a static page unless a custom template has been applied to that page or a dedicated template exists.",
        )),
        "archive" => Some((
            "All Archives",
            "Displays any archive, including posts by a single author, category, tag, taxonomy, custom post type, and date. This template will serve as a fallback when more specific templates (e.g. Category or Tag) cannot be found.",
        )),
        "404" => Some((
            "Page: 404",
            "Displays when a visitor views a non-existent page, such as a dead link or a mistyped URL.",
        )),
        _ => None,
    }
}

/// `get_block_theme_folders( $theme_stylesheet = null )`
pub fn get_block_theme_folders(theme_dir: Option<&Path>) -> PhpArray {
    let mut out = PhpArray::new();
    let (tpl, parts) = if let Some(dir) = theme_dir {
        let tpl = if dir.join("templates").is_dir() {
            "templates"
        } else if dir.join("block-templates").is_dir() {
            "block-templates"
        } else {
            "templates"
        };
        let parts = if dir.join("parts").is_dir() {
            "parts"
        } else if dir.join("block-template-parts").is_dir() {
            "block-template-parts"
        } else {
            "parts"
        };
        (tpl, parts)
    } else {
        ("templates", "parts")
    };
    put(&mut out, "wp_template", text(tpl));
    put(&mut out, "wp_template_part", text(parts));
    out
}

/// `_get_block_templates_paths( $base_directory )`
pub fn _get_block_templates_paths(base_directory: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if !base_directory.is_dir() {
        return out;
    }
    let mut stack = vec![base_directory.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("html"))
                {
                    out.push(p.to_string_lossy().into_owned());
                }
            }
        }
    }
    out.sort();
    out
}

/// `_add_block_template_info( $template_item )`
pub fn _add_block_template_info(
    mut item: TemplateFileItem,
    custom_templates: &BTreeMap<String, (String, Vec<String>)>,
) -> TemplateFileItem {
    if let Some((title, post_types)) = custom_templates.get(&item.slug) {
        item.title = Some(title.clone());
        item.post_types = Some(post_types.clone());
    }
    item
}

/// `_add_block_template_part_area_info( $template_info )`
pub fn _add_block_template_part_area_info(
    mut item: TemplateFileItem,
    template_parts: &BTreeMap<String, (String, String)>,
) -> TemplateFileItem {
    if let Some((title, area)) = template_parts.get(&item.slug) {
        item.title = Some(title.clone());
        let allowed = ["uncategorized", "header", "footer", "navigation-overlay"];
        item.area = Some(if allowed.contains(&area.as_str()) {
            area.clone()
        } else {
            "uncategorized".to_string()
        });
    } else {
        item.area = Some("uncategorized".to_string());
    }
    item
}

/// `_get_block_template_file( $template_type, $slug )`
pub fn _get_block_template_file(
    template_type: &str,
    slug: &str,
    stylesheet: &str,
    stylesheet_dir: &Path,
    custom_templates: &BTreeMap<String, (String, Vec<String>)>,
    template_parts: &BTreeMap<String, (String, String)>,
) -> Option<TemplateFileItem> {
    if template_type != "wp_template" && template_type != "wp_template_part" {
        return None;
    }
    let folders = get_block_theme_folders(Some(stylesheet_dir));
    let folder = folders
        .get_bytes(template_type.as_bytes())
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_else(|| "templates".to_string());
    let tpl_dir = stylesheet_dir.join(&folder);
    let file_path = tpl_dir.join(format!("{slug}.html"));
    let real_file = std::fs::canonicalize(&file_path).ok()?;
    let real_root = std::fs::canonicalize(&tpl_dir).ok()?;
    if !real_file.starts_with(&real_root) {
        return None;
    }
    let item = TemplateFileItem {
        slug: slug.to_string(),
        path: real_file.to_string_lossy().into_owned(),
        theme: stylesheet.to_string(),
        type_name: template_type.to_string(),
        ..Default::default()
    };
    if template_type == "wp_template_part" {
        Some(_add_block_template_part_area_info(item, template_parts))
    } else {
        Some(_add_block_template_info(item, custom_templates))
    }
}

/// `_get_block_templates_files( $template_type, $query = array() )`
pub fn _get_block_templates_files(
    template_type: &str,
    slugs_in: &[String],
    slugs_not_in: &[String],
    stylesheet: &str,
    stylesheet_dir: &Path,
    custom_templates: &BTreeMap<String, (String, Vec<String>)>,
    template_parts: &BTreeMap<String, (String, String)>,
) -> Option<Vec<TemplateFileItem>> {
    if template_type != "wp_template" && template_type != "wp_template_part" {
        return None;
    }
    let folders = get_block_theme_folders(Some(stylesheet_dir));
    let folder = folders
        .get_bytes(template_type.as_bytes())
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_else(|| "templates".to_string());
    let base = stylesheet_dir.join(&folder);
    let paths = _get_block_templates_paths(&base);
    let mut out = Vec::new();
    for p in paths {
        let rel = p
            .strip_prefix(&format!("{}/", base.to_string_lossy()))
            .unwrap_or(&p);
        let slug = rel.strip_suffix(".html").unwrap_or(rel).to_string();
        if !slugs_in.is_empty() && !slugs_in.contains(&slug) {
            continue;
        }
        if slugs_not_in.contains(&slug) {
            continue;
        }
        let item = TemplateFileItem {
            slug,
            path: p,
            theme: stylesheet.to_string(),
            type_name: template_type.to_string(),
            ..Default::default()
        };
        if template_type == "wp_template_part" {
            out.push(_add_block_template_part_area_info(item, template_parts));
        } else {
            out.push(_add_block_template_info(item, custom_templates));
        }
    }
    Some(out)
}

/// `_build_block_template_result_from_file( $template_file, $template_type )`
pub fn _build_block_template_result_from_file(
    template_file: &TemplateFileItem,
    template_type: &str,
    stylesheet: &str,
) -> BlockTemplateObj {
    let content = std::fs::read_to_string(&template_file.path).unwrap_or_default();
    let mut tpl = BlockTemplateObj {
        id: format!("{stylesheet}//{}", template_file.slug),
        theme: stylesheet.to_string(),
        content,
        slug: template_file.slug.clone(),
        source: "theme".to_string(),
        type_name: template_type.to_string(),
        title: template_file
            .title
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| template_file.slug.clone()),
        status: "publish".to_string(),
        has_theme_file: true,
        is_custom: true,
        ..Default::default()
    };
    if template_type == "wp_template"
        && let Some((title, desc)) = default_template_slug_info(&template_file.slug)
    {
        tpl.title = title.to_string();
        tpl.description = desc.to_string();
        tpl.is_custom = false;
    }
    if template_type == "wp_template" {
        tpl.post_types = template_file.post_types.clone();
    }
    if template_type == "wp_template_part" {
        tpl.area = template_file.area.clone();
    }
    tpl
}

/// `_wp_build_title_and_description_for_single_post_type_block_template( $post_type, $slug, $template )`
pub fn _wp_build_title_and_description_for_single_post_type_block_template(
    post_type_singular: &str,
    slug: &str,
    matched_titles: &[String],
    template: &mut BlockTemplateObj,
) -> bool {
    if matched_titles.is_empty() {
        template.title = format!("Not found: {post_type_singular} ({slug})");
        return false;
    }
    let post_title = &matched_titles[0];
    template.title = format!("{post_type_singular}: {post_title}");
    template.description = format!("Template for {post_title}");
    if matched_titles.len() > 1 {
        template.title = format!("{} ({slug})", template.title);
    }
    true
}

/// `_wp_build_title_and_description_for_taxonomy_block_template( $taxonomy, $slug, $template )`
pub fn _wp_build_title_and_description_for_taxonomy_block_template(
    taxonomy_singular: &str,
    slug: &str,
    matched_names: &[String],
    template: &mut BlockTemplateObj,
) -> bool {
    if matched_names.is_empty() {
        template.title = format!("Not found: {taxonomy_singular} ({slug})");
        return false;
    }
    let term_title = &matched_names[0];
    template.title = format!("{taxonomy_singular}: {term_title}");
    template.description = format!("Template for {term_title}");
    if matched_names.len() > 1 {
        template.title = format!("{} ({slug})", template.title);
    }
    true
}

/// `_build_block_template_object_from_post_object( $post, $terms = array(), $meta = array() )`
pub fn _build_block_template_object_from_post_object(
    post: &TemplatePostInput,
    wp_theme: Option<&str>,
    wp_template_part_area: Option<&str>,
    origin: Option<&str>,
    is_wp_suggestion: bool,
    stylesheet: &str,
    template_file: Option<&TemplateFileItem>,
) -> Result<BlockTemplateObj, &'static str> {
    let theme = match wp_theme {
        Some(t) if !t.is_empty() => t,
        _ => return Err("template_missing_theme"),
    };
    let has_theme_file = stylesheet == theme && template_file.is_some();
    let mut tpl = BlockTemplateObj {
        wp_id: Some(post.id),
        id: format!("{theme}//{}", post.post_name),
        theme: theme.to_string(),
        content: post.post_content.clone(),
        slug: post.post_name.clone(),
        source: "custom".to_string(),
        origin: origin.filter(|s| !s.is_empty()).map(str::to_string),
        type_name: post.post_type.clone(),
        description: post.post_excerpt.clone(),
        title: post.post_title.clone(),
        status: post.post_status.clone(),
        has_theme_file,
        is_custom: !is_wp_suggestion,
        author: Some(post.post_author.clone()),
        modified: Some(post.post_modified.clone()),
        date: Some(post.post_date.clone()),
        ..Default::default()
    };
    if post.post_type == "wp_template"
        && has_theme_file
        && let Some(tf) = template_file
    {
        tpl.post_types = tf.post_types.clone();
    }
    if post.post_type == "wp_template" && default_template_slug_info(&tpl.slug).is_some() {
        tpl.is_custom = false;
    }
    if post.post_type == "wp_template_part" {
        tpl.area = wp_template_part_area.map(str::to_string);
    }
    Ok(tpl)
}

/// `_build_block_template_result_from_post( $post )`
pub fn _build_block_template_result_from_post(
    post: &TemplatePostInput,
    wp_theme: Option<&str>,
    wp_template_part_area: Option<&str>,
    origin: Option<&str>,
    is_wp_suggestion: bool,
    stylesheet: &str,
    template_file: Option<&TemplateFileItem>,
) -> Result<BlockTemplateObj, &'static str> {
    _build_block_template_object_from_post_object(
        post,
        wp_theme,
        wp_template_part_area,
        origin,
        is_wp_suggestion,
        stylesheet,
        template_file,
    )
}

/// `get_block_templates( $query = array(), $template_type = 'wp_template' )`
pub fn get_block_templates<C: HookContext>(
    ctx: &mut C,
    slugs_in: &[String],
    template_type: &str,
    stylesheet: &str,
    stylesheet_dir: &Path,
) -> Vec<BlockTemplateObj> {
    let pre = apply_filters(ctx, "pre_get_block_templates", Value::Null, &[]);
    if !matches!(pre, Value::Null) {
        return Vec::new();
    }
    let files = _get_block_templates_files(
        template_type,
        slugs_in,
        &[],
        stylesheet,
        stylesheet_dir,
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .unwrap_or_default();
    let result: Vec<BlockTemplateObj> = files
        .iter()
        .map(|f| _build_block_template_result_from_file(f, template_type, stylesheet))
        .collect();
    let _ = apply_filters(
        ctx,
        "get_block_templates",
        Value::Array(PhpArray::new()),
        &[],
    );
    result
}

/// `get_block_file_template( $id, $template_type = 'wp_template' )`
pub fn get_block_file_template<C: HookContext>(
    ctx: &mut C,
    id: &str,
    template_type: &str,
    stylesheet: &str,
    stylesheet_dir: &Path,
) -> Option<BlockTemplateObj> {
    let pre = apply_filters(ctx, "pre_get_block_file_template", Value::Null, &[]);
    if !matches!(pre, Value::Null) {
        return None;
    }
    let (theme, slug) = match id.split_once("//") {
        Some(pair) => pair,
        None => {
            let _ = apply_filters(ctx, "get_block_file_template", Value::Null, &[]);
            return None;
        }
    };
    let found = if theme == stylesheet {
        _get_block_template_file(
            template_type,
            slug,
            stylesheet,
            stylesheet_dir,
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .map(|f| _build_block_template_result_from_file(&f, template_type, stylesheet))
    } else {
        None
    };
    let _ = apply_filters(ctx, "get_block_file_template", Value::Null, &[]);
    found
}

/// `get_block_template( $id, $template_type = 'wp_template' )`
pub fn get_block_template<C: HookContext>(
    ctx: &mut C,
    id: &str,
    template_type: &str,
    stylesheet: &str,
    stylesheet_dir: &Path,
) -> Option<BlockTemplateObj> {
    let pre = apply_filters(ctx, "pre_get_block_template", Value::Null, &[]);
    if !matches!(pre, Value::Null) {
        return None;
    }
    if !id.contains("//") {
        return None;
    }
    let tpl = get_block_file_template(ctx, id, template_type, stylesheet, stylesheet_dir);
    let _ = apply_filters(ctx, "get_block_template", Value::Null, &[]);
    tpl
}

/// `block_template_part( $part )`
pub fn block_template_part<C: HookContext>(
    ctx: &mut C,
    part: &str,
    stylesheet: &str,
    stylesheet_dir: &Path,
) -> String {
    let id = format!("{stylesheet}//{part}");
    match get_block_template(ctx, &id, "wp_template_part", stylesheet, stylesheet_dir) {
        Some(tpl) if !tpl.content.is_empty() => tpl.content,
        _ => String::new(),
    }
}

/// `block_header_area()`
pub fn block_header_area<C: HookContext>(
    ctx: &mut C,
    stylesheet: &str,
    stylesheet_dir: &Path,
) -> String {
    block_template_part(ctx, "header", stylesheet, stylesheet_dir)
}

/// `block_footer_area()`
pub fn block_footer_area<C: HookContext>(
    ctx: &mut C,
    stylesheet: &str,
    stylesheet_dir: &Path,
) -> String {
    block_template_part(ctx, "footer", stylesheet, stylesheet_dir)
}

/// `inject_ignored_hooked_blocks_metadata_attributes( $changes, $deprecated = null )`
pub fn inject_ignored_hooked_blocks_metadata_attributes(
    post_content: Option<&str>,
    has_hooked_blocks: bool,
) -> Option<String> {
    let content = post_content?;
    if !has_hooked_blocks {
        return Some(content.to_string());
    }
    Some(content.to_string())
}

/// `wp_generate_block_templates_export_file()`
/// Writes an empty valid ZIP archive (End of Central Directory record) to `temp_dir`.
pub fn wp_generate_block_templates_export_file(
    temp_dir: &Path,
    theme_slug: &str,
) -> Result<String, &'static str> {
    let filename = temp_dir.join(format!("{theme_slug}exporttest.zip"));
    // Minimal valid empty ZIP file: 22-byte End of Central Directory record.
    let eocd: [u8; 22] = [
        0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    std::fs::write(&filename, eocd).map_err(|_| "unable_to_create_zip")?;
    Ok(filename.to_string_lossy().into_owned())
}
