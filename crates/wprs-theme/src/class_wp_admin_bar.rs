//! Port of `WP_Admin_Bar` (`wp-includes/class-wp-admin-bar.php`).
//!
//! Core Toolbar API class: node storage, hierarchical binding into default
//! groups and group containers, and exact HTML rendering.

use std::collections::BTreeMap;
use wprs_formatting::escaping::{esc_attr, esc_js};
use wprs_formatting::slug::sanitize_title;
use wprs_formatting::url::esc_url;
use wprs_hooks::{HookContext, do_action};
use wprs_php::{Key, PhpArray, Value};

use crate::{ThemeContext, ThemeError};

/// User details populated by `WP_Admin_Bar::initialize()`.
#[derive(Debug, Clone, Default)]
pub struct AdminBarUser {
    pub blogs: Vec<u64>,
    pub active_blog: Option<u64>,
    pub domain: String,
    pub account_domain: String,
}

/// A single toolbar node (item, group, or container).
#[derive(Debug, Clone, Default)]
pub struct AdminBarNode {
    pub id: String,
    pub title: Option<String>,
    pub parent: Option<String>,
    pub href: Option<String>,
    pub group: bool,
    pub meta: PhpArray,
    /// Set during `_bind()`: `"item"`, `"group"`, or `"container"`.
    pub node_type: &'static str,
    /// Ordered child node IDs populated during `_bind()`.
    pub children: Vec<String>,
}

impl AdminBarNode {
    pub fn item(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: Some(title.into()),
            parent: None,
            href: None,
            group: false,
            meta: PhpArray::new(),
            node_type: "",
            children: Vec::new(),
        }
    }

    pub fn group(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: None,
            parent: None,
            href: None,
            group: true,
            meta: PhpArray::new(),
            node_type: "",
            children: Vec::new(),
        }
    }
}

/// Rust port of `WP_Admin_Bar`.
#[derive(Debug, Clone, Default)]
pub struct WpAdminBar {
    nodes: BTreeMap<String, AdminBarNode>,
    order: Vec<String>,
    bound: bool,
    pub user: AdminBarUser,
    pub menu: PhpArray,
    pub notices: Vec<String>,
}

impl WpAdminBar {
    pub fn new() -> Self {
        Self::default()
    }

    /// `WP_Admin_Bar::initialize()`
    ///
    /// Returns the list of `(hook, callback_name)` pairs registered on hooks.
    pub fn initialize<C: ThemeContext>(
        &mut self,
        ctx: &mut C,
        is_logged_in: bool,
        home_url_str: &str,
        theme_admin_bar_callback: Option<&str>,
    ) -> Result<Vec<(&'static str, String)>, ThemeError> {
        self.user = AdminBarUser::default();
        if is_logged_in {
            let trimmed = home_url_str.trim_end_matches('/');
            let domain = format!("{trimmed}/");
            self.user.blogs = vec![1];
            self.user.active_blog = Some(1);
            self.user.domain = domain.clone();
            self.user.account_domain = domain;
        }

        let mut registered: Vec<(&'static str, String)> = Vec::new();
        registered.push(("wp_head", "wp_admin_bar_header".into()));
        registered.push(("admin_head", "wp_admin_bar_header".into()));

        let header_cb = match theme_admin_bar_callback {
            Some(cb) if !cb.is_empty() => cb.to_string(),
            _ => "_admin_bar_bump_cb".to_string(),
        };
        registered.push(("wp_head", header_cb));

        do_action(ctx, "admin_bar_init", &[]);
        Ok(registered)
    }

    /// `WP_Admin_Bar::add_menu( $node )`
    pub fn add_menu<C: HookContext>(&mut self, ctx: &mut C, node: AdminBarNode) {
        self.add_node(ctx, node);
    }

    /// `WP_Admin_Bar::remove_menu( $id )`
    pub fn remove_menu(&mut self, id: &str) {
        self.remove_node(id);
    }

    /// `WP_Admin_Bar::add_node( $args )`
    pub fn add_node<C: HookContext>(&mut self, ctx: &mut C, mut args: AdminBarNode) {
        if args.id.is_empty() {
            let Some(title) = args.title.as_deref().filter(|t| !t.is_empty()) else {
                return;
            };
            self.notices.push(
                "WP_Admin_Bar::add_node: The menu ID should not be empty. (3.3.0)".to_string(),
            );
            do_action(
                ctx,
                "doing_it_wrong_run",
                &[
                    Value::String(b"WP_Admin_Bar::add_node".to_vec()),
                    Value::String(b"The menu ID should not be empty.".to_vec()),
                    Value::String(b"3.3.0".to_vec()),
                ],
            );
            let slug = sanitize_title::<C, ()>(ctx, title.trim().as_bytes(), b"")
                .unwrap_or_else(|_| title.trim().as_bytes().to_vec());
            args.id = String::from_utf8_lossy(&slug).into_owned();
        }

        // Merge with existing node if present.
        if let Some(existing) = self.get_node(&args.id) {
            if args.title.is_none() {
                args.title = existing.title;
            }
            if args.parent.is_none() {
                args.parent = existing.parent;
            }
            if args.href.is_none() {
                args.href = existing.href;
            }
            if !args.group && existing.group {
                args.group = true;
            }
            if !existing.meta.is_empty() {
                let mut merged = existing.meta;
                for (k, v) in args.meta.iter() {
                    merged.insert(k.clone(), v.clone());
                }
                args.meta = merged;
            }
        }

        // Back-compat parent IDs.
        if let Some(parent) = args.parent.as_deref() {
            let replacement = match parent {
                "my-account-with-avatar" => Some(("my-account", "3.3")),
                "my-blogs" => Some(("my-sites", "3.3")),
                _ => None,
            };
            if let Some((new_parent, version)) = replacement {
                let msg = format!(
                    "Use <code>{new_parent}</code> as the parent for the <code>{}</code> admin bar node instead of <code>{parent}</code>.",
                    args.id
                );
                do_action(
                    ctx,
                    "deprecated_argument_run",
                    &[
                        Value::String(b"WP_Admin_Bar::add_node".to_vec()),
                        Value::String(msg.into_bytes()),
                        Value::String(version.as_bytes().to_vec()),
                    ],
                );
                args.parent = Some(new_parent.to_string());
            }
        }

        self._set_node(args);
    }

    /// `WP_Admin_Bar::_set_node( $args )`
    pub fn _set_node(&mut self, node: AdminBarNode) {
        let id = node.id.clone();
        if !self.nodes.contains_key(&id) {
            self.order.push(id.clone());
        }
        self.nodes.insert(id, node);
    }

    /// `WP_Admin_Bar::get_node( $id )`
    pub fn get_node(&self, id: &str) -> Option<AdminBarNode> {
        self._get_node(id).cloned()
    }

    /// `WP_Admin_Bar::_get_node( $id )`
    pub fn _get_node(&self, id: &str) -> Option<&AdminBarNode> {
        if self.bound {
            return None;
        }
        let lookup = if id.is_empty() { "root" } else { id };
        self.nodes.get(lookup)
    }

    /// `WP_Admin_Bar::get_nodes()`
    pub fn get_nodes(&self) -> Option<Vec<AdminBarNode>> {
        let order = self._get_nodes()?;
        if order.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(order.len());
        for id in order {
            if let Some(node) = self.nodes.get(id) {
                out.push(node.clone());
            }
        }
        Some(out)
    }

    /// `WP_Admin_Bar::_get_nodes()`
    pub fn _get_nodes(&self) -> Option<&[String]> {
        if self.bound {
            return None;
        }
        Some(&self.order)
    }

    /// `WP_Admin_Bar::add_group( $args )`
    pub fn add_group<C: HookContext>(&mut self, ctx: &mut C, mut args: AdminBarNode) {
        args.group = true;
        self.add_node(ctx, args);
    }

    /// `WP_Admin_Bar::remove_node( $id )`
    pub fn remove_node(&mut self, id: &str) {
        self._unset_node(id);
    }

    /// `WP_Admin_Bar::_unset_node( $id )`
    pub fn _unset_node(&mut self, id: &str) {
        self.nodes.remove(id);
        self.order.retain(|k| k != id);
    }

    /// `WP_Admin_Bar::render()`
    pub fn render<C: ThemeContext>(
        &mut self,
        ctx: &mut C,
        is_admin: bool,
        is_mobile: bool,
    ) -> Result<String, ThemeError> {
        if let Some(root_id) = self._bind(ctx) {
            self._render(ctx, &root_id, is_admin, is_mobile)
        } else {
            Ok(String::new())
        }
    }

    /// `WP_Admin_Bar::_bind()`
    pub fn _bind<C: HookContext>(&mut self, ctx: &mut C) -> Option<String> {
        if self.bound {
            return None;
        }

        // Clear and re-add root.
        self.remove_node("root");
        self.add_node(
            ctx,
            AdminBarNode {
                id: "root".into(),
                group: false,
                ..Default::default()
            },
        );

        // Normalize nodes.
        let initial_order = self.order.clone();
        for id in &initial_order {
            if let Some(node) = self.nodes.get_mut(id) {
                node.children.clear();
                node.node_type = if node.group { "group" } else { "item" };
                node.group = false;
                if node.parent.as_deref().is_none_or(|p| p.is_empty()) {
                    node.parent = Some("root".to_string());
                }
            }
        }

        // Build tree in registration order.
        for id in &initial_order {
            if id == "root" {
                continue;
            }
            let (parent_id_orig, node_type) = match self.nodes.get(id) {
                Some(n) => (n.parent.clone().unwrap_or_default(), n.node_type),
                None => continue,
            };
            let Some(parent_type) = self.nodes.get(&parent_id_orig).map(|p| p.node_type) else {
                continue;
            };

            let group_class = if parent_id_orig == "root" {
                "ab-top-menu"
            } else {
                "ab-submenu"
            };

            if node_type == "group"
                && let Some(node) = self.nodes.get_mut(id)
            {
                let cur = node
                    .meta
                    .get(&Key::from_bytes(b"class".to_vec()))
                    .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                    .unwrap_or_default();
                let next = if cur.is_empty() {
                    group_class.to_string()
                } else {
                    format!("{cur} {group_class}")
                };
                node.meta.insert(
                    Key::from_bytes(b"class".to_vec()),
                    Value::String(next.into_bytes()),
                );
            }

            let mut target_parent = parent_id_orig.clone();

            if parent_type == "item" && node_type == "item" {
                let default_id = format!("{parent_id_orig}-default");
                if !self.nodes.contains_key(&default_id) {
                    let mut meta = PhpArray::new();
                    meta.insert(
                        Key::from_bytes(b"class".to_vec()),
                        Value::String(group_class.as_bytes().to_vec()),
                    );
                    self._set_node(AdminBarNode {
                        id: default_id.clone(),
                        parent: Some(parent_id_orig.clone()),
                        node_type: "group",
                        children: Vec::new(),
                        meta,
                        title: None,
                        href: None,
                        group: false,
                    });
                    if let Some(p) = self.nodes.get_mut(&parent_id_orig) {
                        p.children.push(default_id.clone());
                    }
                }
                target_parent = default_id;
            } else if parent_type == "group" && node_type == "group" {
                let container_id = format!("{parent_id_orig}-container");
                if !self.nodes.contains_key(&container_id) {
                    let grandparent_id = self
                        .nodes
                        .get(&parent_id_orig)
                        .and_then(|p| p.parent.clone());
                    self._set_node(AdminBarNode {
                        id: container_id.clone(),
                        node_type: "container",
                        children: vec![parent_id_orig.clone()],
                        parent: grandparent_id.clone(),
                        title: None,
                        href: None,
                        group: false,
                        meta: PhpArray::new(),
                    });
                    if let Some(gp_id) = grandparent_id
                        && let Some(gp) = self.nodes.get_mut(&gp_id)
                    {
                        if let Some(idx) = gp.children.iter().position(|c| c == &parent_id_orig) {
                            gp.children[idx] = container_id.clone();
                        } else {
                            gp.children.push(container_id.clone());
                        }
                    }
                    if let Some(p) = self.nodes.get_mut(&parent_id_orig) {
                        p.parent = Some(container_id.clone());
                    }
                }
                target_parent = container_id;
            }

            if let Some(node) = self.nodes.get_mut(id) {
                node.parent = Some(target_parent.clone());
            }
            if let Some(p) = self.nodes.get_mut(&target_parent) {
                p.children.push(id.clone());
            }
        }

        self.bound = true;
        Some("root".to_string())
    }

    /// `WP_Admin_Bar::_render( $root )`
    pub fn _render<C: ThemeContext>(
        &self,
        ctx: &mut C,
        root_id: &str,
        is_admin: bool,
        is_mobile: bool,
    ) -> Result<String, ThemeError> {
        let mut class = String::from("nojq nojs");
        if is_mobile {
            class.push_str(" mobile");
        }
        let did_body_open = ctx.hooks().did_action("wp_body_open") > 0;
        let toolbar_label = esc_attr(ctx, b"Toolbar")
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_else(|_| "Toolbar".to_string());

        let mut out = String::new();
        out.push_str("\t\t<div id=\"wpadminbar\" class=\"");
        out.push_str(&class);
        out.push_str("\">\n\t\t\t");
        if !is_admin && !did_body_open {
            out.push_str("\t\t\t\t<a class=\"screen-reader-shortcut\" href=\"#wp-toolbar\" tabindex=\"1\">Skip to toolbar</a>\n\t\t\t");
        }
        out.push_str(
            "\t\t\t<div class=\"quicklinks\" id=\"wp-toolbar\" role=\"navigation\" aria-label=\"",
        );
        out.push_str(&toolbar_label);
        out.push_str("\">\n\t\t\t\t");
        if let Some(root) = self.nodes.get(root_id) {
            let children = root.children.clone();
            for group_id in &children {
                self._render_group(ctx, group_id, None, &mut out)?;
            }
        }
        out.push_str("\t\t\t</div>\n\t\t</div>\n\n\t\t");
        Ok(out)
    }

    /// `WP_Admin_Bar::_render_container( $node )`
    pub fn _render_container<C: ThemeContext>(
        &self,
        ctx: &mut C,
        node_id: &str,
        out: &mut String,
    ) -> Result<(), ThemeError> {
        let Some(node) = self.nodes.get(node_id) else {
            return Ok(());
        };
        if node.node_type != "container" || node.children.is_empty() {
            return Ok(());
        }
        let id_attr = esc_attr(ctx, format!("wp-admin-bar-{}", node.id).as_bytes())
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        out.push_str("<div id=\"");
        out.push_str(&id_attr);
        out.push_str("\" class=\"ab-group-container\">");
        for child_id in &node.children {
            self._render_group(ctx, child_id, None, out)?;
        }
        out.push_str("</div>");
        Ok(())
    }

    /// `WP_Admin_Bar::_render_group( $node, $menu_title = false )`
    pub fn _render_group<C: ThemeContext>(
        &self,
        ctx: &mut C,
        node_id: &str,
        menu_title: Option<&str>,
        out: &mut String,
    ) -> Result<(), ThemeError> {
        let Some(node) = self.nodes.get(node_id) else {
            return Ok(());
        };
        if node.node_type == "container" {
            return self._render_container(ctx, node_id, out);
        }
        if node.node_type != "group" || node.children.is_empty() {
            return Ok(());
        }

        let class_attr = node
            .meta
            .get(&Key::from_bytes(b"class".to_vec()))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .filter(|s| !s.is_empty())
            .map(|c| {
                let esc = esc_attr(ctx, c.trim().as_bytes())
                    .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                    .unwrap_or_default();
                format!(" class=\"{esc}\"")
            })
            .unwrap_or_default();

        let id_attr = esc_attr(ctx, format!("wp-admin-bar-{}", node.id).as_bytes())
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();

        if let Some(mt) = menu_title.filter(|s| !s.is_empty()) {
            let mt_attr = esc_attr(ctx, mt.as_bytes())
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            out.push_str(&format!(
                "<ul role='menu' aria-label='{mt_attr}' id='{id_attr}'{class_attr}>"
            ));
        } else {
            out.push_str(&format!("<ul role='menu' id='{id_attr}'{class_attr}>"));
        }

        for item_id in &node.children {
            self._render_item(ctx, item_id, out)?;
        }
        out.push_str("</ul>");
        Ok(())
    }

    /// `WP_Admin_Bar::_render_item( $node )`
    pub fn _render_item<C: ThemeContext>(
        &self,
        ctx: &mut C,
        node_id: &str,
        out: &mut String,
    ) -> Result<(), ThemeError> {
        let Some(node) = self.nodes.get(node_id) else {
            return Ok(());
        };
        if node.node_type != "item" {
            return Ok(());
        }

        let is_parent = !node.children.is_empty();
        let has_link = node.href.as_deref().is_some_and(|h| !h.is_empty());
        let is_root_top_item = node.parent.as_deref() == Some("root-default");
        let is_top_secondary_item = node.parent.as_deref() == Some("top-secondary");

        let mut aria_attributes = String::new();
        if let Some(ti_val) = node.meta.get(&Key::from_bytes(b"tabindex".to_vec())) {
            let ti_str = String::from_utf8_lossy(&ti_val.to_string_bytes()).into_owned();
            if let Ok(n) = ti_str.trim().parse::<i64>() {
                aria_attributes.push_str(&format!(" tabindex=\"{n}\""));
            } else if let Ok(f) = ti_str.trim().parse::<f64>()
                && f.is_finite()
            {
                aria_attributes.push_str(&format!(" tabindex=\"{}\"", f as i64));
            }
        }
        aria_attributes.push_str(" role=\"menuitem\"");

        let mut menuclass = String::new();
        let mut arrow = "";
        if is_parent {
            menuclass.push_str("menupop ");
            aria_attributes.push_str(" aria-expanded=\"false\"");
        }
        if let Some(cls) = node.meta.get(&Key::from_bytes(b"class".to_vec())) {
            let cls_bytes = cls.to_string_bytes();
            let s = String::from_utf8_lossy(&cls_bytes);
            if !s.is_empty() {
                menuclass.push_str(&s);
            }
        }
        if !is_root_top_item && !is_top_secondary_item && is_parent {
            arrow = "<span class=\"wp-admin-bar-arrow\" aria-hidden=\"true\"></span>";
        }
        let menuclass_attr = if !menuclass.is_empty() {
            let esc = esc_attr(ctx, menuclass.trim().as_bytes())
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            format!(" class=\"{esc}\"")
        } else {
            String::new()
        };

        let id_attr = esc_attr(ctx, format!("wp-admin-bar-{}", node.id).as_bytes())
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        out.push_str(&format!("<li role='group' id='{id_attr}'{menuclass_attr}>"));

        if has_link {
            let href = node.href.as_deref().unwrap_or("");
            let href_esc = esc_url(
                ctx,
                Value::String(href.as_bytes().to_vec()),
                Value::Null,
                Value::String(b"display".to_vec()),
            )
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
            out.push_str(&format!(
                "<a class='ab-item'{aria_attributes} href='{href_esc}'"
            ));
        } else {
            out.push_str(&format!(
                "<div class=\"ab-item ab-empty-item\"{aria_attributes}"
            ));
        }

        for attr in ["onclick", "target", "title", "rel", "lang", "dir"] {
            if let Some(v) = node.meta.get(&Key::from_bytes(attr.as_bytes().to_vec())) {
                let bytes = v.to_string_bytes();
                if bytes.is_empty() || bytes == b"0" {
                    continue;
                }
                if attr == "onclick" {
                    let escaped = esc_js(ctx, &bytes)
                        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                        .unwrap_or_default();
                    out.push_str(&format!(" {attr}=\"{escaped}\""));
                } else {
                    let escaped = esc_attr(ctx, &bytes)
                        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                        .unwrap_or_default();
                    out.push_str(&format!(" {attr}='{escaped}'"));
                }
            }
        }

        let title = node.title.as_deref().unwrap_or("");
        out.push_str(&format!(">{arrow}{title}"));
        if has_link {
            out.push_str("</a>");
        } else {
            out.push_str("</div>");
        }

        if is_parent {
            out.push_str("<div class=\"ab-sub-wrapper\">");
            let menu_title = node
                .meta
                .get(&Key::from_bytes(b"menu_title".to_vec()))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .filter(|s| !s.is_empty());
            for child_group in &node.children {
                self._render_group(ctx, child_group, menu_title.as_deref(), out)?;
            }
            out.push_str("</div>");
        }

        if let Some(html_val) = node.meta.get(&Key::from_bytes(b"html".to_vec())) {
            let bytes = html_val.to_string_bytes();
            if !bytes.is_empty() && bytes != b"0" {
                out.push_str(&String::from_utf8_lossy(&bytes));
            }
        }

        out.push_str("</li>");
        Ok(())
    }

    /// `WP_Admin_Bar::recursive_render( $id, $node )` (deprecated since 3.3.0)
    pub fn recursive_render<C: ThemeContext>(
        &self,
        ctx: &mut C,
        _id: &str,
        node_id: &str,
    ) -> Result<String, ThemeError> {
        do_action(
            ctx,
            "deprecated_function_run",
            &[
                Value::String(b"WP_Admin_Bar::recursive_render".to_vec()),
                Value::String(b"WP_Admin_bar::render(), WP_Admin_Bar::_render_item()".to_vec()),
                Value::String(b"3.3.0".to_vec()),
            ],
        );
        let mut out = String::new();
        self._render_item(ctx, node_id, &mut out)?;
        Ok(out)
    }

    /// `WP_Admin_Bar::add_menus()`
    pub fn add_menus<C: HookContext>(
        &self,
        ctx: &mut C,
        is_network_admin: bool,
        is_user_admin: bool,
    ) -> Vec<(&'static str, &'static str, i64)> {
        let mut regs: Vec<(&'static str, &'static str, i64)> = vec![
            ("admin_bar_menu", "wp_admin_bar_my_account_menu", 0),
            ("admin_bar_menu", "wp_admin_bar_my_account_item", 9991),
            ("admin_bar_menu", "wp_admin_bar_recovery_mode_menu", 9992),
            ("admin_bar_menu", "wp_admin_bar_search_menu", 9999),
            ("admin_bar_menu", "wp_admin_bar_sidebar_toggle", 0),
            ("admin_bar_menu", "wp_admin_bar_wp_menu", 10),
            ("admin_bar_menu", "wp_admin_bar_my_sites_menu", 20),
            ("admin_bar_menu", "wp_admin_bar_site_menu", 30),
            ("admin_bar_menu", "wp_admin_bar_edit_site_menu", 40),
            ("admin_bar_menu", "wp_admin_bar_customize_menu", 40),
            ("admin_bar_menu", "wp_admin_bar_updates_menu", 50),
            ("admin_bar_menu", "wp_admin_bar_command_palette_menu", 55),
        ];
        if !is_network_admin && !is_user_admin {
            regs.push(("admin_bar_menu", "wp_admin_bar_comments_menu", 60));
            regs.push(("admin_bar_menu", "wp_admin_bar_new_content_menu", 70));
        }
        regs.push(("admin_bar_menu", "wp_admin_bar_edit_menu", 80));
        regs.push(("admin_bar_menu", "wp_admin_bar_add_secondary_groups", 200));

        do_action(ctx, "add_admin_bar_menus", &[]);
        regs
    }
}
