//! Full Toolbar API port:
//! - `wp-includes/class-wp-admin-bar.php` (`WP_Admin_Bar`, 23 symbols)
//! - `wp-includes/admin-bar.php` (all 27 remaining functions & hooks)

use crate::{ThemeContext, ThemeError};
use std::collections::BTreeMap;
use wprs_feeds::content;
use wprs_hooks::{apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value};

fn sv(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn s_from_v(v: &Value) -> String {
    String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
}

fn k(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn esc_attr<C: ThemeContext>(ctx: &mut C, s: &str) -> String {
    content::esc_attr(ctx, s.as_bytes())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

fn esc_url<C: ThemeContext>(ctx: &mut C, s: &str) -> String {
    content::esc_url(ctx, s.as_bytes())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

fn esc_html<C: ThemeContext>(ctx: &mut C, s: &str) -> String {
    crate::comments::esc_html(ctx, s.as_bytes())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

fn esc_js(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\r' => {}
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

fn option_str<C: ThemeContext>(ctx: &mut C, name: &str) -> String {
    crate::admin_bar::option(ctx, name).unwrap_or_default()
}

fn home_url_str<C: ThemeContext>(ctx: &mut C, path: &str) -> String {
    content::home_url(ctx, path.as_bytes())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_else(|_| path.to_string())
}

fn admin_url_str<C: ThemeContext>(ctx: &mut C, path: &str) -> String {
    let base = option_str(ctx, "siteurl");
    let base = base.trim_end_matches('/');
    let mut url = format!("{base}/wp-admin/");
    if !path.is_empty() {
        url.push_str(path.trim_start_matches('/'));
    }
    url
}

fn sanitize_title_simple(s: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in s.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_ascii_whitespace())
            && !prev_dash
            && !out.is_empty()
        {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

fn strip_all_tags(s: &str) -> String {
    wprs_formatting::text::strip_all_tags::<String>(&sv(s), true)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

fn html_excerpt(text: &str, max_chars: usize, more: &str) -> String {
    let stripped = strip_all_tags(text);
    let mut excerpt: String = stripped.chars().take(max_chars).collect();
    let cut = excerpt.match_indices('&').map(|(at, _)| at).find(|at| {
        let tail = &excerpt[at + 1..];
        tail.chars().count() <= 6 && !tail.contains([';', ' ', '\t', '\n', '\r', '\x0b', '\x0c'])
    });
    if let Some(at) = cut {
        excerpt.truncate(at);
    }
    if excerpt != stripped {
        excerpt = format!(
            "{}{more}",
            excerpt.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0b'])
        );
    }
    excerpt
}

fn add_query_arg_pairs(base: &str, pairs: &[(&str, &str)]) -> String {
    let mut url = base.to_string();
    let mut has_q = url.contains('?');
    for (key, val) in pairs {
        url.push(if has_q { '&' } else { '?' });
        has_q = true;
        url.push_str(key);
        url.push('=');
        url.push_str(val);
    }
    url
}

fn urlencode_str(s: &str) -> String {
    String::from_utf8_lossy(&wprs_formatting::query_arg::urlencode(s.as_bytes())).into_owned()
}

fn rawurlencode_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn number_format_i18n(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(bytes.len() + bytes.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

/// Per-request admin bar visibility override (`global $show_admin_bar`).
#[derive(Debug, Default)]
pub struct AdminBarState {
    pub show_override: Option<bool>,
    pub rendered: bool,
    pub wp_head_callbacks: Vec<String>,
    pub admin_head_callbacks: Vec<String>,
    pub enqueued_scripts: Vec<String>,
    pub enqueued_styles: Vec<String>,
}

/// Node kind once bound by `WP_Admin_Bar::_bind()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminBarNodeType {
    Item,
    Group,
    Container,
}

/// Input arguments for `WP_Admin_Bar::add_node()` / `add_group()`.
#[derive(Clone, Debug, Default)]
pub struct AdminBarNodeArgs {
    pub id: Option<String>,
    pub title: Option<String>,
    pub parent: Option<String>,
    pub href: Option<String>,
    pub group: Option<bool>,
    pub meta: BTreeMap<String, String>,
}

/// Stored or bound toolbar node (`WP_Admin_Bar` node object).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminBarNode {
    pub id: String,
    pub title: Option<String>,
    pub parent: Option<String>,
    pub href: Option<String>,
    pub group: bool,
    pub meta: BTreeMap<String, String>,
    pub node_type: Option<AdminBarNodeType>,
    pub children: Vec<AdminBarNode>,
}

impl AdminBarNode {
    pub fn to_php_array(&self) -> PhpArray {
        let mut a = PhpArray::new();
        a.insert(k("id"), sv(&self.id));
        a.insert(
            k("title"),
            self.title.as_deref().map(sv).unwrap_or(Value::Bool(false)),
        );
        a.insert(
            k("parent"),
            self.parent.as_deref().map(sv).unwrap_or(Value::Bool(false)),
        );
        a.insert(
            k("href"),
            self.href.as_deref().map(sv).unwrap_or(Value::Bool(false)),
        );
        if let Some(nt) = self.node_type {
            let t = match nt {
                AdminBarNodeType::Item => "item",
                AdminBarNodeType::Group => "group",
                AdminBarNodeType::Container => "container",
            };
            a.insert(k("type"), sv(t));
        } else {
            a.insert(k("group"), Value::Bool(self.group));
        }
        let mut m = PhpArray::new();
        for (mk, mv) in &self.meta {
            m.insert(k(mk), sv(mv));
        }
        a.insert(k("meta"), Value::Array(m));
        a
    }
}

/// User blog metadata populated by `WP_Admin_Bar::initialize()`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdminBarUser {
    pub domain: String,
    pub account_domain: String,
    pub blog_ids: Vec<u64>,
    pub active_blog_id: Option<u64>,
}

/// `WP_Admin_Bar` (`wp-includes/class-wp-admin-bar.php`).
#[derive(Clone, Debug, Default)]
pub struct WpAdminBar {
    nodes_order: Vec<String>,
    nodes: BTreeMap<String, AdminBarNode>,
    bound: bool,
    pub user: AdminBarUser,
    pub menu: Vec<String>,
    pub menus_added: Vec<String>,
}

impl WpAdminBar {
    pub fn new() -> Self {
        Self::default()
    }

    /// `WP_Admin_Bar::initialize()`.
    /// Fires action `admin_bar_init`.
    pub fn initialize<C: ThemeContext>(&mut self, ctx: &mut C) {
        self.user = AdminBarUser::default();
        if ctx.current_user_id() != 0 {
            let home = home_url_str(ctx, "");
            let domain = format!("{}/", home.trim_end_matches('/'));
            self.user.domain = domain.clone();
            self.user.account_domain = domain;
            self.user.blog_ids = vec![1];
            self.user.active_blog_id = Some(1);
        }
        let st = ctx.theme_state().features.get_mut::<AdminBarState>();
        st.wp_head_callbacks.push("wp_admin_bar_header".into());
        st.admin_head_callbacks.push("wp_admin_bar_header".into());
        st.wp_head_callbacks.push("_admin_bar_bump_cb".into());
        st.enqueued_scripts.push("admin-bar".into());
        st.enqueued_styles.push("admin-bar".into());

        do_action(ctx, "admin_bar_init", &[]);
    }

    /// `WP_Admin_Bar::add_menu()`.
    pub fn add_menu(&mut self, args: AdminBarNodeArgs) {
        self.add_node(args);
    }

    /// `WP_Admin_Bar::remove_menu()`.
    pub fn remove_menu(&mut self, id: &str) {
        self.remove_node(id);
    }

    /// `WP_Admin_Bar::add_node()`.
    pub fn add_node(&mut self, args: AdminBarNodeArgs) {
        let id = match args.id.as_deref().filter(|s| !s.is_empty()) {
            Some(s) => s.to_string(),
            None => match args.title.as_deref().filter(|s| !s.is_empty()) {
                Some(t) => sanitize_title_simple(t),
                None => return,
            },
        };

        let existing = self.get_node(&id);
        let mut node = match existing {
            Some(prev) => prev,
            None => AdminBarNode {
                id: id.clone(),
                title: None,
                parent: None,
                href: None,
                group: false,
                meta: BTreeMap::new(),
                node_type: None,
                children: Vec::new(),
            },
        };

        if let Some(t) = args.title {
            node.title = Some(t);
        }
        if let Some(p) = args.parent {
            node.parent = if p.is_empty() { None } else { Some(p) };
        }
        if let Some(h) = args.href {
            node.href = if h.is_empty() { None } else { Some(h) };
        }
        if let Some(g) = args.group {
            node.group = g;
        }
        for (mk, mv) in args.meta {
            node.meta.insert(mk, mv);
        }

        // Back-compat parent remapping.
        if let Some(p) = node.parent.as_deref() {
            let mapped = match p {
                "my-account-with-avatar" => Some("my-account"),
                "my-blogs" => Some("my-sites"),
                _ => None,
            };
            if let Some(np) = mapped {
                node.parent = Some(np.to_string());
            }
        }

        self._set_node(node);
    }

    /// `WP_Admin_Bar::_set_node()`.
    pub fn _set_node(&mut self, node: AdminBarNode) {
        if !self.nodes.contains_key(&node.id) {
            self.nodes_order.push(node.id.clone());
        }
        self.nodes.insert(node.id.clone(), node);
    }

    /// `WP_Admin_Bar::get_node()`.
    pub fn get_node(&self, id: &str) -> Option<AdminBarNode> {
        self._get_node(id).cloned()
    }

    /// `WP_Admin_Bar::_get_node()`.
    pub fn _get_node(&self, id: &str) -> Option<&AdminBarNode> {
        if self.bound {
            return None;
        }
        let lookup = if id.is_empty() { "root" } else { id };
        self.nodes.get(lookup)
    }

    /// `WP_Admin_Bar::get_nodes()`.
    pub fn get_nodes(&self) -> Option<Vec<AdminBarNode>> {
        self._get_nodes()
            .filter(|v| !v.is_empty())
            .map(|v| v.into_iter().cloned().collect())
    }

    /// `WP_Admin_Bar::_get_nodes()`.
    pub fn _get_nodes(&self) -> Option<Vec<&AdminBarNode>> {
        if self.bound {
            return None;
        }
        Some(
            self.nodes_order
                .iter()
                .filter_map(|id| self.nodes.get(id))
                .collect(),
        )
    }

    /// `WP_Admin_Bar::add_group()`.
    pub fn add_group(&mut self, mut args: AdminBarNodeArgs) {
        args.group = Some(true);
        self.add_node(args);
    }

    /// `WP_Admin_Bar::remove_node()`.
    pub fn remove_node(&mut self, id: &str) {
        self._unset_node(id);
    }

    /// `WP_Admin_Bar::_unset_node()`.
    pub fn _unset_node(&mut self, id: &str) {
        self.nodes.remove(id);
        self.nodes_order.retain(|k| k != id);
    }

    /// `WP_Admin_Bar::_bind()`.
    pub fn _bind(&mut self) -> Option<AdminBarNode> {
        if self.bound {
            return None;
        }

        self.remove_node("root");
        self.add_node(AdminBarNodeArgs {
            id: Some("root".into()),
            group: Some(false),
            ..Default::default()
        });

        // Normalize all nodes: set type, children, and default parent = 'root'.
        let order_snapshot = self.nodes_order.clone();
        for id in &order_snapshot {
            if let Some(n) = self.nodes.get_mut(id) {
                n.children.clear();
                n.node_type = Some(if n.group {
                    AdminBarNodeType::Group
                } else {
                    AdminBarNodeType::Item
                });
                if n.parent.as_deref().is_none_or(|p| p.is_empty()) {
                    n.parent = Some("root".into());
                }
            }
        }

        // We build parent -> child_ids edges matching PHP's object-reference mutation.
        let mut child_ids: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for id in &order_snapshot {
            child_ids.insert(id.clone(), Vec::new());
        }

        for id in &order_snapshot {
            if id == "root" {
                continue;
            }
            let (mut parent_id, node_type) = {
                let Some(n) = self.nodes.get(id) else {
                    continue;
                };
                (
                    n.parent.clone().unwrap_or_else(|| "root".into()),
                    n.node_type.unwrap_or(AdminBarNodeType::Item),
                )
            };

            let Some(parent_type) = self.nodes.get(&parent_id).and_then(|p| p.node_type) else {
                continue;
            };

            let group_class = if parent_id == "root" {
                "ab-top-menu"
            } else {
                "ab-submenu"
            };

            if node_type == AdminBarNodeType::Group
                && let Some(n) = self.nodes.get_mut(id)
            {
                let cur = n.meta.get("class").cloned().unwrap_or_default();
                let new_class = if cur.is_empty() {
                    group_class.to_string()
                } else {
                    format!("{cur} {group_class}")
                };
                n.meta.insert("class".into(), new_class);
            }

            if parent_type == AdminBarNodeType::Item && node_type == AdminBarNodeType::Item {
                let default_id = format!("{parent_id}-default");
                if !self.nodes.contains_key(&default_id) {
                    let mut meta = BTreeMap::new();
                    meta.insert("class".into(), group_class.to_string());
                    self._set_node(AdminBarNode {
                        id: default_id.clone(),
                        title: None,
                        parent: Some(parent_id.clone()),
                        href: None,
                        group: true,
                        meta,
                        node_type: Some(AdminBarNodeType::Group),
                        children: Vec::new(),
                    });
                    child_ids.insert(default_id.clone(), Vec::new());
                    child_ids
                        .entry(parent_id.clone())
                        .or_default()
                        .push(default_id.clone());
                }
                parent_id = default_id;
            } else if parent_type == AdminBarNodeType::Group && node_type == AdminBarNodeType::Group
            {
                let container_id = format!("{parent_id}-container");
                if !self.nodes.contains_key(&container_id) {
                    let grandparent_id = self
                        .nodes
                        .get(&parent_id)
                        .and_then(|p| p.parent.clone())
                        .unwrap_or_default();
                    let gp_exists =
                        !grandparent_id.is_empty() && self.nodes.contains_key(&grandparent_id);
                    self._set_node(AdminBarNode {
                        id: container_id.clone(),
                        title: None,
                        parent: if gp_exists {
                            Some(grandparent_id.clone())
                        } else {
                            None
                        },
                        href: None,
                        group: false,
                        meta: BTreeMap::new(),
                        node_type: Some(AdminBarNodeType::Container),
                        children: Vec::new(),
                    });
                    child_ids.insert(container_id.clone(), vec![parent_id.clone()]);
                    if gp_exists {
                        let gp_children = child_ids.entry(grandparent_id).or_default();
                        if let Some(pos) = gp_children.iter().position(|c| c == &parent_id) {
                            gp_children[pos] = container_id.clone();
                        } else {
                            gp_children.push(container_id.clone());
                        }
                    }
                    if let Some(p) = self.nodes.get_mut(&parent_id) {
                        p.parent = Some(container_id.clone());
                    }
                }
                parent_id = container_id;
            }

            if let Some(n) = self.nodes.get_mut(id) {
                n.parent = Some(parent_id.clone());
            }
            child_ids.entry(parent_id).or_default().push(id.clone());
        }

        fn materialize(
            id: &str,
            nodes: &BTreeMap<String, AdminBarNode>,
            child_ids: &BTreeMap<String, Vec<String>>,
            depth: usize,
        ) -> Option<AdminBarNode> {
            if depth > 64 {
                return None;
            }
            let mut node = nodes.get(id)?.clone();
            if let Some(kids) = child_ids.get(id) {
                node.children = kids
                    .iter()
                    .filter_map(|cid| materialize(cid, nodes, child_ids, depth + 1))
                    .collect();
            }
            Some(node)
        }

        let root = materialize("root", &self.nodes, &child_ids, 0);
        self.bound = true;
        root
    }

    /// `WP_Admin_Bar::render()`.
    pub fn render<C: ThemeContext>(&mut self, ctx: &mut C, is_admin: bool) -> String {
        match self._bind() {
            Some(root) => self._render(ctx, &root, is_admin),
            None => String::new(),
        }
    }

    /// `WP_Admin_Bar::_render()`.
    pub fn _render<C: ThemeContext>(
        &self,
        ctx: &mut C,
        root: &AdminBarNode,
        is_admin: bool,
    ) -> String {
        let mut class = "nojq nojs".to_string();
        if ctx.theme_state().mobile {
            class.push_str(" mobile");
        }
        let mut out = String::new();
        out.push_str(&format!("\t\t<div id=\"wpadminbar\" class=\"{class}\">\n"));
        if !is_admin && ctx.hooks().did_action("wp_body_open") == 0 {
            out.push_str("\t\t\t\t\t\t\t<a class=\"screen-reader-shortcut\" href=\"#wp-toolbar\" tabindex=\"1\">Skip to toolbar</a>\n");
            out.push_str("\t\t\t\t\t\t");
        } else {
            out.push_str("\t\t\t\t\t\t");
        }
        let toolbar_label = esc_attr(ctx, "Toolbar");
        out.push_str(&format!(
            "<div class=\"quicklinks\" id=\"wp-toolbar\" role=\"navigation\" aria-label=\"{toolbar_label}\">\n\t\t\t\t"
        ));
        for group in &root.children {
            self._render_group(ctx, group, None, &mut out);
        }
        out.push_str("\t\t\t</div>\n\t\t</div>\n\n\t\t");
        out
    }

    /// `WP_Admin_Bar::_render_container()`.
    pub fn _render_container<C: ThemeContext>(
        &self,
        ctx: &mut C,
        node: &AdminBarNode,
        out: &mut String,
    ) {
        if node.node_type != Some(AdminBarNodeType::Container) || node.children.is_empty() {
            return;
        }
        let id_attr = esc_attr(ctx, &format!("wp-admin-bar-{}", node.id));
        out.push_str(&format!(
            "<div id=\"{id_attr}\" class=\"ab-group-container\">"
        ));
        for group in &node.children {
            self._render_group(ctx, group, None, out);
        }
        out.push_str("</div>");
    }

    /// `WP_Admin_Bar::_render_group()`.
    pub fn _render_group<C: ThemeContext>(
        &self,
        ctx: &mut C,
        node: &AdminBarNode,
        menu_title: Option<&str>,
        out: &mut String,
    ) {
        if node.node_type == Some(AdminBarNodeType::Container) {
            self._render_container(ctx, node, out);
            return;
        }
        if node.node_type != Some(AdminBarNodeType::Group) || node.children.is_empty() {
            return;
        }
        let class_attr = match node
            .meta
            .get("class")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            Some(c) => format!(" class=\"{}\"", esc_attr(ctx, c)),
            None => String::new(),
        };
        let id_attr = esc_attr(ctx, &format!("wp-admin-bar-{}", node.id));
        match menu_title.filter(|m| !m.is_empty() && *m != "0") {
            None => {
                out.push_str(&format!("<ul role='menu' id='{id_attr}'{class_attr}>"));
            }
            Some(mt) => {
                let aria = esc_attr(ctx, mt);
                out.push_str(&format!(
                    "<ul role='menu' aria-label='{aria}' id='{id_attr}'{class_attr}>"
                ));
            }
        }
        for item in &node.children {
            self._render_item(ctx, item, out);
        }
        out.push_str("</ul>");
    }

    /// `WP_Admin_Bar::_render_item()`.
    pub fn _render_item<C: ThemeContext>(
        &self,
        ctx: &mut C,
        node: &AdminBarNode,
        out: &mut String,
    ) {
        if node.node_type != Some(AdminBarNodeType::Item) {
            return;
        }
        let is_parent = !node.children.is_empty();
        let has_link = node.href.as_deref().is_some_and(|h| !h.is_empty());
        let is_root_top_item = node.parent.as_deref() == Some("root-default");
        let is_top_secondary_item = node.parent.as_deref() == Some("top-secondary");

        let tabindex = node
            .meta
            .get("tabindex")
            .and_then(|s| s.trim().parse::<f64>().ok())
            .map(|f| (f as i64).to_string());
        let mut aria_attributes = match tabindex {
            Some(ti) => format!(" tabindex=\"{ti}\""),
            None => String::new(),
        };
        aria_attributes.push_str(" role=\"menuitem\"");

        let mut menuclass = String::new();
        let mut arrow = "";
        if is_parent {
            menuclass.push_str("menupop ");
            aria_attributes.push_str(" aria-expanded=\"false\"");
        }
        if let Some(c) = node.meta.get("class").filter(|s| !s.is_empty()) {
            menuclass.push_str(c);
        }
        if !is_root_top_item && !is_top_secondary_item && is_parent {
            arrow = "<span class=\"wp-admin-bar-arrow\" aria-hidden=\"true\"></span>";
        }
        let menuclass_attr = if !menuclass.is_empty() {
            format!(" class=\"{}\"", esc_attr(ctx, menuclass.trim()))
        } else {
            String::new()
        };

        let id_attr = esc_attr(ctx, &format!("wp-admin-bar-{}", node.id));
        out.push_str(&format!("<li role='group' id='{id_attr}'{menuclass_attr}>"));

        if has_link {
            let href = esc_url(ctx, node.href.as_deref().unwrap_or(""));
            out.push_str(&format!(
                "<a class='ab-item'{aria_attributes} href='{href}'"
            ));
        } else {
            out.push_str(&format!(
                "<div class=\"ab-item ab-empty-item\"{aria_attributes}"
            ));
        }

        for attr_name in ["onclick", "target", "title", "rel", "lang", "dir"] {
            if let Some(val) = node
                .meta
                .get(attr_name)
                .filter(|s| !s.is_empty() && *s != "0")
            {
                if attr_name == "onclick" {
                    out.push_str(&format!(" {attr_name}=\"{}\"", esc_js(val)));
                } else {
                    out.push_str(&format!(" {attr_name}='{}'", esc_attr(ctx, val)));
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
            let menu_title = node.meta.get("menu_title").map(String::as_str);
            for group in &node.children {
                self._render_group(ctx, group, menu_title, out);
            }
            out.push_str("</div>");
        }

        if let Some(html) = node.meta.get("html").filter(|s| !s.is_empty() && *s != "0") {
            out.push_str(html);
        }
        out.push_str("</li>");
    }

    /// `WP_Admin_Bar::recursive_render()` (deprecated wrapper around `_render_item`).
    pub fn recursive_render<C: ThemeContext>(
        &self,
        ctx: &mut C,
        _id: &str,
        node: &AdminBarNode,
    ) -> String {
        let mut out = String::new();
        self._render_item(ctx, node, &mut out);
        out
    }

    /// `WP_Admin_Bar::add_menus()`.
    /// Fires action `add_admin_bar_menus`.
    pub fn add_menus<C: ThemeContext>(&mut self, ctx: &mut C) {
        self.menus_added = vec![
            "wp_admin_bar_my_account_menu".into(),
            "wp_admin_bar_my_account_item".into(),
            "wp_admin_bar_recovery_mode_menu".into(),
            "wp_admin_bar_search_menu".into(),
            "wp_admin_bar_sidebar_toggle".into(),
            "wp_admin_bar_wp_menu".into(),
            "wp_admin_bar_my_sites_menu".into(),
            "wp_admin_bar_site_menu".into(),
            "wp_admin_bar_edit_site_menu".into(),
            "wp_admin_bar_customize_menu".into(),
            "wp_admin_bar_updates_menu".into(),
            "wp_admin_bar_command_palette_menu".into(),
            "wp_admin_bar_comments_menu".into(),
            "wp_admin_bar_new_content_menu".into(),
            "wp_admin_bar_edit_menu".into(),
            "wp_admin_bar_add_secondary_groups".into(),
        ];
        do_action(ctx, "add_admin_bar_menus", &[]);
    }
}

// =========================================================================
// wp-includes/admin-bar.php functions & hooks
// =========================================================================

/// `show_admin_bar( $show )`.
pub fn show_admin_bar<C: ThemeContext>(ctx: &mut C, show: bool) {
    ctx.theme_state()
        .features
        .get_mut::<AdminBarState>()
        .show_override = Some(show);
}

/// `_get_admin_bar_pref( $context = 'front', $user = 0 )`.
pub fn _get_admin_bar_pref<C: ThemeContext>(
    ctx: &mut C,
    context: &str,
    user_id: u64,
) -> Result<bool, ThemeError> {
    let uid = if user_id == 0 {
        ctx.current_user_id()
    } else {
        user_id
    };
    if uid == 0 {
        return Ok(true);
    }
    let p = ctx.table_prefix();
    let key = format!("show_admin_bar_{context}");
    let esc_key = String::from_utf8_lossy(&wprs_db::esc_sql(key.as_bytes())).into_owned();
    let pref = ctx.query_column(&format!(
        "SELECT meta_value FROM {p}usermeta WHERE user_id = {uid} AND meta_key = '{esc_key}' ORDER BY umeta_id LIMIT 1"
    ))?;
    Ok(pref.first().is_none_or(|v| v == b"true"))
}

/// `is_admin_bar_showing()`.
/// Fires filter `show_admin_bar`.
pub fn is_admin_bar_showing<C: ThemeContext>(
    ctx: &mut C,
    is_admin: bool,
    pagenow: &str,
    is_embed: bool,
    is_json: bool,
) -> Result<bool, ThemeError> {
    if is_embed || is_json {
        return Ok(false);
    }
    if is_admin {
        return Ok(true);
    }
    let initial = match ctx
        .theme_state()
        .features
        .get_mut::<AdminBarState>()
        .show_override
    {
        Some(v) => v,
        None => {
            if ctx.current_user_id() == 0 || pagenow == "wp-login.php" {
                false
            } else {
                _get_admin_bar_pref(ctx, "front", 0)?
            }
        }
    };
    let filtered = apply_filters(ctx, "show_admin_bar", Value::Bool(initial), &[]).to_bool();
    ctx.theme_state()
        .features
        .get_mut::<AdminBarState>()
        .show_override = Some(filtered);
    Ok(filtered)
}

/// `_wp_admin_bar_init()`.
/// Fires filter `wp_admin_bar_class`.
pub fn _wp_admin_bar_init<C: ThemeContext>(
    ctx: &mut C,
    is_admin: bool,
    pagenow: &str,
) -> Result<Option<WpAdminBar>, ThemeError> {
    if !is_admin_bar_showing(ctx, is_admin, pagenow, false, false)? {
        return Ok(None);
    }
    let class_name = s_from_v(&apply_filters(
        ctx,
        "wp_admin_bar_class",
        sv("WP_Admin_Bar"),
        &[],
    ));
    if class_name.is_empty() {
        return Ok(None);
    }
    let mut bar = WpAdminBar::new();
    bar.initialize(ctx);
    bar.add_menus(ctx);
    Ok(Some(bar))
}

/// `wp_admin_bar_render()` lifecycle: fires `admin_bar_menu`,
/// `wp_before_admin_bar_render`, renders bar, fires `wp_after_admin_bar_render`.
pub fn wp_admin_bar_render_lifecycle<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    is_admin: bool,
) -> String {
    do_action(ctx, "admin_bar_menu", &[]);
    do_action(ctx, "wp_before_admin_bar_render", &[]);
    let html = bar.render(ctx, is_admin);
    do_action(ctx, "wp_after_admin_bar_render", &[]);
    ctx.theme_state()
        .features
        .get_mut::<AdminBarState>()
        .rendered = true;
    html
}

/// `wp_admin_bar_wp_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_wp_menu<C: ThemeContext>(ctx: &mut C, bar: &mut WpAdminBar) {
    let can_read = ctx.theme_can("read", &[]).unwrap_or(false);
    let about_url = can_read.then(|| admin_url_str(ctx, "about.php"));
    let contribute_url = can_read.then(|| admin_url_str(ctx, "contribute.php"));

    let mut meta = BTreeMap::new();
    if about_url.is_some() {
        meta.insert("menu_title".into(), "About WordPress".into());
    } else {
        meta.insert("tabindex".into(), "0".into());
    }

    bar.add_node(AdminBarNodeArgs {
        id: Some("wp-logo".into()),
        title: Some(
            "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"screen-reader-text\">About WordPress</span>".into(),
        ),
        href: about_url.clone(),
        meta,
        ..Default::default()
    });

    if let Some(u) = about_url {
        bar.add_node(AdminBarNodeArgs {
            parent: Some("wp-logo".into()),
            id: Some("about".into()),
            title: Some("About WordPress".into()),
            href: Some(u),
            ..Default::default()
        });
    }
    if let Some(u) = contribute_url {
        bar.add_node(AdminBarNodeArgs {
            parent: Some("wp-logo".into()),
            id: Some("contribute".into()),
            title: Some("Get Involved".into()),
            href: Some(u),
            ..Default::default()
        });
    }
    for (id, title, href) in [
        ("wporg", "WordPress.org", "https://wordpress.org/"),
        (
            "documentation",
            "Documentation",
            "https://wordpress.org/documentation/",
        ),
        ("learn", "Learn WordPress", "https://learn.wordpress.org/"),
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
        bar.add_node(AdminBarNodeArgs {
            parent: Some("wp-logo-external".into()),
            id: Some(id.into()),
            title: Some(title.into()),
            href: Some(href.into()),
            ..Default::default()
        });
    }
}

/// `wp_admin_bar_sidebar_toggle( $wp_admin_bar )`.
pub fn wp_admin_bar_sidebar_toggle(bar: &mut WpAdminBar, is_admin: bool) {
    if is_admin {
        bar.add_node(AdminBarNodeArgs {
            id: Some("menu-toggle".into()),
            title: Some(
                "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"screen-reader-text\">Menu</span>".into(),
            ),
            href: Some("#".into()),
            ..Default::default()
        });
    }
}

/// `wp_admin_bar_my_account_item( $wp_admin_bar )`.
pub fn wp_admin_bar_my_account_item<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    avatar_28: &str,
) {
    let uid = ctx.current_user_id();
    if uid == 0 {
        return;
    }
    let can_read = ctx.theme_can("read", &[]).unwrap_or(false);
    let profile_url = can_read.then(|| admin_url_str(ctx, "profile.php"));
    let display_name = crate::admin_bar::user(ctx)
        .ok()
        .and_then(|row| {
            wprs_query::wp_query::post_field(&row, "display_name")
                .map(|b| String::from_utf8_lossy(b).into_owned())
        })
        .unwrap_or_default();
    let howdy = format!(
        "Howdy, <span class=\"display-name\">{}</span>",
        esc_html(ctx, &display_name)
    );
    let mut meta = BTreeMap::new();
    meta.insert(
        "class".into(),
        if avatar_28.is_empty() {
            String::new()
        } else {
            "with-avatar".into()
        },
    );
    meta.insert("menu_title".into(), strip_all_tags(&howdy));
    meta.insert(
        "tabindex".into(),
        if profile_url.is_some() {
            String::new()
        } else {
            "0".into()
        },
    );

    bar.add_node(AdminBarNodeArgs {
        id: Some("my-account".into()),
        parent: Some("top-secondary".into()),
        title: Some(format!("{howdy}{avatar_28}")),
        href: profile_url,
        meta,
        ..Default::default()
    });
}

/// `wp_admin_bar_my_account_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_my_account_menu<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    avatar_64: &str,
    logout_url: &str,
) {
    let uid = ctx.current_user_id();
    if uid == 0 {
        return;
    }
    let can_read = ctx.theme_can("read", &[]).unwrap_or(false);
    let profile_url = can_read.then(|| admin_url_str(ctx, "profile.php"));
    let (display_name, user_login) = crate::admin_bar::user(ctx)
        .ok()
        .map(|row| {
            let dn = wprs_query::wp_query::post_field(&row, "display_name")
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            let ul = wprs_query::wp_query::post_field(&row, "user_login")
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            (dn, ul)
        })
        .unwrap_or_default();

    bar.add_group(AdminBarNodeArgs {
        parent: Some("my-account".into()),
        id: Some("user-actions".into()),
        ..Default::default()
    });

    let mut user_info = format!(
        "{avatar_64}<span class='display-name'>{}</span>",
        esc_html(ctx, &display_name)
    );
    if display_name != user_login {
        user_info.push_str(&format!(
            "<span class='username'>{}</span>",
            esc_html(ctx, &user_login)
        ));
    }
    if profile_url.is_some() {
        user_info.push_str("<span class='display-name edit-profile'>Edit Profile</span>");
    }

    bar.add_node(AdminBarNodeArgs {
        parent: Some("user-actions".into()),
        id: Some("user-info".into()),
        title: Some(user_info),
        href: profile_url,
        ..Default::default()
    });
    bar.add_node(AdminBarNodeArgs {
        parent: Some("user-actions".into()),
        id: Some("logout".into()),
        title: Some("Log Out".into()),
        href: Some(logout_url.to_string()),
        ..Default::default()
    });
}

/// `wp_admin_bar_site_menu( $wp_admin_bar )`.
/// Fires filter `wp_admin_bar_show_site_icons`.
pub fn wp_admin_bar_site_menu<C: ThemeContext>(ctx: &mut C, bar: &mut WpAdminBar, is_admin: bool) {
    if ctx.current_user_id() == 0 {
        return;
    }
    let mut blogname = option_str(ctx, "blogname");
    if blogname.is_empty() || blogname == "0" {
        let home = home_url_str(ctx, "");
        let rest = home
            .strip_prefix("https://")
            .or_else(|| home.strip_prefix("http://"))
            .unwrap_or(&home);
        blogname = rest.strip_prefix("www.").unwrap_or(rest).to_string();
    }
    let mut title = html_excerpt(&blogname, 40, "&hellip;");
    let mut meta = BTreeMap::new();
    meta.insert("menu_title".into(), title.clone());

    let show_site_icons =
        apply_filters(ctx, "wp_admin_bar_show_site_icons", Value::Bool(true), &[]);
    if show_site_icons == Value::Bool(true)
        && crate::page::site_icon_url(ctx, 512)
            .ok()
            .is_some_and(|u| !u.is_empty())
    {
        let u32 = crate::page::site_icon_url(ctx, 32).unwrap_or_default();
        let u64 = crate::page::site_icon_url(ctx, 64).unwrap_or_default();
        let s32 = esc_url(ctx, &String::from_utf8_lossy(&u32));
        let srcset = if !u64.is_empty() && u32 != u64 {
            format!(
                " srcset=\"{} 2x\"",
                esc_url(ctx, &String::from_utf8_lossy(&u64))
            )
        } else {
            String::new()
        };
        title = format!(
            "<img class=\"site-icon\" src=\"{s32}\"{srcset} alt=\"\" width=\"20\" height=\"20\" />{title}"
        );
        meta.insert("class".into(), "has-site-icon".into());
    }

    let can_read = ctx.theme_can("read", &[]).unwrap_or(false);
    let href = if is_admin || !can_read {
        home_url_str(ctx, "/")
    } else {
        admin_url_str(ctx, "")
    };

    bar.add_node(AdminBarNodeArgs {
        id: Some("site-name".into()),
        title: Some(title),
        href: Some(href),
        meta,
        ..Default::default()
    });

    if is_admin {
        bar.add_node(AdminBarNodeArgs {
            parent: Some("site-name".into()),
            id: Some("view-site".into()),
            title: Some("Visit Site".into()),
            href: Some(home_url_str(ctx, "/")),
            ..Default::default()
        });
    } else if can_read {
        bar.add_node(AdminBarNodeArgs {
            parent: Some("site-name".into()),
            id: Some("dashboard".into()),
            title: Some("Dashboard".into()),
            href: Some(admin_url_str(ctx, "")),
            ..Default::default()
        });
        wp_admin_bar_appearance_menu(ctx, bar, false, false, false, false);
        if ctx.theme_can("activate_plugins", &[]).unwrap_or(false) {
            bar.add_node(AdminBarNodeArgs {
                parent: Some("site-name".into()),
                id: Some("plugins".into()),
                title: Some("Plugins".into()),
                href: Some(admin_url_str(ctx, "plugins.php")),
                ..Default::default()
            });
        }
    }
}

/// `wp_admin_bar_edit_site_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_edit_site_menu<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    is_block_theme: bool,
    is_admin: bool,
    template_id: Option<&str>,
) {
    if !is_block_theme || is_admin || !ctx.theme_can("edit_theme_options", &[]).unwrap_or(false) {
        return;
    }
    let base = admin_url_str(ctx, "site-editor.php");
    let mut pairs: Vec<(&str, &str)> = vec![("postType", "wp_template")];
    if let Some(tid) = template_id.filter(|s| !s.is_empty()) {
        pairs.push(("postId", tid));
    }
    pairs.push(("canvas", "edit"));
    bar.add_node(AdminBarNodeArgs {
        id: Some("site-editor".into()),
        title: Some("Edit Site".into()),
        href: Some(add_query_arg_pairs(&base, &pairs)),
        ..Default::default()
    });
}

/// `wp_admin_bar_customize_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_customize_menu<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    is_block_theme: bool,
    is_admin: bool,
    current_url: &str,
) {
    if is_block_theme && !ctx.hooks().has("customize_register", None, None).to_bool() {
        return;
    }
    if is_admin || !ctx.theme_can("customize", &[]).unwrap_or(false) {
        return;
    }
    let cust_base = admin_url_str(ctx, "customize.php");
    let enc = urlencode_str(current_url);
    let customize_url = add_query_arg_pairs(&cust_base, &[("url", &enc)]);
    let mut meta = BTreeMap::new();
    meta.insert("class".into(), "hide-if-no-customize".into());
    bar.add_node(AdminBarNodeArgs {
        id: Some("customize".into()),
        title: Some("Customize".into()),
        href: Some(customize_url),
        meta,
        ..Default::default()
    });
}

/// `wp_admin_bar_my_sites_menu( $wp_admin_bar )` (no-op on single-site).
pub fn wp_admin_bar_my_sites_menu<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    is_multisite: bool,
) {
    if ctx.current_user_id() == 0 || !is_multisite {
        return;
    }
    let can_net = ctx.theme_can("manage_network", &[]).unwrap_or(false);
    if bar.user.blog_ids.is_empty() && !can_net {
        return;
    }
    bar.add_node(AdminBarNodeArgs {
        id: Some("my-sites".into()),
        title: Some("My Sites".into()),
        href: Some(admin_url_str(ctx, "my-sites.php")),
        ..Default::default()
    });
}

/// `wp_admin_bar_shortlink_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_shortlink_menu<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    shortlink: &str,
) {
    if shortlink.is_empty() {
        return;
    }
    let html = format!(
        "<input class=\"shortlink-input\" type=\"text\" readonly=\"readonly\" value=\"{}\" aria-label=\"Shortlink\" />",
        esc_attr(ctx, shortlink)
    );
    let mut meta = BTreeMap::new();
    meta.insert("html".into(), html);
    bar.add_node(AdminBarNodeArgs {
        id: Some("get-shortlink".into()),
        title: Some("Shortlink".into()),
        href: Some(shortlink.to_string()),
        meta,
        ..Default::default()
    });
}

/// Target descriptor for `wp_admin_bar_edit_menu()`.
#[derive(Clone, Debug)]
pub enum EditMenuTarget {
    None,
    FrontPost {
        id: u64,
        edit_label: String,
        edit_url: String,
    },
    FrontTerm {
        term_id: u64,
        edit_label: String,
        edit_url: String,
    },
    FrontUser {
        user_id: u64,
        edit_url: String,
    },
    AdminPostView {
        view_label: String,
        permalink: String,
    },
    AdminPostDraft {
        id: u64,
        view_label: String,
        preview_url: String,
    },
}

/// `wp_admin_bar_edit_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_edit_menu<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    target: &EditMenuTarget,
) {
    match target {
        EditMenuTarget::None => {}
        EditMenuTarget::FrontPost {
            id,
            edit_label,
            edit_url,
        } => {
            if !edit_url.is_empty()
                && ctx
                    .theme_can("edit_post", &[Value::Int(*id as i64)])
                    .unwrap_or(false)
            {
                bar.add_node(AdminBarNodeArgs {
                    id: Some("edit".into()),
                    title: Some(edit_label.clone()),
                    href: Some(edit_url.clone()),
                    ..Default::default()
                });
            }
        }
        EditMenuTarget::FrontTerm {
            term_id,
            edit_label,
            edit_url,
        } => {
            if !edit_url.is_empty()
                && ctx
                    .theme_can("edit_term", &[Value::Int(*term_id as i64)])
                    .unwrap_or(false)
            {
                bar.add_node(AdminBarNodeArgs {
                    id: Some("edit".into()),
                    title: Some(edit_label.clone()),
                    href: Some(edit_url.clone()),
                    ..Default::default()
                });
            }
        }
        EditMenuTarget::FrontUser { user_id, edit_url } => {
            if !edit_url.is_empty()
                && ctx
                    .theme_can("edit_user", &[Value::Int(*user_id as i64)])
                    .unwrap_or(false)
            {
                bar.add_node(AdminBarNodeArgs {
                    id: Some("edit".into()),
                    title: Some("Edit User".into()),
                    href: Some(edit_url.clone()),
                    ..Default::default()
                });
            }
        }
        EditMenuTarget::AdminPostView {
            view_label,
            permalink,
        } => {
            bar.add_node(AdminBarNodeArgs {
                id: Some("view".into()),
                title: Some(view_label.clone()),
                href: Some(permalink.clone()),
                ..Default::default()
            });
        }
        EditMenuTarget::AdminPostDraft {
            id,
            view_label,
            preview_url,
        } => {
            let mut meta = BTreeMap::new();
            meta.insert("target".into(), format!("wp-preview-{id}"));
            bar.add_node(AdminBarNodeArgs {
                id: Some("preview".into()),
                title: Some(view_label.clone()),
                href: Some(esc_url(ctx, preview_url)),
                meta,
                ..Default::default()
            });
        }
    }
}

/// `wp_admin_bar_command_palette_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_command_palette_menu(
    bar: &mut WpAdminBar,
    is_admin: bool,
    script_enqueued: bool,
    user_agent: &str,
) {
    if !is_admin || !script_enqueued {
        return;
    }
    let ua_low = user_agent.to_ascii_lowercase();
    let is_apple_os = ua_low.contains("macintosh")
        || ua_low.contains("mac os x")
        || ua_low.contains("mac_powerpc");
    let shortcut_label = if is_apple_os { "⌘K" } else { "Ctrl+K" };
    let title = format!(
        "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"ab-label\"><kbd>{shortcut_label}</kbd><span class=\"screen-reader-text\"> Open command palette</span></span>"
    );
    let func_body = "\t\t( applePattern, appleOSLabel ) => {\n\t\t\tif ( ! ( new RegExp( applePattern, 'i' ) ).test( navigator.userAgent ) ) {\n\t\t\t\treturn;\n\t\t\t}\n\t\t\tconst kbd = document.querySelector( '#wp-admin-bar-command-palette .ab-label kbd' );\n\t\t\tif ( kbd ) {\n\t\t\t\tkbd.textContent = appleOSLabel;\n\t\t\t}\n\t\t}";
    let script = format!(
        "( {func_body} )( \"Macintosh|Mac OS X|Mac_PowerPC\", \"\\u2318K\" );\n//# sourceURL={}",
        rawurlencode_str("wp_admin_bar_command_palette_menu")
    );
    let inline_tag = format!("<script>\n{script}\n</script>\n");

    let mut meta = BTreeMap::new();
    meta.insert("class".into(), "hide-if-no-js".into());
    meta.insert(
        "onclick".into(),
        "wp.data.dispatch( \"core/commands\" ).open(); return false;".into(),
    );
    meta.insert("html".into(), inline_tag);
    bar.add_node(AdminBarNodeArgs {
        id: Some("command-palette".into()),
        title: Some(title),
        href: Some("#".into()),
        meta,
        ..Default::default()
    });
}

/// `wp_admin_bar_new_content_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_new_content_menu<C: ThemeContext>(ctx: &mut C, bar: &mut WpAdminBar) {
    let mut actions: Vec<(&str, &str, &str)> = Vec::new();
    if ctx.theme_can("edit_posts", &[]).unwrap_or(false) {
        actions.push(("post-new.php", "Post", "new-post"));
    }
    if ctx.theme_can("upload_files", &[]).unwrap_or(false) {
        actions.push(("media-new.php", "Media", "new-media"));
    }
    if ctx.theme_can("manage_links", &[]).unwrap_or(false) {
        actions.push(("link-add.php", "Link", "new-link"));
    }
    if ctx.theme_can("edit_pages", &[]).unwrap_or(false) {
        actions.push(("post-new.php?post_type=page", "Page", "new-page"));
    }
    if ctx.theme_can("create_users", &[]).unwrap_or(false) {
        actions.push(("user-new.php", "User", "new-user"));
    }
    if actions.is_empty() {
        return;
    }

    let mut meta = BTreeMap::new();
    meta.insert("menu_title".into(), "New".into());
    bar.add_node(AdminBarNodeArgs {
        id: Some("new-content".into()),
        title: Some(
            "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"ab-label\">New</span>".into(),
        ),
        href: Some(admin_url_str(ctx, actions[0].0)),
        meta,
        ..Default::default()
    });
    for (link, label, id) in actions {
        bar.add_node(AdminBarNodeArgs {
            parent: Some("new-content".into()),
            id: Some(id.into()),
            title: Some(label.into()),
            href: Some(admin_url_str(ctx, link)),
            ..Default::default()
        });
    }
}

/// `wp_admin_bar_comments_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_comments_menu<C: ThemeContext>(ctx: &mut C, bar: &mut WpAdminBar) {
    if !ctx.theme_can("edit_posts", &[]).unwrap_or(false) {
        return;
    }
    let p = ctx.table_prefix();
    let awaiting_mod: u64 = ctx
        .query_column(&format!(
            "SELECT COUNT(*) FROM {p}comments WHERE comment_approved = '0' AND comment_type != 'note'"
        ))
        .ok()
        .and_then(|rows| rows.first().cloned())
        .and_then(|b| std::str::from_utf8(&b).ok()?.trim().parse().ok())
        .unwrap_or(0);
    let formatted = number_format_i18n(awaiting_mod);
    let awaiting_text = if awaiting_mod == 1 {
        format!("{formatted} Comment in moderation")
    } else {
        format!("{formatted} Comments in moderation")
    };
    let title = format!(
        "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"ab-label awaiting-mod pending-count count-{awaiting_mod}\" aria-hidden=\"true\">{formatted}</span><span class=\"screen-reader-text comments-in-moderation-text\">{awaiting_text}</span>"
    );
    bar.add_node(AdminBarNodeArgs {
        id: Some("comments".into()),
        title: Some(title),
        href: Some(admin_url_str(ctx, "edit-comments.php")),
        ..Default::default()
    });
}

/// `wp_admin_bar_appearance_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_appearance_menu<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    supports_widgets: bool,
    supports_menus: bool,
    supports_custom_bg: bool,
    supports_custom_header: bool,
) {
    bar.add_group(AdminBarNodeArgs {
        parent: Some("site-name".into()),
        id: Some("appearance".into()),
        ..Default::default()
    });
    if ctx.theme_can("switch_themes", &[]).unwrap_or(false) {
        bar.add_node(AdminBarNodeArgs {
            parent: Some("appearance".into()),
            id: Some("themes".into()),
            title: Some("Themes".into()),
            href: Some(admin_url_str(ctx, "themes.php")),
            ..Default::default()
        });
    }
    if !ctx.theme_can("edit_theme_options", &[]).unwrap_or(false) {
        return;
    }
    if supports_widgets {
        bar.add_node(AdminBarNodeArgs {
            parent: Some("appearance".into()),
            id: Some("widgets".into()),
            title: Some("Widgets".into()),
            href: Some(admin_url_str(ctx, "widgets.php")),
            ..Default::default()
        });
    }
    if supports_menus || supports_widgets {
        bar.add_node(AdminBarNodeArgs {
            parent: Some("appearance".into()),
            id: Some("menus".into()),
            title: Some("Menus".into()),
            href: Some(admin_url_str(ctx, "nav-menus.php")),
            ..Default::default()
        });
    }
    if supports_custom_bg {
        let mut meta = BTreeMap::new();
        meta.insert("class".into(), "hide-if-customize".into());
        bar.add_node(AdminBarNodeArgs {
            parent: Some("appearance".into()),
            id: Some("background".into()),
            title: Some("Background".into()),
            href: Some(admin_url_str(ctx, "themes.php?page=custom-background")),
            meta,
            ..Default::default()
        });
    }
    if supports_custom_header {
        let mut meta = BTreeMap::new();
        meta.insert("class".into(), "hide-if-customize".into());
        bar.add_node(AdminBarNodeArgs {
            parent: Some("appearance".into()),
            id: Some("header".into()),
            title: Some("Header".into()),
            href: Some(admin_url_str(ctx, "themes.php?page=custom-header")),
            meta,
            ..Default::default()
        });
    }
}

/// `wp_admin_bar_updates_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_updates_menu<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    total_updates: u64,
) {
    if total_updates == 0 {
        return;
    }
    let formatted = number_format_i18n(total_updates);
    let updates_text = if total_updates == 1 {
        format!("{formatted} update available")
    } else {
        format!("{formatted} updates available")
    };
    let title = format!(
        "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"ab-label\" aria-hidden=\"true\">{formatted}</span><span class=\"screen-reader-text updates-available-text\">{updates_text}</span>"
    );
    bar.add_node(AdminBarNodeArgs {
        id: Some("updates".into()),
        title: Some(title),
        href: Some(admin_url_str(ctx, "update-core.php")),
        ..Default::default()
    });
}

/// `wp_admin_bar_search_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_search_menu<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    is_admin: bool,
) {
    if is_admin {
        return;
    }
    let home_u = home_url_str(ctx, "/");
    let action_url = esc_url(ctx, &home_u);
    let form = format!(
        "<form action=\"{action_url}\" method=\"get\" id=\"adminbarsearch\"><input class=\"adminbar-input\" name=\"s\" id=\"adminbar-search\" type=\"text\" value=\"\" maxlength=\"150\" /><label for=\"adminbar-search\" class=\"screen-reader-text\">Search</label><input type=\"submit\" class=\"adminbar-button\" value=\"Search\" /></form>"
    );
    let mut meta = BTreeMap::new();
    meta.insert("class".into(), "admin-bar-search".into());
    meta.insert("tabindex".into(), "-1".into());
    bar.add_node(AdminBarNodeArgs {
        parent: Some("top-secondary".into()),
        id: Some("search".into()),
        title: Some(form),
        meta,
        ..Default::default()
    });
}

/// `wp_admin_bar_recovery_mode_menu( $wp_admin_bar )`.
pub fn wp_admin_bar_recovery_mode_menu<C: ThemeContext>(
    ctx: &mut C,
    bar: &mut WpAdminBar,
    in_recovery_mode: bool,
) {
    if !in_recovery_mode {
        return;
    }
    let base = option_str(ctx, "siteurl");
    let login = format!("{}/wp-login.php", base.trim_end_matches('/'));
    let nonce = ctx
        .theme_nonce(b"exit_recovery_mode")
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let url = format!("{login}?action=exit_recovery_mode&amp;_wpnonce={nonce}");
    bar.add_node(AdminBarNodeArgs {
        parent: Some("top-secondary".into()),
        id: Some("recovery-mode".into()),
        title: Some("Exit Recovery Mode".into()),
        href: Some(url),
        ..Default::default()
    });
}

/// `wp_admin_bar_add_secondary_groups( $wp_admin_bar )`.
pub fn wp_admin_bar_add_secondary_groups(bar: &mut WpAdminBar) {
    let mut m1 = BTreeMap::new();
    m1.insert("class".into(), "ab-top-secondary".into());
    bar.add_group(AdminBarNodeArgs {
        id: Some("top-secondary".into()),
        meta: m1,
        ..Default::default()
    });

    let mut m2 = BTreeMap::new();
    m2.insert("class".into(), "ab-sub-secondary".into());
    bar.add_group(AdminBarNodeArgs {
        parent: Some("wp-logo".into()),
        id: Some("wp-logo-external".into()),
        meta: m2,
        ..Default::default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_wraps_item_in_item_and_group_in_group() {
        let mut bar = WpAdminBar::new();
        bar.add_node(AdminBarNodeArgs {
            id: Some("top-a".into()),
            title: Some("Top A".into()),
            ..Default::default()
        });
        bar.add_node(AdminBarNodeArgs {
            id: Some("sub-a".into()),
            parent: Some("top-a".into()),
            title: Some("Sub A".into()),
            ..Default::default()
        });
        bar.add_group(AdminBarNodeArgs {
            id: Some("grp-1".into()),
            parent: Some("top-a".into()),
            ..Default::default()
        });
        bar.add_group(AdminBarNodeArgs {
            id: Some("grp-nested".into()),
            parent: Some("grp-1".into()),
            ..Default::default()
        });
        let root = bar._bind().expect("root");
        assert!(bar._get_node("top-a").is_none()); // bound hides raw nodes
        assert_eq!(root.children[0].id, "root-default");
        let top_a = &root.children[0].children[0];
        assert_eq!(top_a.id, "top-a");
        assert_eq!(top_a.children.len(), 2);
        assert_eq!(top_a.children[0].id, "top-a-default");
        assert_eq!(top_a.children[1].id, "grp-1-container");
        assert_eq!(
            top_a.children[1].node_type,
            Some(AdminBarNodeType::Container)
        );
    }
}
