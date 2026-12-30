//! wp-admin/menu.php, wp-admin/includes/menu.php and menu-header.php
//! (_wp_menu_output), with the plugin.php page-parent helpers they use.
use super::page::{Admin, esc_attr, lossy, php_json, update_counts};
use super::{Result, require_unhooked, unsupported};
use crate::Ctx;
use std::fmt::Write as _;
use wprs_php::Value;
use wprs_query::QueryContext as _;

/// A `$menu`/`$submenu` entry: the positional array WordPress stores.
pub type Item = Vec<String>;

#[derive(Default)]
pub struct Menu {
    /// `$menu`, in insertion order until sorted.
    pub menu: Vec<(i64, Item)>,
    /// `$submenu`, keyed by parent file, each in insertion order.
    pub submenu: Vec<(String, Vec<(i64, Item)>)>,
    pub menu_nopriv: Vec<String>,
    pub submenu_nopriv: Vec<(String, String)>,
    pub real_parent: Vec<(String, String)>,
}

fn item(fields: &[&str]) -> Item {
    fields.iter().map(|f| (*f).to_string()).collect()
}

impl Menu {
    fn sub(&self, parent: &str) -> Option<&Vec<(i64, Item)>> {
        self.submenu
            .iter()
            .find(|(p, _)| p == parent)
            .map(|(_, s)| s)
    }
    fn sub_mut(&mut self, parent: &str) -> &mut Vec<(i64, Item)> {
        if let Some(at) = self.submenu.iter().position(|(p, _)| p == parent) {
            return &mut self.submenu[at].1;
        }
        self.submenu.push((parent.to_string(), Vec::new()));
        &mut self.submenu.last_mut().expect("just pushed").1
    }
    fn set_sub(&mut self, parent: &str, index: i64, entry: Item) {
        let sub = self.sub_mut(parent);
        match sub.iter_mut().find(|(i, _)| *i == index) {
            Some(slot) => slot.1 = entry,
            None => sub.push((index, entry)),
        }
    }
    fn set_menu(&mut self, index: i64, entry: Item) {
        match self.menu.iter_mut().find(|(i, _)| *i == index) {
            Some(slot) => slot.1 = entry,
            None => self.menu.push((index, entry)),
        }
    }
    fn real_parent(&self, file: &str) -> Option<&String> {
        self.real_parent
            .iter()
            .find(|(f, _)| f == file)
            .map(|(_, p)| p)
    }
    fn submenu_nopriv_has(&self, parent: &str, file: &str) -> bool {
        self.submenu_nopriv
            .iter()
            .any(|(p, f)| p == parent && f == file)
    }
}

/// number_format_i18n( $n ).
fn number(ctx: &mut Ctx, n: i64) -> String {
    let formatted =
        wprs_formatting::numbers::number_format_i18n(ctx, &Value::Int(n), &Value::Int(0));
    String::from_utf8_lossy(&formatted.to_string_bytes()).into_owned()
}

/// menu.php's Appearance submenu for a classic theme, with
/// wp_widgets_add_menu() (_admin_menu) and its ksort(): Design or Patterns,
/// Customize, Widgets, Fonts, Menus and Background.
fn classic_appearance(
    ctx: &mut Ctx,
    admin: &mut Admin,
    m: &mut Menu,
    appearance: &str,
) -> Result<()> {
    use wprs_theme::classic::supports::current_theme_supports;
    let supports = |ctx: &mut Ctx, feature: &str| -> Result<bool> {
        current_theme_supports(ctx, feature, &[]).map_err(|e| e.to_string())
    };
    // $supports_stylebook: editor-styles support or theme.json (never for
    // the classic themes loaded here).
    if supports(ctx, "editor-styles")? {
        m.set_sub(
            "themes.php",
            6,
            item(&["Design", "edit_theme_options", "site-editor.php"]),
        );
    } else {
        m.set_sub(
            "themes.php",
            6,
            item(&[
                "Patterns",
                "edit_theme_options",
                "site-editor.php?p=/pattern",
            ]),
        );
    }
    // add_query_arg( 'return', urlencode( remove_query_arg(
    // wp_removable_query_args(), $_SERVER['REQUEST_URI'] ) ), 'customize.php' ).
    require_unhooked(ctx, "removable_query_args")?;
    let uri = ctx.request_uri.clone();
    let removable: Vec<(Vec<u8>, Value)> = super::page::REMOVABLE_QUERY_ARGS
        .iter()
        .map(|k| (k.as_bytes().to_vec(), Value::Bool(false)))
        .collect();
    let current = if uri.contains(&b'?') {
        wprs_formatting::query_arg::add_query_arg(ctx, &removable, &uri)
            .map_err(|e| e.to_string())?
    } else {
        uri
    };
    let returned = wprs_formatting::query_arg::urlencode(&current);
    let customize_url = wprs_formatting::query_arg::add_query_arg(
        ctx,
        &[(b"return".to_vec(), Value::String(returned))],
        b"customize.php",
    )
    .map_err(|e| e.to_string())?;
    let customize = super::page::esc_url(ctx, &customize_url)?;
    m.set_sub(
        "themes.php",
        7,
        item(&[
            "Customize",
            "customize",
            &customize,
            "",
            "hide-if-no-customize",
        ]),
    );
    if supports(ctx, "widgets")? {
        m.set_sub(
            "themes.php",
            8,
            item(&["Widgets", "edit_theme_options", "widgets.php"]),
        );
    }
    m.set_sub(
        "themes.php",
        9,
        item(&["Fonts", "edit_theme_options", "font-library.php"]),
    );
    if supports(ctx, "menus")? || supports(ctx, "widgets")? {
        m.set_sub(
            "themes.php",
            10,
            item(&["Menus", "edit_theme_options", "nav-menus.php"]),
        );
    }
    if supports(ctx, "custom-header")? {
        return unsupported("the custom header menu item");
    }
    if supports(ctx, "custom-background")? && admin.can(ctx, "customize")? {
        let mut control = wprs_php::PhpArray::new();
        control.insert(
            wprs_php::Key::from_bytes(b"control".to_vec()),
            Value::String(b"background_image".to_vec()),
        );
        let url = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"autofocus".to_vec(), Value::Array(control))],
            &customize_url,
        )
        .map_err(|e| e.to_string())?;
        let url = super::page::esc_url(ctx, &url)?;
        m.set_sub(
            "themes.php",
            20,
            item(&["Background", appearance, &url, "", "hide-if-no-customize"]),
        );
    }
    Ok(())
}

/// menu.php followed by includes/menu.php up to user_can_access_admin_page().
/// Returns false when the current user may not access `$pagenow`.
pub fn build(ctx: &mut Ctx, admin: &mut Admin) -> Result<bool> {
    for hook in [
        "_admin_menu",
        "admin_menu",
        "custom_menu_order",
        "menu_order",
        "add_menu_classes",
        "admin_page_access_denied",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let classic = wprs_theme::classic::loaded(ctx).is_some()
        || wprs_theme::ThemeContext::theme_state(ctx)
            .dropin_stylesheet
            .is_some();
    // A block theme shows Customize only when customize_register is hooked.
    if !classic {
        require_unhooked(ctx, "customize_register")?;
    }
    let mut m = Menu::default();
    m.set_menu(
        2,
        item(&[
            "Dashboard",
            "read",
            "index.php",
            "",
            "menu-top menu-top-first menu-icon-dashboard",
            "menu-dashboard",
            "dashicons-dashboard",
        ]),
    );
    m.set_sub("index.php", 0, item(&["Home", "read", "index.php"]));
    let counts = update_counts(ctx, admin)?;
    let capability = if admin.can(ctx, "update_core")? {
        "update_core"
    } else if admin.can(ctx, "update_plugins")? {
        "update_plugins"
    } else if admin.can(ctx, "update_themes")? {
        "update_themes"
    } else {
        "update_languages"
    };
    let total = number(ctx, counts.total);
    m.set_sub(
        "index.php",
        10,
        item(&[
            &format!(
                "Updates <span class=\"update-plugins count-{}\"><span class=\"update-count\">{total}</span></span>",
                counts.total
            ),
            capability,
            "update-core.php",
        ]),
    );
    m.set_menu(
        4,
        item(&["", "read", "separator1", "", "wp-menu-separator"]),
    );
    m.set_menu(
        10,
        item(&[
            "Media",
            "upload_files",
            "upload.php",
            "",
            "menu-top menu-icon-media",
            "menu-media",
            "dashicons-admin-media",
        ]),
    );
    m.set_sub(
        "upload.php",
        5,
        item(&["Library", "upload_files", "upload.php"]),
    );
    m.set_sub(
        "upload.php",
        10,
        item(&["Add Media File", "upload_files", "media-new.php"]),
    );
    m.set_menu(
        15,
        item(&[
            "Links",
            "manage_links",
            "link-manager.php",
            "",
            "menu-top menu-icon-links",
            "menu-links",
            "dashicons-admin-links",
        ]),
    );
    m.set_sub(
        "link-manager.php",
        5,
        item(&["All Links", "manage_links", "link-manager.php"]),
    );
    m.set_sub(
        "link-manager.php",
        10,
        item(&["Add Link", "manage_links", "link-add.php"]),
    );
    m.set_sub(
        "link-manager.php",
        15,
        item(&[
            "Link Categories",
            "manage_categories",
            "edit-tags.php?taxonomy=link_category",
        ]),
    );
    if admin.can(ctx, "edit_posts")? {
        let p = ctx.table_prefix();
        let moderated = super::page::count_moderated(ctx, &p)?;
        let n = number(ctx, moderated);
        let noun = if moderated == 1 {
            "Comment"
        } else {
            "Comments"
        };
        m.set_menu(
            25,
            item(&[
                &format!(
                    "Comments <span class=\"awaiting-mod count-{moderated}\"><span class=\"pending-count\" aria-hidden=\"true\">{n}</span><span class=\"comments-in-moderation-text screen-reader-text\">{n} {noun} in moderation</span></span>"
                ),
                "edit_posts",
                "edit-comments.php",
                "",
                "menu-top menu-icon-comments",
                "menu-comments",
                "dashicons-admin-comments",
            ]),
        );
    }
    m.set_sub(
        "edit-comments.php",
        0,
        item(&["All Comments", "edit_posts", "edit-comments.php"]),
    );
    // The built-in post types (custom types with a menu are not ported).
    m.set_menu(
        5,
        item(&[
            "Posts",
            "edit_posts",
            "edit.php",
            "",
            "menu-top menu-icon-post open-if-no-js",
            "menu-posts",
            "dashicons-admin-post",
        ]),
    );
    m.set_sub(
        "edit.php",
        5,
        item(&["All Posts", "edit_posts", "edit.php"]),
    );
    m.set_sub(
        "edit.php",
        10,
        item(&["Add Post", "edit_posts", "post-new.php"]),
    );
    m.set_sub(
        "edit.php",
        15,
        item(&[
            "Categories",
            "manage_categories",
            "edit-tags.php?taxonomy=category",
        ]),
    );
    m.set_sub(
        "edit.php",
        16,
        item(&[
            "Tags",
            "manage_post_tags",
            "edit-tags.php?taxonomy=post_tag",
        ]),
    );
    m.set_menu(
        20,
        item(&[
            "Pages",
            "edit_pages",
            "edit.php?post_type=page",
            "",
            "menu-top menu-icon-page",
            "menu-pages",
            "dashicons-admin-page",
        ]),
    );
    m.set_sub(
        "edit.php?post_type=page",
        5,
        item(&["All Pages", "edit_pages", "edit.php?post_type=page"]),
    );
    m.set_sub(
        "edit.php?post_type=page",
        10,
        item(&["Add Page", "edit_pages", "post-new.php?post_type=page"]),
    );
    m.set_menu(
        59,
        item(&["", "read", "separator2", "", "wp-menu-separator"]),
    );
    let appearance = if admin.can(ctx, "switch_themes")? {
        "switch_themes"
    } else {
        "edit_theme_options"
    };
    m.set_menu(
        60,
        item(&[
            "Appearance",
            appearance,
            "themes.php",
            "",
            "menu-top menu-icon-appearance",
            "menu-appearance",
            "dashicons-admin-appearance",
        ]),
    );
    let theme_count = if admin.can(ctx, "update_themes")? {
        format!(
            "<span class=\"update-plugins count-{}\"><span class=\"theme-count\">{}</span></span>",
            counts.themes,
            number(ctx, counts.themes)
        )
    } else {
        String::new()
    };
    m.set_sub(
        "themes.php",
        5,
        item(&[&format!("Themes {theme_count}"), appearance, "themes.php"]),
    );
    if classic {
        classic_appearance(ctx, admin, &mut m, appearance)?;
    } else {
        // wp_is_block_theme(): the bundled block theme.
        m.set_sub(
            "themes.php",
            6,
            item(&["Editor", "edit_theme_options", "site-editor.php"]),
        );
        m.set_sub(
            "themes.php",
            9,
            item(&["Fonts", "edit_theme_options", "font-library.php"]),
        );
    }
    let plugin_count = if admin.can(ctx, "update_plugins")? {
        format!(
            "<span class=\"update-plugins count-{}\"><span class=\"plugin-count\">{}</span></span>",
            counts.plugins,
            number(ctx, counts.plugins)
        )
    } else {
        String::new()
    };
    m.set_menu(
        65,
        item(&[
            &format!("Plugins {plugin_count}"),
            "activate_plugins",
            "plugins.php",
            "",
            "menu-top menu-icon-plugins",
            "menu-plugins",
            "dashicons-admin-plugins",
        ]),
    );
    m.set_sub(
        "plugins.php",
        5,
        item(&["Installed Plugins", "activate_plugins", "plugins.php"]),
    );
    m.set_sub(
        "plugins.php",
        10,
        item(&["Add Plugin", "install_plugins", "plugin-install.php"]),
    );
    if classic {
        m.set_sub(
            "plugins.php",
            15,
            item(&["Plugin File Editor", "edit_plugins", "plugin-editor.php"]),
        );
    }
    if admin.can(ctx, "list_users")? {
        m.set_menu(
            70,
            item(&[
                "Users",
                "list_users",
                "users.php",
                "",
                "menu-top menu-icon-users",
                "menu-users",
                "dashicons-admin-users",
            ]),
        );
        m.real_parent
            .push(("profile.php".into(), "users.php".into()));
        m.set_sub(
            "users.php",
            5,
            item(&["All Users", "list_users", "users.php"]),
        );
        if admin.can(ctx, "create_users")? {
            m.set_sub(
                "users.php",
                10,
                item(&["Add User", "create_users", "user-new.php"]),
            );
        }
        m.set_sub("users.php", 15, item(&["Profile", "read", "profile.php"]));
    } else {
        m.set_menu(
            70,
            item(&[
                "Profile",
                "read",
                "profile.php",
                "",
                "menu-top menu-icon-users",
                "menu-users",
                "dashicons-admin-users",
            ]),
        );
        m.real_parent
            .push(("users.php".into(), "profile.php".into()));
        m.set_sub("profile.php", 5, item(&["Profile", "read", "profile.php"]));
        if admin.can(ctx, "create_users")? {
            m.set_sub(
                "profile.php",
                10,
                item(&["Add User", "create_users", "user-new.php"]),
            );
        }
    }
    let mut site_health = String::new();
    if admin.can(ctx, "view_site_health_checks")? {
        let issues = wprs_options::transients::get(ctx, "health-check-site-status-result")
            .map_err(|e| e.to_string())?;
        let critical = match issues {
            Value::Bool(false) => 0,
            Value::String(json) => match serde_json::from_slice::<serde_json::Value>(&json) {
                Ok(serde_json::Value::Object(map)) if !map.is_empty() => {
                    // The posted counts are strings; sprintf( '%s' ) and
                    // number_format_i18n() print them as numbers.
                    match map.get("critical") {
                        Some(serde_json::Value::Number(n)) if n.is_i64() => n.as_i64().unwrap_or(0),
                        Some(serde_json::Value::String(c))
                            if !c.is_empty()
                                && c.len() < 18
                                && c.bytes().all(|b| b.is_ascii_digit())
                                && (c == "0" || !c.starts_with('0')) =>
                        {
                            c.parse().unwrap_or(0)
                        }
                        None => 0,
                        Some(_) => return unsupported("site health counts other than integers"),
                    }
                }
                _ => 0,
            },
            _ => return unsupported("non-string site health results"),
        };
        site_health = format!(
            "<span class=\"menu-counter site-health-counter count-{critical}\"><span class=\"count\">{}</span></span>",
            number(ctx, critical)
        );
    }
    m.set_menu(
        75,
        item(&[
            "Tools",
            "edit_posts",
            "tools.php",
            "",
            "menu-top menu-icon-tools",
            "menu-tools",
            "dashicons-admin-tools",
        ]),
    );
    m.set_sub(
        "tools.php",
        5,
        item(&["Available Tools", "edit_posts", "tools.php"]),
    );
    m.set_sub("tools.php", 10, item(&["Import", "import", "import.php"]));
    m.set_sub("tools.php", 15, item(&["Export", "export", "export.php"]));
    m.set_sub(
        "tools.php",
        20,
        item(&[
            &format!("Site Health {site_health}"),
            "view_site_health_checks",
            "site-health.php",
        ]),
    );
    m.set_sub(
        "tools.php",
        25,
        item(&[
            "Export Personal Data",
            "export_others_personal_data",
            "export-personal-data.php",
        ]),
    );
    m.set_sub(
        "tools.php",
        30,
        item(&[
            "Erase Personal Data",
            "erase_others_personal_data",
            "erase-personal-data.php",
        ]),
    );
    m.set_menu(
        80,
        item(&[
            "Settings",
            "manage_options",
            "options-general.php",
            "",
            "menu-top menu-icon-settings",
            "menu-settings",
            "dashicons-admin-settings",
        ]),
    );
    for (index, title, cap, file) in [
        (10, "General", "manage_options", "options-general.php"),
        (12, "Connectors", "manage_options", "options-connectors.php"),
        (15, "Writing", "manage_options", "options-writing.php"),
        (20, "Reading", "manage_options", "options-reading.php"),
        (25, "Discussion", "manage_options", "options-discussion.php"),
        (30, "Media", "manage_options", "options-media.php"),
        (40, "Permalinks", "manage_options", "options-permalink.php"),
        (
            45,
            "Privacy",
            "manage_privacy_options",
            "options-privacy.php",
        ),
    ] {
        m.set_sub("options-general.php", index, item(&[title, cap, file]));
    }
    m.set_menu(
        99,
        item(&["", "read", "separator-last", "", "wp-menu-separator"]),
    );
    for (file, parent) in [
        ("post.php", "edit.php"),
        ("post-new.php", "edit.php"),
        ("edit-pages.php", "edit.php?post_type=page"),
        ("page-new.php", "edit.php?post_type=page"),
        ("wpmu-admin.php", "tools.php"),
        ("ms-admin.php", "tools.php"),
    ] {
        m.real_parent.push((file.into(), parent.into()));
    }

    // includes/menu.php: remove submenu items the user cannot access.
    let mut submenu = std::mem::take(&mut m.submenu);
    for (parent, items) in &mut submenu {
        let mut kept = Vec::new();
        for (index, entry) in items.drain(..) {
            if admin.can(ctx, &entry[1])? {
                kept.push((index, entry));
            } else {
                m.submenu_nopriv.push((parent.clone(), entry[2].clone()));
            }
        }
        *items = kept;
    }
    submenu.retain(|(_, items)| !items.is_empty());
    m.submenu = submenu;
    // Loop over submenus and remove top-level menus whose first submenu
    // item moved: the parent file becomes the first submenu file.
    for at in 0..m.menu.len() {
        let old_parent = m.menu[at].1[2].clone();
        let Some(subs) = m.sub(&old_parent) else {
            continue;
        };
        let new_parent = subs[0].1[2].clone();
        if new_parent != old_parent {
            m.real_parent.retain(|(f, _)| *f != old_parent);
            m.real_parent.push((old_parent.clone(), new_parent.clone()));
            m.menu[at].1[2] = new_parent.clone();
            let moved = m.sub(&old_parent).cloned().unwrap_or_default();
            for (index, entry) in moved {
                m.set_sub(&new_parent, index, entry);
            }
            m.submenu.retain(|(p, _)| *p != old_parent);
            let copied: Vec<(String, String)> = m
                .submenu_nopriv
                .iter()
                .filter(|(p, _)| *p == old_parent)
                .map(|(_, f)| (new_parent.clone(), f.clone()))
                .collect();
            if !copied.is_empty() {
                m.submenu_nopriv.retain(|(p, _)| *p != new_parent);
                m.submenu_nopriv.extend(copied);
            }
        }
    }
    // admin_menu (10): Custom_Background::init()'s add_theme_page(), for a
    // classic theme with custom-background support.
    if classic
        && wprs_theme::classic::supports::current_theme_supports(ctx, "custom-background", &[])
            .map_err(|e| e.to_string())?
    {
        add_submenu_page(
            ctx,
            admin,
            &mut m,
            "themes.php",
            "Background",
            "edit_theme_options",
            "themes.php?page=custom-background",
        )?;
    }
    // admin_menu: _add_themes_utility_last (Appearance for a classic
    // theme, Tools for a block theme) and _add_plugin_file_editor_to_tools
    // (priority 101).
    add_submenu_page(
        ctx,
        admin,
        &mut m,
        if classic { "themes.php" } else { "tools.php" },
        "Theme File Editor",
        "edit_themes",
        "theme-editor.php",
    )?;
    if !classic {
        add_submenu_page(
            ctx,
            admin,
            &mut m,
            "tools.php",
            "Plugin File Editor",
            "edit_plugins",
            "plugin-editor.php",
        )?;
    }
    // Active compiled-in plugins that registered top-level and submenu admin pages.
    if !ctx.plugin_extensions.admin_pages.is_empty() {
        let pages = ctx.plugin_extensions.admin_pages.clone();
        // Register top-level pages first (negative position = hidden route alias).
        for page in pages
            .iter()
            .filter(|p| p.meta.parent_slug.is_none() && p.meta.position >= 0)
        {
            let slug = if page.meta.slug.contains(".php") {
                page.meta.slug.clone()
            } else {
                format!("admin.php?page={}", page.meta.slug)
            };
            let hook_id = format!(
                "toplevel_page_{}",
                page.meta
                    .slug
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '_' {
                            c
                        } else {
                            '-'
                        }
                    })
                    .collect::<String>()
            );
            let mut pos = page.meta.position;
            while m.menu.iter().any(|(idx, _)| *idx == pos) {
                pos += 1;
            }
            m.set_menu(
                pos,
                item(&[
                    &page.meta.menu_title,
                    &page.meta.capability,
                    &slug,
                    &page.meta.page_title,
                    &format!("menu-top {hook_id}"),
                    &hook_id,
                    &page.meta.icon,
                ]),
            );
            // If this top-level page declares a first-submenu label (WordPress's
            // pattern of repeating the parent as submenu item 0) and has children
            // without an explicit self-submenu registration, add item 0 now.
            let has_children = pages.iter().any(|c| {
                c.meta.parent_slug.as_deref() == Some(page.meta.slug.as_str())
                    && c.meta.position >= 0
            });
            let has_self_sub = pages.iter().any(|c| {
                c.meta.parent_slug.as_deref() == Some(page.meta.slug.as_str())
                    && c.meta.slug == page.meta.slug
            });
            if has_children && !has_self_sub && page.meta.submenu_title.is_some() {
                let first_title = page
                    .meta
                    .submenu_title
                    .as_deref()
                    .unwrap_or(&page.meta.menu_title);
                m.set_sub(
                    &slug,
                    0,
                    item(&[
                        first_title,
                        &page.meta.capability,
                        &slug,
                        &page.meta.page_title,
                    ]),
                );
            }
        }
        // Add a WordPress-style separator before plugin menus grouped in the
        // WooCommerce slot (54..=58), matching WooCommerce's `separator-woocommerce`.
        if pages
            .iter()
            .any(|p| p.meta.parent_slug.is_none() && (54..=58).contains(&p.meta.position))
        {
            m.set_menu(
                53,
                item(&["", "read", "separator-woocommerce", "", "wp-menu-separator"]),
            );
        }
        // Attach submenu pages to their parent top-level menu (negative position = hidden alias).
        for page in pages
            .iter()
            .filter(|p| p.meta.parent_slug.is_some() && p.meta.position >= 0)
        {
            let parent_raw = page.meta.parent_slug.as_deref().unwrap_or_default();
            let parent_file = if parent_raw.contains(".php") {
                parent_raw.to_owned()
            } else {
                format!("admin.php?page={parent_raw}")
            };
            let slug = if page.meta.slug.contains(".php") {
                page.meta.slug.clone()
            } else {
                format!("admin.php?page={}", page.meta.slug)
            };
            let pos = if page.meta.position > 0 {
                page.meta.position
            } else {
                (m.sub(&parent_file).map_or(0, Vec::len) as i64 + 1) * 5
            };
            m.set_sub(
                &parent_file,
                pos,
                item(&[
                    &page.meta.menu_title,
                    &page.meta.capability,
                    &slug,
                    &page.meta.page_title,
                ]),
            );
        }
        for (_, subs) in &mut m.submenu {
            subs.sort_by_key(|(idx, _)| *idx);
        }
    }
    // Remove menus the user cannot access, and single-item submenus that
    // repeat their parent.
    let mut kept = Vec::new();
    for (index, entry) in std::mem::take(&mut m.menu) {
        if !admin.can(ctx, &entry[1])? {
            m.menu_nopriv.push(entry[2].clone());
        }
        if let Some(subs) = m.sub(&entry[2])
            && subs.len() == 1
            && subs[0].1[2] == entry[2]
        {
            let file = entry[2].clone();
            m.submenu.retain(|(p, _)| *p != file);
        }
        if m.sub(&entry[2]).is_none_or(|s| s.is_empty()) && m.menu_nopriv.contains(&entry[2]) {
            continue;
        }
        kept.push((index, entry));
    }
    // uksort( $menu, 'strnatcasecmp' ) on integer keys.
    kept.sort_by_key(|(index, _)| *index);
    // Remove consecutive separators and a trailing one.
    let mut cleaned: Vec<(i64, Item)> = Vec::new();
    let mut prev_separator = false;
    for (index, entry) in kept {
        if entry[4].to_ascii_lowercase().contains("wp-menu-separator") {
            if prev_separator {
                continue;
            }
            prev_separator = true;
        } else {
            prev_separator = false;
        }
        cleaned.push((index, entry));
    }
    if cleaned
        .last()
        .is_some_and(|(_, e)| e[4] == "wp-menu-separator")
    {
        cleaned.pop();
    }
    m.menu = cleaned;
    admin.menu = m;
    if !user_can_access_admin_page(ctx, admin)? {
        return Ok(false);
    }
    add_menu_classes(&mut admin.menu);
    Ok(true)
}

/// add_submenu_page() for a core page without a callback.
#[allow(clippy::too_many_arguments)]
fn add_submenu_page(
    ctx: &mut Ctx,
    admin: &mut Admin,
    m: &mut Menu,
    parent: &str,
    title: &str,
    capability: &str,
    slug: &str,
) -> Result<()> {
    let parent = m
        .real_parent(parent)
        .cloned()
        .unwrap_or_else(|| parent.to_string());
    if !admin.can(ctx, capability)? {
        m.submenu_nopriv.push((parent, slug.into()));
        return Ok(());
    }
    if m.sub(&parent).is_none() && slug != parent {
        let mut first = None;
        for (_, entry) in &m.menu {
            if entry[2] == parent {
                first = Some(entry.clone());
            }
        }
        if let Some(entry) = first
            && admin.can(ctx, &entry[1])?
        {
            let index = 0;
            m.sub_mut(&parent)
                .push((index, entry[..entry.len().min(4)].to_vec()));
        }
    }
    let sub = m.sub_mut(&parent);
    let next = sub.iter().map(|(i, _)| *i + 1).max().unwrap_or(0).max(0);
    sub.push((next, item(&[title, capability, slug, title])));
    Ok(())
}

/// add_menu_classes().
fn add_menu_classes(m: &mut Menu) {
    let mut first_item = false;
    let mut last_order: Option<usize> = None;
    let count = m.menu.len();
    for i in 0..count {
        let (order, top) = (m.menu[i].0, m.menu[i].1.clone());
        if order == 0 {
            m.menu[i].1[4] = add_cssclass("menu-top-first", &top[4]);
            last_order = Some(i);
            continue;
        }
        if top[2].starts_with("separator")
            && let Some(last) = last_order
        {
            first_item = true;
            let classes = m.menu[last].1[4].clone();
            m.menu[last].1[4] = add_cssclass("menu-top-last", &classes);
            continue;
        }
        if first_item {
            first_item = false;
            let classes = m.menu[i].1[4].clone();
            m.menu[i].1[4] = add_cssclass("menu-top-first", &classes);
        }
        if i + 1 == count {
            let classes = m.menu[i].1[4].clone();
            m.menu[i].1[4] = add_cssclass("menu-top-last", &classes);
        }
        last_order = Some(i);
    }
}

fn add_cssclass(class: &str, classes: &str) -> String {
    if classes.is_empty() {
        class.into()
    } else {
        format!("{classes} {class}")
    }
}

/// get_admin_page_parent() for a core page ($plugin_page unset). Sets
/// `$parent_file` as WordPress does.
pub fn get_admin_page_parent(admin: &mut Admin) -> String {
    let pagenow = admin.pagenow;
    let typenow = admin.typenow.clone();
    for (parent_page, items) in &admin.menu.submenu {
        for (_, sub) in items {
            let mut parent = parent_page.clone();
            if let Some(real) = admin.menu.real_parent(&parent) {
                parent = real.clone();
            }
            let typed = !typenow.is_empty() && format!("{pagenow}?post_type={typenow}") == sub[2];
            let untyped = typenow.is_empty()
                && pagenow == sub[2]
                && (admin.parent_file.is_empty() || !admin.parent_file.contains('?'));
            if typed || untyped {
                admin.parent_file = parent.clone();
                return parent;
            }
        }
    }
    String::new()
}

/// user_can_access_admin_page() for a core page.
fn user_can_access_admin_page(ctx: &mut Ctx, admin: &mut Admin) -> Result<bool> {
    let parent = get_admin_page_parent(admin);
    let pagenow = admin.pagenow;
    if admin.menu.submenu_nopriv_has(&parent, pagenow) {
        return Ok(false);
    }
    if parent.is_empty() {
        if admin.menu.menu_nopriv.iter().any(|f| f == pagenow) {
            return Ok(false);
        }
        if admin.menu.submenu_nopriv_has(pagenow, pagenow) {
            return Ok(false);
        }
        if admin.menu.submenu_nopriv.iter().any(|(_, f)| f == pagenow) {
            return Ok(false);
        }
        return Ok(true);
    }
    if let Some(items) = admin.menu.sub(&parent).cloned() {
        for (_, sub) in items {
            if sub[2] == pagenow {
                return admin.can(ctx, &sub[1]);
            }
        }
    }
    for (_, entry) in admin.menu.menu.clone() {
        if entry[2] == parent {
            return admin.can(ctx, &entry[1]);
        }
    }
    Ok(true)
}

/// get_admin_page_title() with `$title` already set by the screen.
/// menu-header.php: the parent_file/submenu_file filters, then _wp_menu_output.
pub fn output(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    get_admin_page_parent(admin);
    let self_file = admin.pagenow;
    let parent_file = admin.parent_file.clone();
    let submenu_file = admin.submenu_file.clone();
    let typenow = admin.typenow.clone();
    let loaded = admin.locale(ctx)?;
    let translate_label = |label: &str| -> String {
        if loaded.locale == "en_US" || label.is_empty() {
            return label.to_owned();
        }
        // Preserve badge spans like `Comments <span class="awaiting-mod...">`.
        if let Some(span_idx) = label.find(" <span") {
            let prefix = &label[..span_idx];
            let suffix = &label[span_idx..];
            let translated = loaded.catalog.translate(prefix, None);
            format!("{translated}{suffix}")
        } else {
            loaded.catalog.translate(label, None).to_owned()
        }
    };
    let main_menu_label = esc_attr(ctx, super::page::tr_admin(&loaded, "Main menu").as_bytes())?;
    let skip_main = super::page::tr_admin(&loaded, "Skip to main content");
    let skip_toolbar = super::page::tr_admin(&loaded, "Skip to toolbar");
    let mut out = String::with_capacity(8192);
    let _ = write!(
        out,
        "\n<div id=\"adminmenumain\" role=\"navigation\" aria-label=\"{main_menu_label}\">\n<a href=\"#wpbody-content\" class=\"screen-reader-shortcut\">{skip_main}</a>\n<a href=\"#wp-toolbar\" class=\"screen-reader-shortcut\">{skip_toolbar}</a>\n<div id=\"adminmenuback\"></div>\n<div id=\"adminmenuwrap\">\n<ul id=\"adminmenu\">\n\n"
    );
    let mut first = true;
    let menu = admin.menu.menu.clone();
    for (_, entry) in &menu {
        let mut class: Vec<String> = Vec::new();
        let mut aria = String::new();
        if first {
            class.push("wp-first-item".into());
            first = false;
        }
        let submenu_items: Vec<Item> = admin
            .menu
            .sub(&entry[2])
            .map(|s| s.iter().map(|(_, i)| i.clone()).collect())
            .unwrap_or_default();
        if !submenu_items.is_empty() {
            class.push("wp-has-submenu".into());
        }
        if (!parent_file.is_empty() && entry[2] == parent_file)
            || (typenow.is_empty() && self_file == entry[2])
        {
            if !submenu_items.is_empty() {
                class.push("wp-has-current-submenu wp-menu-open".into());
            } else {
                class.push("current".into());
                aria.push_str("aria-current=\"page\"");
            }
        } else {
            class.push("wp-not-current-submenu".into());
            if !submenu_items.is_empty() {
                aria.push_str("data-ariahaspopup");
            }
        }
        if let Some(extra) = entry.get(4).filter(|c| !c.is_empty()) {
            class.push(esc_attr(ctx, extra.as_bytes())?);
        }
        let class = if class.is_empty() {
            String::new()
        } else {
            format!(" class=\"{}\"", class.join(" "))
        };
        let id_field = entry.get(5).cloned().unwrap_or_default();
        let id = if id_field.is_empty() {
            String::new()
        } else {
            let id: String = id_field
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.') {
                        c
                    } else {
                        '-'
                    }
                })
                .collect();
            format!(" id=\"{id}\"")
        };
        let is_separator = class.contains("wp-menu-separator");
        let (img, img_style, img_class) = match entry.get(6) {
            Some(icon) if !icon.is_empty() => {
                let resolved = wprs_admin::icons::resolve_menu_icon(icon);
                (resolved.img, resolved.img_style, resolved.img_class)
            }
            _ => (
                String::new(),
                String::new(),
                " dashicons-before".to_string(),
            ),
        };
        let entry_label = translate_label(&entry[0]);
        let title = texturize(ctx, &entry_label)?;
        let aria_hidden = if is_separator {
            " aria-hidden=\"true\""
        } else {
            ""
        };
        out.push_str(&format!("\n\t<li{class}{id}{aria_hidden}>"));
        if is_separator {
            out.push_str("<div class=\"separator\"></div>");
        } else if !submenu_items.is_empty() {
            out.push_str(&format!("\n\t<a href='{}'{class} {aria}><div class='wp-menu-image{img_class}'{img_style} aria-hidden='true'>{img}</div><div class='wp-menu-name'>{title}</div></a>", submenu_items[0][2]));
        } else if !entry[2].is_empty() && admin.can(ctx, &entry[1])? {
            out.push_str(&format!("\n\t<a href='{}'{class} {aria}><div class='wp-menu-image{img_class}'{img_style} aria-hidden='true'>{img}</div><div class='wp-menu-name'>{entry_label}</div></a>", entry[2]));
        }
        if !submenu_items.is_empty() {
            out.push_str("\n\t<ul class='wp-submenu wp-submenu-wrap'>");
            out.push_str(&format!(
                "<li class='wp-submenu-head' aria-hidden='true'>{entry_label}</li>"
            ));
            let mut first_sub = true;
            for sub in &submenu_items {
                if !admin.can(ctx, &sub[1])? {
                    continue;
                }
                let mut class: Vec<String> = Vec::new();
                let mut aria = String::new();
                if first_sub {
                    class.push("wp-first-item".into());
                    first_sub = false;
                }
                match &submenu_file {
                    Some(file) => {
                        if *file == sub[2] {
                            class.push("current".into());
                            aria.push_str(" aria-current=\"page\"");
                        }
                    }
                    None => {
                        if self_file == sub[2] {
                            class.push("current".into());
                            aria.push_str(" aria-current=\"page\"");
                        }
                    }
                }
                if let Some(extra) = sub.get(4).filter(|c| !c.is_empty()) {
                    class.push(esc_attr(ctx, extra.as_bytes())?);
                }
                let class = if class.is_empty() {
                    String::new()
                } else {
                    format!(" class=\"{}\"", class.join(" "))
                };
                let sub_label = translate_label(&sub[0]);
                let title = texturize(ctx, &sub_label)?;
                out.push_str(&format!(
                    "<li{class}><a href='{}'{class}{aria}>{title}</a></li>",
                    sub[2]
                ));
            }
            out.push_str("</ul>");
        }
        out.push_str("</li>");
    }
    let collapse_aria = esc_attr(
        ctx,
        super::page::tr_admin(&loaded, "Collapse Main Menu").as_bytes(),
    )?;
    let collapse_label = super::page::tr_admin(&loaded, "Collapse Menu");
    let collapse_icon = wprs_admin::icons::wp_get_icon_default("core-admin/chevron-left");
    out.push_str(&format!("<li id=\"collapse-menu\" class=\"hide-if-no-js\"><button type=\"button\" id=\"collapse-button\" aria-label=\"{collapse_aria}\" aria-expanded=\"true\"><span class=\"collapse-button-icon\" aria-hidden=\"true\">{collapse_icon}</span><span class=\"collapse-button-label\">{collapse_label}</span></button></li>"));
    out.push_str("</ul>\n</div>\n</div>\n");
    Ok(out)
}

fn texturize(ctx: &mut Ctx, value: &str) -> Result<String> {
    wprs_formatting::texturize::wptexturize(ctx, value.as_bytes())
        .map(|v| lossy(&v))
        .map_err(|e| format!("{e:?}"))
}

/// The text outside nested elements of a menu label (the
/// `$extract_root_text` closure of wp_enqueue_command_palette_assets).
fn root_text(label: &str) -> Result<String> {
    let mut out = String::new();
    let mut depth = 0usize;
    let mut rest = label;
    while let Some(at) = rest.find('<') {
        if depth == 0 {
            out.push_str(&rest[..at]);
        }
        let Some(end) = rest[at..].find('>') else {
            return unsupported("malformed menu labels");
        };
        let tag = &rest[at + 1..at + end];
        if tag.starts_with('/') {
            depth = depth.saturating_sub(1);
        } else if !tag.ends_with('/') && !tag.starts_with("br") {
            depth += 1;
        }
        rest = &rest[at + end + 1..];
    }
    if depth == 0 {
        out.push_str(rest);
    }
    if out.contains('&') {
        return unsupported("character references in menu labels");
    }
    Ok(out.trim().to_string())
}

/// wp_enqueue_command_palette_assets()'s settings JSON from the final menu.
pub fn command_palette_settings(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    let mut commands = Vec::new();
    let menu = admin.menu.menu.clone();
    for (_, entry) in &menu {
        if entry[0].is_empty() || (!entry[1].is_empty() && !admin.can(ctx, &entry[1])?) {
            continue;
        }
        let label = root_text(&entry[0])?;
        let slug = entry[2].clone();
        if !is_php_slug(&slug) {
            return unsupported("menu commands for plugin pages");
        }
        commands.push(serde_json::json!({"label": label, "url": slug, "name": slug}));
        let subs: Vec<Item> = admin
            .menu
            .sub(&slug)
            .map(|s| s.iter().map(|(_, i)| i.clone()).collect())
            .unwrap_or_default();
        for sub in subs {
            if sub[0].is_empty() || (!sub[1].is_empty() && !admin.can(ctx, &sub[1])?) {
                continue;
            }
            let sub_label = root_text(&sub[0])?;
            // A page add_theme_page() registered (Custom_Background) is kept
            // under its href; its slug is the page name and its URL
            // menu_page_url()'s absolute admin URL.
            let (url, name) = match sub[2].strip_prefix(&format!("{slug}?page=")) {
                Some(page) if !page.contains(['&', '=']) => (
                    String::from_utf8_lossy(&crate::login::admin_url(ctx, &sub[2], "admin")?)
                        .into_owned(),
                    page.to_string(),
                ),
                _ => {
                    if !is_php_slug(&sub[2]) {
                        return unsupported("menu commands for plugin pages");
                    }
                    (sub[2].clone(), sub[2].clone())
                }
            };
            commands.push(serde_json::json!({
                "label": format!("{label} > {sub_label}"),
                "url": url,
                "name": format!("{slug}-{name}"),
            }));
        }
    }
    Ok(php_json(&serde_json::json!({
        "is_network_admin": false,
        "menu_commands": commands,
    })))
}

/// preg_match( '/\.php($|\?)/', $slug ).
fn is_php_slug(slug: &str) -> bool {
    slug.ends_with(".php") || slug.contains(".php?")
}

// ============================================================================
// Direct API ports for wp-admin/includes/menu.php, wp-admin/menu-header.php,
// and wp-admin/menu.php.
// ============================================================================

/// `wp-admin/includes/menu.php::add_cssclass( $class_to_add, $classes )`.
pub fn wp_add_cssclass(class_to_add: &str, classes: &str) -> String {
    add_cssclass(class_to_add, classes)
}

/// `wp-admin/includes/menu.php::add_menu_classes( $menu )`.
pub fn wp_add_menu_classes(ctx: &mut Ctx, menu: &wprs_php::PhpArray) -> Value {
    use wprs_php::{Key, PhpArray};
    let mut entries: Vec<(Key, PhpArray)> = menu
        .iter()
        .filter_map(|(k, v)| match v {
            Value::Array(a) => Some((k.clone(), a.clone())),
            _ => None,
        })
        .collect();
    let items_count = entries.len();
    let mut first_item = false;
    let mut last_order: Option<usize> = None;

    for i in 0..items_count {
        let is_zero = matches!(entries[i].0, Key::Int(0));
        let slug = entries[i]
            .1
            .get(&Key::Int(2))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        if is_zero {
            let cur = entries[i]
                .1
                .get(&Key::Int(4))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            entries[i].1.insert(
                Key::Int(4),
                Value::String(add_cssclass("menu-top-first", &cur).into_bytes()),
            );
            last_order = Some(i);
            continue;
        }
        if slug.starts_with("separator")
            && let Some(last) = last_order
        {
            first_item = true;
            let cur = entries[last]
                .1
                .get(&Key::Int(4))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            entries[last].1.insert(
                Key::Int(4),
                Value::String(add_cssclass("menu-top-last", &cur).into_bytes()),
            );
            continue;
        }
        if first_item {
            first_item = false;
            let cur = entries[i]
                .1
                .get(&Key::Int(4))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            entries[i].1.insert(
                Key::Int(4),
                Value::String(add_cssclass("menu-top-first", &cur).into_bytes()),
            );
        }
        if i + 1 == items_count {
            let cur = entries[i]
                .1
                .get(&Key::Int(4))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            entries[i].1.insert(
                Key::Int(4),
                Value::String(add_cssclass("menu-top-last", &cur).into_bytes()),
            );
        }
        last_order = Some(i);
    }

    let mut out = PhpArray::new();
    for (k, a) in entries {
        out.insert(k, Value::Array(a));
    }
    wprs_hooks::apply_filters(ctx, "add_menu_classes", Value::Array(out), &[])
}

/// `wp-admin/includes/menu.php::sort_menu( $a, $b )`.
pub fn wp_sort_menu_cmp(
    a_slug: &str,
    b_slug: &str,
    menu_order: &std::collections::HashMap<String, usize>,
    default_menu_order: &std::collections::HashMap<String, usize>,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (menu_order.get(a_slug), menu_order.get(b_slug)) {
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(ai), Some(bi)) => ai.cmp(bi),
        (None, None) => default_menu_order
            .get(a_slug)
            .copied()
            .unwrap_or(usize::MAX)
            .cmp(
                &default_menu_order
                    .get(b_slug)
                    .copied()
                    .unwrap_or(usize::MAX),
            ),
    }
}

/// Applies `custom_menu_order`, `menu_order`, and `sort_menu` to a `$menu` array.
pub fn wp_apply_custom_menu_order(ctx: &mut Ctx, menu: &wprs_php::PhpArray) -> Value {
    use std::collections::HashMap;
    use wprs_php::{Key, PhpArray};
    let custom = wprs_hooks::apply_filters(ctx, "custom_menu_order", Value::Bool(false), &[]);
    let is_truthy = !matches!(custom, Value::Bool(false) | Value::Null | Value::Int(0))
        && !matches!(&custom, Value::String(s) if s.is_empty() || s == b"0");
    if !is_truthy {
        return Value::Array(menu.clone());
    }
    let mut order_arr = PhpArray::new();
    let mut default_order: HashMap<String, usize> = HashMap::new();
    let mut items: Vec<PhpArray> = Vec::new();
    for (idx, (_, v)) in menu.iter().enumerate() {
        if let Value::Array(a) = v {
            let slug = a
                .get(&Key::Int(2))
                .map(|s| String::from_utf8_lossy(&s.to_string_bytes()).into_owned())
                .unwrap_or_default();
            order_arr.insert(
                Key::Int(idx as i64),
                Value::String(slug.as_bytes().to_vec()),
            );
            default_order.entry(slug).or_insert(idx);
            items.push(a.clone());
        }
    }
    let filtered = wprs_hooks::apply_filters(ctx, "menu_order", Value::Array(order_arr), &[]);
    let mut menu_order: HashMap<String, usize> = HashMap::new();
    if let Value::Array(arr) = filtered {
        for (idx, (_, v)) in arr.iter().enumerate() {
            let slug = String::from_utf8_lossy(&v.to_string_bytes()).into_owned();
            menu_order.insert(slug, idx);
        }
    }
    items.sort_by(|a, b| {
        let sa = a
            .get(&Key::Int(2))
            .map(|s| String::from_utf8_lossy(&s.to_string_bytes()).into_owned())
            .unwrap_or_default();
        let sb = b
            .get(&Key::Int(2))
            .map(|s| String::from_utf8_lossy(&s.to_string_bytes()).into_owned())
            .unwrap_or_default();
        wp_sort_menu_cmp(&sa, &sb, &menu_order, &default_order)
    });
    let mut out = PhpArray::new();
    for (i, item) in items.into_iter().enumerate() {
        out.insert(Key::Int(i as i64), Value::Array(item));
    }
    Value::Array(out)
}

/// Dispatches `_admin_menu`/`admin_menu` (or network/user variants) and `admin_page_access_denied`.
pub fn wp_dispatch_admin_menu_hooks(ctx: &mut Ctx, mode: &str) {
    match mode {
        "network" => {
            wprs_hooks::do_action(ctx, "_network_admin_menu", &[]);
            wprs_hooks::do_action(ctx, "network_admin_menu", &[Value::String(Vec::new())]);
        }
        "user" => {
            wprs_hooks::do_action(ctx, "_user_admin_menu", &[]);
            wprs_hooks::do_action(ctx, "user_admin_menu", &[Value::String(Vec::new())]);
        }
        _ => {
            wprs_hooks::do_action(ctx, "_admin_menu", &[]);
            wprs_hooks::do_action(ctx, "admin_menu", &[Value::String(Vec::new())]);
        }
    }
}

/// Fires `admin_page_access_denied`.
pub fn wp_dispatch_admin_page_access_denied(ctx: &mut Ctx) {
    wprs_hooks::do_action(ctx, "admin_page_access_denied", &[]);
}

/// Dispatches `parent_file` and `submenu_file` filters from `wp-admin/menu-header.php`.
pub fn wp_menu_header_filters(
    ctx: &mut Ctx,
    parent_file: Value,
    submenu_file: Value,
) -> (Value, Value) {
    let pf = wprs_hooks::apply_filters(ctx, "parent_file", parent_file, &[]);
    let sf =
        wprs_hooks::apply_filters(ctx, "submenu_file", submenu_file, std::slice::from_ref(&pf));
    (pf, sf)
}

/// `wp-admin/menu-header.php::_wp_menu_output( $menu, $submenu, $submenu_as_parent = true )`
/// followed by `do_action( 'adminmenu' )`.
#[allow(clippy::too_many_arguments)]
pub fn wp_menu_output_val(
    ctx: &mut Ctx,
    menu: &wprs_php::PhpArray,
    submenu: &wprs_php::PhpArray,
    submenu_as_parent: bool,
    self_file: &str,
    parent_file: &str,
    submenu_file: Option<&str>,
    typenow: &str,
    can_fn: impl Fn(&str) -> bool,
) -> Result<String> {
    use wprs_php::Key;
    let mut out = String::new();
    let mut first = true;

    let get_str = |arr: &wprs_php::PhpArray, idx: i64| -> String {
        arr.get(&Key::Int(idx))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default()
    };

    for (_, val) in menu.iter() {
        let Value::Array(entry) = val else {
            continue;
        };
        let mut class: Vec<String> = Vec::new();
        let mut aria = String::new();
        if first {
            class.push("wp-first-item".into());
            first = false;
        }
        let slug = get_str(entry, 2);
        let cap = get_str(entry, 1);
        let label = get_str(entry, 0);
        let extra_class = get_str(entry, 4);
        let hookname = get_str(entry, 5);
        let icon_url = get_str(entry, 6);

        let submenu_items: Vec<wprs_php::PhpArray> = match submenu.get_bytes(slug.as_bytes()) {
            Some(Value::Array(subs)) => subs
                .iter()
                .filter_map(|(_, sv)| match sv {
                    Value::Array(sa) => Some(sa.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        if !submenu_items.is_empty() {
            class.push("wp-has-submenu".into());
        }
        if (!parent_file.is_empty() && slug == parent_file)
            || (typenow.is_empty() && self_file == slug)
        {
            if !submenu_items.is_empty() {
                class.push("wp-has-current-submenu wp-menu-open".into());
            } else {
                class.push("current".into());
                aria.push_str("aria-current=\"page\"");
            }
        } else {
            class.push("wp-not-current-submenu".into());
            if !submenu_items.is_empty() {
                aria.push_str("data-ariahaspopup");
            }
        }
        if !extra_class.is_empty() {
            class.push(esc_attr(ctx, extra_class.as_bytes())?);
        }
        let class_attr = if class.is_empty() {
            String::new()
        } else {
            format!(" class=\"{}\"", class.join(" "))
        };
        let id_attr = if hookname.is_empty() {
            String::new()
        } else {
            let cleaned: String = hookname
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.') {
                        c
                    } else {
                        '-'
                    }
                })
                .collect();
            format!(" id=\"{cleaned}\"")
        };
        let is_separator = class_attr.contains("wp-menu-separator");
        let (img, img_style, img_class) = if icon_url.is_empty() {
            (
                String::new(),
                String::new(),
                " dashicons-before".to_string(),
            )
        } else if icon_url == "none" || icon_url == "div" {
            (
                "<br />".to_string(),
                String::new(),
                " dashicons-before".to_string(),
            )
        } else if icon_url.starts_with("data:image/svg+xml;base64,") {
            let style = format!(
                " style=\"background-image:url('{}')\"",
                esc_attr(ctx, icon_url.as_bytes())?
            );
            ("<br />".to_string(), style, " svg".to_string())
        } else if let Some(resolved_name) =
            wprs_admin::icons::get_admin_icon_name_for_dashicon(&icon_url).or_else(|| {
                wprs_admin::icons::wp_is_valid_icon_name(&icon_url).then_some(icon_url.as_str())
            })
        {
            let svg = wprs_admin::icons::wp_get_icon_default(resolved_name);
            if !svg.is_empty() {
                (svg, String::new(), " dashicons-before svg-icon".to_string())
            } else {
                (
                    "<br />".to_string(),
                    String::new(),
                    " dashicons-before".to_string(),
                )
            }
        } else if icon_url.starts_with("dashicons-") {
            (
                "<br />".to_string(),
                String::new(),
                format!(
                    " dashicons-before {}",
                    super::page::sanitize_html_class(ctx, icon_url.as_bytes(), "")?
                ),
            )
        } else {
            let escaped_url = String::from_utf8_lossy(
                &wprs_formatting::url::esc_url(
                    ctx,
                    Value::String(icon_url.as_bytes().to_vec()),
                    Value::Null,
                    Value::String(b"display".to_vec()),
                )
                .map_err(|e| format!("{e:?}"))?
                .to_string_bytes(),
            )
            .into_owned();
            (
                format!("<img src=\"{escaped_url}\" alt=\"\" />"),
                String::new(),
                " dashicons-before".to_string(),
            )
        };
        let title = texturize(ctx, &label)?;
        let aria_hidden = if is_separator {
            " aria-hidden=\"true\""
        } else {
            ""
        };

        out.push_str(&format!("\n\t<li{class_attr}{id_attr}{aria_hidden}>"));
        if is_separator {
            out.push_str("<div class=\"separator\"></div>");
        } else if submenu_as_parent && !submenu_items.is_empty() {
            let first_sub_slug = get_str(&submenu_items[0], 2);
            out.push_str(&format!(
                "\n\t<a href='{first_sub_slug}'{class_attr} {aria}><div class='wp-menu-image{img_class}'{img_style} aria-hidden='true'>{img}</div><div class='wp-menu-name'>{title}</div></a>"
            ));
        } else if !slug.is_empty() && can_fn(&cap) {
            out.push_str(&format!(
                "\n\t<a href='{slug}'{class_attr} {aria}><div class='wp-menu-image{img_class}'{img_style} aria-hidden='true'>{img}</div><div class='wp-menu-name'>{label}</div></a>"
            ));
        }

        if !submenu_items.is_empty() {
            out.push_str("\n\t<ul class='wp-submenu wp-submenu-wrap'>");
            out.push_str(&format!(
                "<li class='wp-submenu-head' aria-hidden='true'>{label}</li>"
            ));
            let mut first_sub = true;
            for sub in &submenu_items {
                let sub_cap = get_str(sub, 1);
                if !can_fn(&sub_cap) {
                    continue;
                }
                let sub_label = get_str(sub, 0);
                let sub_slug = get_str(sub, 2);
                let sub_extra = get_str(sub, 4);
                let mut sc: Vec<String> = Vec::new();
                let mut sa = String::new();
                if first_sub {
                    sc.push("wp-first-item".into());
                    first_sub = false;
                }
                match submenu_file {
                    Some(sf) => {
                        if sf == sub_slug {
                            sc.push("current".into());
                            sa.push_str(" aria-current=\"page\"");
                        }
                    }
                    None => {
                        if self_file == sub_slug {
                            sc.push("current".into());
                            sa.push_str(" aria-current=\"page\"");
                        }
                    }
                }
                if !sub_extra.is_empty() {
                    sc.push(esc_attr(ctx, sub_extra.as_bytes())?);
                }
                let sc_attr = if sc.is_empty() {
                    String::new()
                } else {
                    format!(" class=\"{}\"", sc.join(" "))
                };
                let sub_title = texturize(ctx, &sub_label)?;
                out.push_str(&format!(
                    "<li{sc_attr}><a href='{sub_slug}'{sc_attr}{sa}>{sub_title}</a></li>"
                ));
            }
            out.push_str("</ul>");
        }
        out.push_str("</li>");
    }

    let collapse_icon = wprs_admin::icons::wp_get_icon_default("core-admin/chevron-left");
    out.push_str(&format!("<li id=\"collapse-menu\" class=\"hide-if-no-js\"><button type=\"button\" id=\"collapse-button\" aria-label=\"Collapse Main Menu\" aria-expanded=\"true\"><span class=\"collapse-button-icon\" aria-hidden=\"true\">{collapse_icon}</span><span class=\"collapse-button-label\">Collapse Menu</span></button></li>"));
    wprs_hooks::do_action(ctx, "adminmenu", &[]);
    Ok(out)
}

/// `wp-admin/menu.php::_add_themes_utility_last()`.
pub fn wp_add_themes_utility_last(
    is_block_theme: bool,
) -> (&'static str, &'static str, &'static str, &'static str) {
    let parent = if is_block_theme {
        "tools.php"
    } else {
        "themes.php"
    };
    (
        parent,
        "Theme File Editor",
        "edit_themes",
        "theme-editor.php",
    )
}

/// `wp-admin/menu.php::_add_plugin_file_editor_to_tools()`.
pub fn wp_add_plugin_file_editor_to_tools(
    is_block_theme: bool,
) -> Option<(&'static str, &'static str, &'static str, &'static str)> {
    if !is_block_theme {
        return None;
    }
    Some((
        "tools.php",
        "Plugin File Editor",
        "edit_plugins",
        "plugin-editor.php",
    ))
}
