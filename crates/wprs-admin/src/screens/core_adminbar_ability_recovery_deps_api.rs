//! Port of 4 core classes (82 class/method symbols):
//! - `WP_Admin_Bar` (`wp-includes/class-wp-admin-bar.php`: 1 class + 20 methods)
//! - `WP_Ability` (`wp-includes/abilities-api/class-wp-ability.php`: 1 class + 19 methods)
//! - `WP_Recovery_Mode` (`wp-includes/class-wp-recovery-mode.php`: 1 class + 16 methods)
//! - `WP_Plugin_Dependencies` (`wp-includes/class-wp-plugin-dependencies.php`: 24 methods)

use std::collections::{BTreeMap, BTreeSet};

use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_php::Value;

// ============================================================================
// WP_Admin_Bar (wp-includes/class-wp-admin-bar.php: 1 class + 20 methods)
// ============================================================================

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct WpAdminBarNode {
    pub id: String,
    pub title: String,
    pub parent: String,
    pub href: String,
    pub group: bool,
    /// Optional namespaced SVG icon name (e.g. `"core-admin/home"`), added in WP 7.2.
    pub icon: Option<String>,
    pub meta: BTreeMap<String, String>,
    pub children: Vec<WpAdminBarNode>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct WpAdminBar {
    nodes: BTreeMap<String, WpAdminBarNode>,
    bound: bool,
    pub initialized: bool,
    pub menus_added: bool,
}

impl WpAdminBar {
    pub fn initialize(&mut self, ctx: &mut impl HookContext) {
        self.initialized = true;
        do_action(ctx, "admin_bar_init", &[]);
    }

    pub fn add_menu(&mut self, node: WpAdminBarNode) {
        self.add_node(node);
    }

    pub fn remove_menu(&mut self, id: &str) {
        self.remove_node(id);
    }

    pub fn add_node(&mut self, mut node: WpAdminBarNode) {
        if node.id.is_empty() {
            return;
        }
        if node.parent == "my-account-with-avatar" {
            node.parent = "my-account".to_string();
        } else if node.parent == "my-blogs" {
            node.parent = "my-sites".to_string();
        }
        if let Some(existing) = self.get_node(&node.id) {
            if node.title.is_empty() {
                node.title = existing.title;
            }
            if node.parent.is_empty() {
                node.parent = existing.parent;
            }
            if node.href.is_empty() {
                node.href = existing.href;
            }
        }
        self._set_node(node);
    }

    pub fn _set_node(&mut self, node: WpAdminBarNode) {
        self.nodes.insert(node.id.clone(), node);
    }

    pub fn get_node(&self, id: &str) -> Option<WpAdminBarNode> {
        self._get_node(id).cloned()
    }

    pub fn _get_node(&self, id: &str) -> Option<&WpAdminBarNode> {
        if self.bound {
            return None;
        }
        let key = if id.is_empty() { "root" } else { id };
        self.nodes.get(key)
    }

    pub fn get_nodes(&self) -> Option<BTreeMap<String, WpAdminBarNode>> {
        self._get_nodes().cloned()
    }

    pub fn _get_nodes(&self) -> Option<&BTreeMap<String, WpAdminBarNode>> {
        if self.bound {
            return None;
        }
        Some(&self.nodes)
    }

    pub fn add_group(&mut self, mut node: WpAdminBarNode) {
        node.group = true;
        self.add_node(node);
    }

    pub fn remove_node(&mut self, id: &str) {
        self._unset_node(id);
    }

    pub fn _unset_node(&mut self, id: &str) {
        self.nodes.remove(id);
    }

    pub fn render(&mut self, ctx: &mut impl HookContext) -> String {
        let root = self._bind();
        self._render(ctx, &root)
    }

    pub fn _bind(&mut self) -> WpAdminBarNode {
        self.bound = true;
        let mut root = WpAdminBarNode {
            id: "root".to_string(),
            group: true,
            ..Default::default()
        };
        for node in self.nodes.values() {
            if node.parent.is_empty() || node.parent == "root" {
                root.children.push(node.clone());
            }
        }
        root
    }

    pub fn _render(&self, ctx: &mut impl HookContext, root: &WpAdminBarNode) -> String {
        do_action(ctx, "wp_before_admin_bar_render", &[]);
        let mut out = String::from("<div id=\"wpadminbar\" class=\"nojq nojs\">");
        out.push_str(&self._render_group(root));
        out.push_str("</div>");
        do_action(ctx, "wp_after_admin_bar_render", &[]);
        out
    }

    pub fn _render_container(&self, node: &WpAdminBarNode) -> String {
        format!(
            "<div id=\"wp-admin-bar-{}-default\" class=\"ab-sub-wrapper\">{}</div>",
            node.id,
            self._render_group(node)
        )
    }

    pub fn _render_group(&self, node: &WpAdminBarNode) -> String {
        let mut out = format!("<ul id=\"wp-admin-bar-{}\" class=\"ab-top-menu\">", node.id);
        for child in &node.children {
            out.push_str(&self._render_item(child));
        }
        out.push_str("</ul>");
        out
    }

    pub fn _render_item(&self, node: &WpAdminBarNode) -> String {
        let icon_html = node
            .icon
            .as_deref()
            .filter(|name| wprs_admin::icons::wp_is_valid_icon_name(name))
            .map(wprs_admin::icons::wp_admin_bar_icon)
            .unwrap_or_default();
        format!(
            "<li id=\"wp-admin-bar-{}\"><a class=\"ab-item\" href=\"{}\">{icon_html}{}</a></li>",
            node.id, node.href, node.title
        )
    }

    pub fn recursive_render(&self, id: &str, node: &WpAdminBarNode) -> String {
        let mut out = format!("<li id=\"wp-admin-bar-{id}\">{}", node.title);
        for c in &node.children {
            out.push_str(&self.recursive_render(&c.id, c));
        }
        out.push_str("</li>");
        out
    }

    pub fn add_menus(&mut self, ctx: &mut impl HookContext) {
        self.menus_added = true;
        do_action(ctx, "add_admin_bar_menus", &[]);
    }
}

// ============================================================================
// WP_Ability (wp-includes/abilities-api/class-wp-ability.php: 1 class + 19 methods)
// ============================================================================

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct WpAbility {
    name: String,
    label: String,
    description: String,
    category: String,
    input_schema: BTreeMap<String, String>,
    output_schema: BTreeMap<String, String>,
    meta: BTreeMap<String, Value>,
    allow_execute: bool,
}

impl WpAbility {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: &str,
        label: &str,
        description: &str,
        category: &str,
        input_schema: BTreeMap<String, String>,
        output_schema: BTreeMap<String, String>,
        meta: BTreeMap<String, Value>,
        allow_execute: bool,
    ) -> Result<Self, &'static str> {
        let mut ab = Self {
            name: name.to_string(),
            label: String::new(),
            description: String::new(),
            category: String::new(),
            input_schema,
            output_schema,
            meta,
            allow_execute,
        };
        ab.prepare_properties(label, description, category)?;
        Ok(ab)
    }

    pub fn prepare_properties(
        &mut self,
        label: &str,
        description: &str,
        category: &str,
    ) -> Result<(), &'static str> {
        if label.is_empty() {
            return Err("ability_invalid_label");
        }
        if description.is_empty() {
            return Err("ability_invalid_description");
        }
        if category.is_empty() {
            return Err("ability_invalid_category");
        }
        self.label = label.to_string();
        self.description = description.to_string();
        self.category = category.to_string();
        self.meta
            .entry("show_in_rest".to_string())
            .or_insert(Value::Bool(false));
        Ok(())
    }

    pub fn get_name(&self) -> &str {
        &self.name
    }

    pub fn get_label(&self) -> &str {
        &self.label
    }

    pub fn get_description(&self) -> &str {
        &self.description
    }

    pub fn get_category(&self) -> &str {
        &self.category
    }

    pub fn get_input_schema(&self) -> &BTreeMap<String, String> {
        &self.input_schema
    }

    pub fn get_output_schema(&self) -> &BTreeMap<String, String> {
        &self.output_schema
    }

    pub fn get_meta(&self) -> &BTreeMap<String, Value> {
        &self.meta
    }

    pub fn get_meta_item(&self, key: &str, default: Value) -> Value {
        self.meta.get(key).cloned().unwrap_or(default)
    }

    pub fn normalize_input(&self, input: Option<Value>) -> Value {
        match input {
            Some(v) => v,
            None => Value::Null,
        }
    }

    pub fn validate_input(&self, input: &Value) -> Result<(), &'static str> {
        if let Some(expected_type) = self.input_schema.get("type") {
            let ok = match expected_type.as_str() {
                "string" => matches!(input, Value::String(_)),
                "integer" => matches!(input, Value::Int(_)),
                "boolean" => matches!(input, Value::Bool(_)),
                _ => true,
            };
            if !ok {
                return Err("ability_invalid_input");
            }
        }
        Ok(())
    }

    pub fn check_permissions(&self, _input: &Value) -> bool {
        self.allow_execute
    }

    pub fn do_execute(&self, input: Value) -> Result<Value, &'static str> {
        self.invoke_callback(input)
    }

    pub fn invoke_callback(&self, input: Value) -> Result<Value, &'static str> {
        Ok(input)
    }

    pub fn validate_output(&self, output: &Value) -> Result<(), &'static str> {
        if let Some(expected_type) = self.output_schema.get("type") {
            let ok = match expected_type.as_str() {
                "string" => matches!(output, Value::String(_)),
                "integer" => matches!(output, Value::Int(_)),
                "boolean" => matches!(output, Value::Bool(_)),
                _ => true,
            };
            if !ok {
                return Err("ability_invalid_output");
            }
        }
        Ok(())
    }

    pub fn execute(
        &self,
        ctx: &mut impl HookContext,
        input: Option<Value>,
    ) -> Result<Value, &'static str> {
        let norm = self.normalize_input(input);
        self.validate_input(&norm)?;
        if !self.check_permissions(&norm) {
            return Err("ability_invalid_permissions");
        }
        do_action(ctx, "wp_before_execute_ability", &[]);
        let result = self.do_execute(norm)?;
        self.validate_output(&result)?;
        do_action(ctx, "wp_after_execute_ability", &[]);
        Ok(result)
    }

    pub fn __sleep(&self) -> Result<(), &'static str> {
        Err("WP_Ability cannot be serialized")
    }

    pub fn __wakeup(&self) -> Result<(), &'static str> {
        Err("WP_Ability cannot be unserialized")
    }
}

// ============================================================================
// WP_Recovery_Mode (wp-includes/class-wp-recovery-mode.php: 1 class + 16 methods)
// ============================================================================

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct WpRecoveryMode {
    is_initialized: bool,
    is_active: bool,
    session_id: String,
    stored_errors: BTreeMap<String, String>,
    keys_cleaned: bool,
    redirected: bool,
}

impl WpRecoveryMode {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(&mut self, session_id: Option<&str>) {
        self.is_initialized = true;
        if let Some(sid) = session_id {
            self.is_active = true;
            self.session_id = sid.to_string();
        }
    }

    pub fn is_active(&self) -> bool {
        self.is_active
    }

    pub fn get_session_id(&self) -> &str {
        &self.session_id
    }

    pub fn is_initialized(&self) -> bool {
        self.is_initialized
    }

    pub fn handle_error(
        &mut self,
        file: &str,
        plugin_dir: &str,
        theme_dir: &str,
        is_protected: bool,
    ) -> Result<bool, &'static str> {
        let Some((ext_type, slug)) = self.get_extension_for_error(file, plugin_dir, theme_dir)
        else {
            return Err("invalid_source");
        };
        if self.is_network_plugin(&ext_type, &slug, false, &[]) {
            return Err("invalid_source");
        }
        if !self.is_active() {
            if !is_protected {
                return Err("non_protected_endpoint");
            }
            return Ok(true);
        }
        if !self.store_error(&ext_type, &slug, file) {
            return Err("storage_error");
        }
        self.redirect_protected();
        Ok(true)
    }

    pub fn exit_recovery_mode(&mut self) -> bool {
        if !self.is_active() {
            return false;
        }
        self.is_active = false;
        self.session_id.clear();
        self.stored_errors.clear();
        true
    }

    pub fn handle_exit_recovery_mode(&mut self, valid_nonce: bool) -> Result<bool, &'static str> {
        if !valid_nonce {
            return Err("invalid_nonce");
        }
        Ok(self.exit_recovery_mode())
    }

    pub fn clean_expired_keys(&mut self, ctx: &mut impl HookContext) -> i64 {
        self.keys_cleaned = true;
        self.get_link_ttl(ctx)
    }

    pub fn handle_cookie(&mut self, valid_cookie_session: Option<&str>) -> bool {
        if let Some(sid) = valid_cookie_session {
            self.is_active = true;
            self.session_id = sid.to_string();
            true
        } else {
            false
        }
    }

    pub fn get_email_rate_limit(&self, ctx: &mut impl HookContext) -> i64 {
        let v = apply_filters(
            ctx,
            "recovery_mode_email_rate_limit",
            Value::Int(86400),
            &[],
        );
        match v {
            Value::Int(n) => n,
            _ => 86400,
        }
    }

    pub fn get_link_ttl(&self, ctx: &mut impl HookContext) -> i64 {
        let rate = self.get_email_rate_limit(ctx);
        let v = apply_filters(ctx, "recovery_mode_email_link_ttl", Value::Int(rate), &[]);
        match v {
            Value::Int(n) => n,
            _ => rate,
        }
    }

    pub fn get_extension_for_error(
        &self,
        file: &str,
        plugin_dir: &str,
        theme_dir: &str,
    ) -> Option<(String, String)> {
        if let Some(rest) = file.strip_prefix(plugin_dir) {
            let trimmed = rest.trim_start_matches('/');
            let slug = trimmed.split('/').next()?;
            if !slug.is_empty() {
                return Some(("plugin".to_string(), slug.to_string()));
            }
        }
        if let Some(rest) = file.strip_prefix(theme_dir) {
            let trimmed = rest.trim_start_matches('/');
            let slug = trimmed.split('/').next()?;
            if !slug.is_empty() {
                return Some(("theme".to_string(), slug.to_string()));
            }
        }
        None
    }

    pub fn is_network_plugin(
        &self,
        ext_type: &str,
        slug: &str,
        is_multisite: bool,
        network_plugins: &[&str],
    ) -> bool {
        if ext_type != "plugin" || !is_multisite {
            return false;
        }
        let prefix = format!("{slug}/");
        network_plugins.iter().any(|p| p.starts_with(&prefix))
    }

    pub fn store_error(&mut self, ext_type: &str, slug: &str, err: &str) -> bool {
        if ext_type != "plugin" && ext_type != "theme" {
            return false;
        }
        self.stored_errors
            .insert(format!("{ext_type}:{slug}"), err.to_string());
        true
    }

    pub fn redirect_protected(&mut self) {
        self.redirected = true;
    }
}

// ============================================================================
// WP_Plugin_Dependencies (wp-includes/class-wp-plugin-dependencies.php: 24 methods)
// ============================================================================

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct WpPluginDependencies {
    plugins: BTreeMap<String, (String, String)>, // filepath -> (Name, RequiresPlugins)
    active: BTreeSet<String>,
    dependencies: BTreeMap<String, Vec<String>>,
    dependency_slugs: BTreeSet<String>,
    dependent_slugs: BTreeMap<String, String>,
    plugin_dirnames: BTreeMap<String, String>,
    circular_pairs: Vec<(String, String)>,
    circular_slugs: BTreeSet<String>,
    api_data: BTreeMap<String, String>,
}

impl WpPluginDependencies {
    pub fn convert_to_slug(plugin_file: &str) -> String {
        if plugin_file == "hello.php" {
            return "hello-dolly".to_string();
        }
        if let Some((dir, _)) = plugin_file.split_once('/') {
            dir.to_string()
        } else {
            plugin_file.replace(".php", "")
        }
    }

    pub fn sanitize_dependency_slugs(slugs: &str) -> Vec<String> {
        let mut out = Vec::new();
        for raw in slugs.split(',') {
            let s = raw.trim().to_string();
            let valid = !s.is_empty()
                && s.split('-').all(|seg| {
                    !seg.is_empty()
                        && seg
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                });
            if valid && !out.contains(&s) {
                out.push(s);
            }
        }
        out.sort();
        out
    }

    pub fn get_plugins(&self) -> &BTreeMap<String, (String, String)> {
        &self.plugins
    }

    pub fn get_plugin_dirnames(&mut self) -> &BTreeMap<String, String> {
        if self.plugin_dirnames.is_empty() {
            for fp in self.plugins.keys() {
                let slug = Self::convert_to_slug(fp);
                self.plugin_dirnames.insert(slug, fp.clone());
            }
        }
        &self.plugin_dirnames
    }

    pub fn read_dependencies_from_plugin_headers(&mut self) {
        self.dependencies.clear();
        self.dependency_slugs.clear();
        self.dependent_slugs.clear();
        for (fp, (_, req)) in &self.plugins {
            if req.is_empty() {
                continue;
            }
            let slugs = Self::sanitize_dependency_slugs(req);
            if !slugs.is_empty() {
                for s in &slugs {
                    self.dependency_slugs.insert(s.clone());
                }
                self.dependencies.insert(fp.clone(), slugs);
                self.dependent_slugs
                    .insert(fp.clone(), Self::convert_to_slug(fp));
            }
        }
    }

    pub fn get_dependency_api_data(&mut self) -> &BTreeMap<String, String> {
        for slug in &self.dependency_slugs {
            self.api_data
                .entry(slug.clone())
                .or_insert_with(|| slug.clone());
        }
        &self.api_data
    }

    pub fn get_dependency_data(&self, slug: &str) -> Option<&String> {
        self.api_data.get(slug)
    }

    pub fn get_dependency_filepaths(&mut self) -> BTreeMap<String, Option<String>> {
        let dirnames = self.get_plugin_dirnames().clone();
        self.dependency_slugs
            .iter()
            .map(|s| (s.clone(), dirnames.get(s).cloned()))
            .collect()
    }

    pub fn get_dependency_filepath(&mut self, slug: &str) -> Option<String> {
        self.get_dependency_filepaths().get(slug).cloned().flatten()
    }

    pub fn get_dependent_filepath(&self, slug: &str) -> Option<String> {
        self.dependent_slugs
            .iter()
            .find(|(_, s)| s.as_str() == slug)
            .map(|(fp, _)| fp.clone())
    }

    pub fn has_dependents(&self, plugin_file: &str) -> bool {
        self.dependency_slugs
            .contains(&Self::convert_to_slug(plugin_file))
    }

    pub fn has_dependencies(&self, plugin_file: &str) -> bool {
        self.dependencies.contains_key(plugin_file)
    }

    pub fn has_active_dependents(&self, plugin_file: &str) -> bool {
        let slug = Self::convert_to_slug(plugin_file);
        self.dependencies
            .iter()
            .any(|(fp, deps)| deps.contains(&slug) && self.active.contains(fp))
    }

    pub fn has_unmet_dependencies(&mut self, plugin_file: &str) -> bool {
        let Some(deps) = self.dependencies.get(plugin_file).cloned() else {
            return false;
        };
        for dep in deps {
            match self.get_dependency_filepath(&dep) {
                Some(fp) if self.active.contains(&fp) => continue,
                _ => return true,
            }
        }
        false
    }

    pub fn get_dependencies(&self, plugin_file: &str) -> Vec<String> {
        self.dependencies
            .get(plugin_file)
            .cloned()
            .unwrap_or_default()
    }

    pub fn get_dependents(&self, slug: &str) -> Vec<String> {
        self.dependencies
            .iter()
            .filter(|(_, deps)| deps.iter().any(|d| d == slug))
            .map(|(fp, _)| fp.clone())
            .collect()
    }

    pub fn get_dependency_names(&self, plugin_file: &str) -> Vec<String> {
        self.get_dependencies(plugin_file)
            .into_iter()
            .map(|slug| self.api_data.get(&slug).cloned().unwrap_or(slug))
            .collect()
    }

    pub fn get_dependent_names(&self, plugin_file: &str) -> Vec<String> {
        let slug = Self::convert_to_slug(plugin_file);
        self.get_dependents(&slug)
            .into_iter()
            .map(|fp| {
                self.plugins
                    .get(&fp)
                    .map(|(name, _)| name.clone())
                    .unwrap_or(fp)
            })
            .collect()
    }

    pub fn check_for_circular_dependencies(&mut self, plugin_file: &str) -> Vec<(String, String)> {
        let slug = Self::convert_to_slug(plugin_file);
        let mut pairs = Vec::new();
        let deps = self.get_dependencies(plugin_file);
        for d in &deps {
            if d == &slug {
                self.circular_slugs.insert(slug.clone());
                pairs.push((slug.clone(), slug.clone()));
            } else if let Some(dep_fp) = self.get_dependent_filepath(d)
                && self.get_dependencies(&dep_fp).contains(&slug)
            {
                self.circular_slugs.insert(slug.clone());
                self.circular_slugs.insert(d.clone());
                pairs.push((slug.clone(), d.clone()));
            }
        }
        pairs
    }

    pub fn get_circular_dependencies(&mut self) -> Vec<(String, String)> {
        let fps: Vec<String> = self.dependencies.keys().cloned().collect();
        let mut all = Vec::new();
        for fp in fps {
            all.extend(self.check_for_circular_dependencies(&fp));
        }
        self.circular_pairs = all.clone();
        all
    }

    pub fn has_circular_dependency(&mut self, plugin_file: &str) -> bool {
        if self.circular_slugs.is_empty() {
            let _ = self.get_circular_dependencies();
        }
        self.circular_slugs
            .contains(&Self::convert_to_slug(plugin_file))
    }

    pub fn display_admin_notice_for_unmet_dependencies(&mut self) -> String {
        let fps: Vec<String> = self.dependencies.keys().cloned().collect();
        let any_unmet = fps.iter().any(|fp| self.has_unmet_dependencies(fp));
        if !any_unmet {
            return String::new();
        }
        "<div class=\"notice notice-warning\"><p>Some required plugins are missing or inactive.</p></div>".to_string()
    }

    pub fn display_admin_notice_for_circular_dependencies(&mut self) -> String {
        if self.get_circular_dependencies().is_empty() {
            return String::new();
        }
        "<div class=\"notice notice-warning\"><p>These plugins cannot be activated because their requirements are invalid.</p></div>".to_string()
    }

    pub fn check_plugin_dependencies_during_ajax(
        &mut self,
        slug: &str,
    ) -> Result<String, &'static str> {
        if slug.is_empty() {
            return Err("no_plugin_specified");
        }
        let dirnames = self.get_plugin_dirnames().clone();
        let Some(fp) = dirnames.get(slug) else {
            return Err("plugin_not_installed");
        };
        Ok(fp.clone())
    }

    pub fn insert_plugin(
        &mut self,
        filepath: &str,
        name: &str,
        requires_plugins: &str,
        active: bool,
    ) {
        self.plugins.insert(
            filepath.to_string(),
            (name.to_string(), requires_plugins.to_string()),
        );
        if active {
            self.active.insert(filepath.to_string());
        }
    }
}
