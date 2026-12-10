//! WP_Script_Modules (class-wp-script-modules.php, 7.2) over PHP values:
//! registration, queue, import map, preloads, head/footer printing,
//! fetchpriority inheritance and script module data. Echoed markup is
//! appended to [`WpScriptModules::out`]. The site locale is en_US, so
//! `load_script_module_textdomain()` finds no translations.
use crate::ScriptsContext;
use crate::deps::WpDeps;
use std::collections::HashMap;
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};

const PRIORITIES: [&str; 3] = ["low", "auto", "high"];

#[derive(Debug, Clone, PartialEq)]
pub struct ModuleDependency {
    pub id: String,
    /// "static" or "dynamic".
    pub import: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RegisteredModule {
    pub src: String,
    pub version: Value,
    pub dependencies: Vec<ModuleDependency>,
    pub in_footer: bool,
    pub fetchpriority: String,
    pub textdomain: Option<String>,
    pub translations_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModulesError(pub String);

impl std::fmt::Display for ModulesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Script module behavior is not implemented: {}", self.0)
    }
}

type Result<T> = std::result::Result<T, ModulesError>;

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[derive(Debug, Clone, Default)]
pub struct WpScriptModules {
    pub registered: Vec<(String, RegisteredModule)>,
    pub queue: Vec<String>,
    pub done: Vec<String>,
    pub a11y_available: bool,
    dependents_map: HashMap<String, Vec<String>>,
    /// Handles for scripts encountered which have missing script module dependencies (`@since 7.2.0`).
    scripts_with_missing_module_dependencies: Vec<String>,
    pub out: Vec<u8>,
}

impl WpScriptModules {
    pub fn new() -> Self {
        Self::default()
    }

    /// `WP_Script_Modules::add_hooks()`.
    /// Registers the script module printing hooks for front-end and admin,
    /// returning the list of `(hook_name, callback_tag, priority)` registrations.
    pub fn add_hooks<C: wprs_hooks::HookContext>(
        &self,
        ctx: &mut C,
        is_block_theme: bool,
    ) -> Vec<(&'static str, &'static str, i64)> {
        let position = if is_block_theme {
            "wp_head"
        } else {
            "wp_footer"
        };
        let mut regs: Vec<(&'static str, &'static str, i64)> = Vec::new();
        regs.push((position, "wp_script_modules::print_import_map", 10));
        if is_block_theme {
            regs.push((
                "wp_head",
                "wp_script_modules::print_head_enqueued_script_modules",
                10,
            ));
        }
        regs.push((
            "wp_footer",
            "wp_script_modules::print_enqueued_script_modules",
            10,
        ));
        regs.push((
            position,
            "wp_script_modules::print_script_module_preloads",
            10,
        ));
        regs.push((
            "admin_print_footer_scripts",
            "wp_script_modules::print_import_map",
            9,
        ));
        regs.push((
            "admin_print_footer_scripts",
            "wp_script_modules::print_enqueued_script_modules",
            10,
        ));
        regs.push((
            "admin_print_footer_scripts",
            "wp_script_modules::print_script_module_preloads",
            10,
        ));
        regs.push((
            "wp_footer",
            "wp_script_modules::print_script_module_translations",
            21,
        ));
        regs.push((
            "admin_print_footer_scripts",
            "wp_script_modules::print_script_module_translations",
            11,
        ));
        regs.push((
            "wp_footer",
            "wp_script_modules::print_script_module_data",
            10,
        ));
        regs.push((
            "admin_print_footer_scripts",
            "wp_script_modules::print_script_module_data",
            10,
        ));
        regs.push((
            "wp_footer",
            "wp_script_modules::print_a11y_script_module_html",
            20,
        ));
        regs.push((
            "admin_print_footer_scripts",
            "wp_script_modules::print_a11y_script_module_html",
            20,
        ));

        for &(hook, tag, prio) in &regs {
            ctx.hooks().add(
                hook,
                tag,
                prio,
                wprs_hooks::Callback {
                    function: std::sync::Arc::new(|_, _| Value::Null),
                    accepted_args: 0,
                },
            );
        }
        regs
    }

    fn get(&self, id: &str) -> Option<&RegisteredModule> {
        self.registered
            .iter()
            .find(|(k, _)| k == id)
            .map(|(_, m)| m)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut RegisteredModule> {
        self.registered
            .iter_mut()
            .find(|(k, _)| k == id)
            .map(|(_, m)| m)
    }

    fn is_registered(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    /// register( $id, $src, $deps, $version, $args )
    pub fn register(&mut self, id: &str, src: &str, deps: &Value, version: Value, args: &Value) {
        if id.is_empty() || self.is_registered(id) {
            return;
        }
        let mut dependencies = Vec::new();
        if let Value::Array(list) = deps {
            for (_, dependency) in list.iter() {
                match dependency {
                    Value::Array(entry) => {
                        let Some(Value::String(dep_id)) =
                            entry.get(&Key::from_bytes(b"id".to_vec()))
                        else {
                            continue;
                        };
                        let dynamic = entry.get(&Key::from_bytes(b"import".to_vec()))
                            == Some(&text("dynamic"));
                        dependencies.push(ModuleDependency {
                            id: lossy(dep_id),
                            import: if dynamic { "dynamic" } else { "static" },
                        });
                    }
                    Value::String(dep_id) => dependencies.push(ModuleDependency {
                        id: lossy(dep_id),
                        import: "static",
                    }),
                    _ => {}
                }
            }
        }
        let arg = |name: &str| match args {
            Value::Array(a) => a
                .get(&Key::from_bytes(name.as_bytes().to_vec()))
                .filter(|v| **v != Value::Null)
                .cloned(),
            _ => None,
        };
        let in_footer = arg("in_footer").is_some_and(|v| v.to_bool());
        let fetchpriority = match arg("fetchpriority") {
            Some(v) if is_valid_fetchpriority(&v) => lossy(&v.to_string_bytes()),
            _ => "auto".to_string(),
        };
        self.registered.push((
            id.to_string(),
            RegisteredModule {
                src: src.to_string(),
                version,
                dependencies,
                in_footer,
                fetchpriority,
                textdomain: None,
                translations_path: None,
            },
        ));
    }

    /// get_queue()
    pub fn get_queue(&self) -> Vec<String> {
        self.queue.clone()
    }

    /// set_fetchpriority( $id, $priority )
    pub fn set_fetchpriority(&mut self, id: &str, priority: &str) -> bool {
        let Some(module) = self.get_mut(id) else {
            return false;
        };
        let priority = if priority.is_empty() {
            "auto"
        } else {
            priority
        };
        if !PRIORITIES.contains(&priority) {
            return false;
        }
        module.fetchpriority = priority.to_string();
        true
    }

    /// set_in_footer( $id, $in_footer )
    pub fn set_in_footer(&mut self, id: &str, in_footer: bool) -> bool {
        let Some(module) = self.get_mut(id) else {
            return false;
        };
        module.in_footer = in_footer;
        true
    }

    /// enqueue( $id, $src, $deps, $version, $args )
    pub fn enqueue(&mut self, id: &str, src: &str, deps: &Value, version: Value, args: &Value) {
        if id.is_empty() {
            return;
        }
        if !self.queue.iter().any(|q| q == id) {
            self.queue.push(id.to_string());
        }
        if !self.is_registered(id) && !src.is_empty() && src != "0" {
            self.register(id, src, deps, version, args);
        }
    }

    /// dequeue( $id )
    pub fn dequeue(&mut self, id: &str) {
        self.queue.retain(|q| q != id);
    }

    /// deregister( $id )
    pub fn deregister(&mut self, id: &str) {
        self.dequeue(id);
        self.registered.retain(|(k, _)| k != id);
    }

    /// set_translations( $id, $domain, $path )
    pub fn set_translations(&mut self, id: &str, domain: &str, path: &str) -> bool {
        let Some(module) = self.get_mut(id) else {
            return false;
        };
        module.textdomain = Some(domain.to_string());
        module.translations_path = Some(path.to_string());
        true
    }

    /// get_registered( $id ) as the PHP array.
    pub fn get_registered(&self, id: &str) -> Option<PhpArray> {
        let module = self.get(id)?;
        let mut array = PhpArray::new();
        let k = |s: &str| Key::from_bytes(s.as_bytes().to_vec());
        array.insert(k("src"), text(&module.src));
        array.insert(k("version"), module.version.clone());
        let mut deps = PhpArray::new();
        for (i, d) in module.dependencies.iter().enumerate() {
            let mut entry = PhpArray::new();
            entry.insert(k("id"), text(&d.id));
            entry.insert(k("import"), text(d.import));
            deps.insert(Key::Int(i as i64), Value::Array(entry));
        }
        array.insert(k("dependencies"), Value::Array(deps));
        array.insert(k("in_footer"), Value::Bool(module.in_footer));
        array.insert(k("fetchpriority"), text(&module.fetchpriority));
        if let Some(domain) = &module.textdomain {
            array.insert(k("textdomain"), text(domain));
        }
        if let Some(path) = &module.translations_path {
            array.insert(k("translations_path"), text(path));
        }
        Some(array)
    }

    fn get_highest_fetchpriority(&self, ids: &[String]) -> &'static str {
        let mut highest = 0;
        for id in ids {
            if let Some(module) = self.get(id) {
                let index = PRIORITIES
                    .iter()
                    .position(|p| *p == module.fetchpriority)
                    .unwrap_or(0);
                highest = highest.max(index);
                if highest == 2 {
                    break;
                }
            }
        }
        PRIORITIES[highest]
    }

    fn get_dependencies(&self, ids: &[String], import_types: &[&str]) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        let mut queue: std::collections::VecDeque<String> = ids.iter().cloned().collect();
        while let Some(id) = queue.pop_front() {
            let Some(module) = self.get(&id) else {
                continue;
            };
            for dependency in &module.dependencies {
                if !all.contains(&dependency.id)
                    && import_types.contains(&dependency.import)
                    && self.is_registered(&dependency.id)
                {
                    all.push(dependency.id.clone());
                    queue.push_back(dependency.id.clone());
                }
            }
        }
        all
    }

    fn get_dependents(&mut self, id: &str) -> Vec<String> {
        if let Some(cached) = self.dependents_map.get(id) {
            return cached.clone();
        }
        let dependents: Vec<String> = self
            .registered
            .iter()
            .filter(|(_, m)| m.dependencies.iter().any(|d| d.id == id))
            .map(|(k, _)| k.clone())
            .collect();
        self.dependents_map
            .insert(id.to_string(), dependents.clone());
        dependents
    }

    fn get_recursive_dependents(&mut self, id: &str) -> Vec<String> {
        let mut dependents: Vec<String> = Vec::new();
        let mut queue: std::collections::VecDeque<String> = [id.to_string()].into();
        let mut processed: Vec<String> = Vec::new();
        while let Some(current) = queue.pop_front() {
            if !self.is_registered(&current) || processed.contains(&current) {
                continue;
            }
            processed.push(current.clone());
            for dependent in self.get_dependents(&current) {
                if !dependents.contains(&dependent) {
                    dependents.push(dependent.clone());
                    queue.push_back(dependent);
                }
            }
        }
        dependents
    }

    fn get_sorted_dependencies(&self, ids: &[String], import_types: &[&str]) -> Vec<String> {
        let mut sorted = Vec::new();
        for id in ids {
            self.sort_item_dependencies(id, import_types, &mut sorted);
        }
        let mut unique = Vec::new();
        for id in sorted {
            if !unique.contains(&id) {
                unique.push(id);
            }
        }
        unique
    }

    fn sort_item_dependencies(
        &self,
        id: &str,
        import_types: &[&str],
        sorted: &mut Vec<String>,
    ) -> bool {
        if sorted.iter().any(|s| s == id) {
            return true;
        }
        let Some(module) = self.get(id) else {
            return false;
        };
        let dependency_ids: Vec<String> = module
            .dependencies
            .iter()
            .filter(|d| import_types.contains(&d.import))
            .map(|d| d.id.clone())
            .collect();
        if dependency_ids.iter().any(|d| !self.is_registered(d)) {
            return false;
        }
        for dependency in &dependency_ids {
            if !self.sort_item_dependencies(dependency, import_types, sorted) {
                return false;
            }
        }
        sorted.push(id.to_string());
        true
    }

    /// `WP_Script_Modules::get_src( $id )`
    pub fn get_src<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        id: &str,
        wp_version: &str,
    ) -> Result<Vec<u8>> {
        let Some(module) = self.get(id) else {
            return Ok(Vec::new());
        };
        let mut src = module.src.as_bytes().to_vec();
        if !src.is_empty() {
            let version = match &module.version {
                Value::Bool(false) => Some(text(wp_version)),
                Value::Null => None,
                other => Some(other.clone()),
            };
            if let Some(version) = version {
                src = wprs_formatting::query_arg::add_query_arg(
                    ctx,
                    &[(b"ver".to_vec(), version)],
                    &src,
                )
                .map_err(|e| ModulesError(e.0.to_string()))?;
            }
        }
        let filtered = apply_filters(
            ctx,
            "script_module_loader_src",
            Value::String(src),
            &[text(id)],
        );
        Ok(match filtered {
            Value::String(s) => s,
            _ => Vec::new(),
        })
    }

    fn print_script_module<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        id: &str,
        wp_version: &str,
    ) -> Result<()> {
        if self.done.iter().any(|d| d == id) || !self.queue.iter().any(|q| q == id) {
            return Ok(());
        }
        self.done.push(id.to_string());
        let src = self.get_src(ctx, id, wp_version)?;
        if src.is_empty() {
            return Ok(());
        }
        let module_priority = self
            .get(id)
            .map(|m| m.fetchpriority.clone())
            .unwrap_or_default();
        let recursive = self.get_recursive_dependents(id);
        let queued_dependents: Vec<String> = self
            .queue
            .iter()
            .filter(|q| recursive.contains(q))
            .cloned()
            .collect();
        let mut ids = vec![id.to_string()];
        ids.extend(queued_dependents);
        let fetchpriority = self.get_highest_fetchpriority(&ids);
        let mut attrs: Vec<(String, Value)> = vec![
            ("type".into(), text("module")),
            ("src".into(), Value::String(src)),
            ("id".into(), text(&format!("{id}-js-module"))),
        ];
        if fetchpriority != "auto" {
            attrs.push(("fetchpriority".into(), text(fetchpriority)));
        }
        if fetchpriority != module_priority {
            attrs.push(("data-wp-fetchpriority".into(), text(&module_priority)));
        }
        let tag = crate::wp_get_script_tag(ctx, attrs).map_err(|e| ModulesError(e.to_string()))?;
        self.out.extend(tag);
        Ok(())
    }

    /// print_head_enqueued_script_modules()
    pub fn print_head_enqueued_script_modules<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        wp_version: &str,
    ) -> Result<()> {
        let all = ["static", "dynamic"];
        'ids: for id in self.get_sorted_dependencies(&self.queue.clone(), &all) {
            let Some(module) = self.get(&id) else {
                continue;
            };
            if module.in_footer {
                continue;
            }
            for dependency in self.get_dependencies(std::slice::from_ref(&id), &all) {
                if self.queue.contains(&dependency)
                    && self.get(&dependency).is_some_and(|m| m.in_footer)
                {
                    continue 'ids;
                }
            }
            self.print_script_module(ctx, &id, wp_version)?;
        }
        Ok(())
    }

    /// print_enqueued_script_modules()
    pub fn print_enqueued_script_modules<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        wp_version: &str,
    ) -> Result<()> {
        for id in self.get_sorted_dependencies(&self.queue.clone(), &["static", "dynamic"]) {
            self.print_script_module(ctx, &id, wp_version)?;
        }
        Ok(())
    }

    /// print_script_module_preloads()
    pub fn print_script_module_preloads<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        wp_version: &str,
    ) -> Result<()> {
        for id in self.get_sorted_dependencies(&self.queue.clone(), &["static"]) {
            if self.queue.contains(&id) {
                continue;
            }
            let src = self.get_src(ctx, &id, wp_version)?;
            if src.is_empty() {
                continue;
            }
            let recursive = self.get_recursive_dependents(&id);
            let enqueued: Vec<String> = recursive
                .iter()
                .filter(|d| self.queue.contains(d))
                .cloned()
                .collect();
            let highest = self.get_highest_fetchpriority(&enqueued);
            let own = self
                .get(&id)
                .map(|m| m.fetchpriority.clone())
                .unwrap_or_default();
            let href = wprs_formatting::url::esc_url(
                ctx,
                Value::String(src),
                Value::Null,
                text("display"),
            )
            .map_err(|e| ModulesError(e.to_string()))?;
            let attr_id = esc_attr(ctx, format!("{id}-js-modulepreload").as_bytes())?;
            self.out.extend(b"<link rel=\"modulepreload\" href=\"");
            self.out.extend(href.to_string_bytes());
            self.out.extend(b"\" id=\"");
            self.out.extend(attr_id);
            self.out.push(b'"');
            if highest != "auto" {
                let value = esc_attr(ctx, highest.as_bytes())?;
                self.out.extend(b" fetchpriority=\"");
                self.out.extend(value);
                self.out.push(b'"');
            }
            if highest != own && own != "auto" {
                let value = esc_attr(ctx, own.as_bytes())?;
                self.out.extend(b" data-wp-fetchpriority=\"");
                self.out.extend(value);
                self.out.push(b'"');
            }
            self.out.extend(b">\n");
        }
        Ok(())
    }

    /// get_import_map()['imports'] as (id, src), with the classic scripts'
    /// `module_dependencies` read from `scripts`.
    pub fn get_import_map<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        scripts: Option<&WpDeps>,
        wp_version: &str,
    ) -> Result<Vec<(String, Vec<u8>)>> {
        let mut classic: Vec<String> = Vec::new();
        if let Some(scripts) = scripts {
            let mut handles: Vec<String> = scripts
                .queue
                .iter()
                .chain(&scripts.to_do)
                .chain(&scripts.done)
                .cloned()
                .collect();
            let mut processed: Vec<String> = Vec::new();
            while let Some(handle) = handles.pop() {
                if processed.contains(&handle) || !scripts.is_registered(&handle) {
                    continue;
                }
                processed.push(handle.clone());
                if let Value::Array(modules) = scripts.get_data(&handle, "module_dependencies") {
                    for (_, module) in modules.iter() {
                        let id = match module {
                            Value::String(s) => lossy(s),
                            Value::Array(m) => match m.get(&Key::from_bytes(b"id".to_vec())) {
                                Some(Value::String(s)) => lossy(s),
                                _ => continue,
                            },
                            _ => continue,
                        };
                        if self.is_registered(&id) {
                            classic.push(id);
                        }
                    }
                }
                let deps = scripts
                    .registered
                    .iter()
                    .find(|d| d.handle == handle)
                    .map(|d| d.deps.clone())
                    .unwrap_or_default();
                for dep in deps {
                    if !processed.contains(&dep) {
                        handles.push(dep);
                    }
                }
            }
        }
        let mut seeds = self.queue.clone();
        seeds.extend(classic.iter().cloned());
        let mut ids: Vec<String> = classic;
        ids.extend(self.get_dependencies(&seeds, &["static", "dynamic"]));
        let mut unique: Vec<String> = Vec::new();
        for id in ids {
            if !unique.contains(&id) {
                unique.push(id);
            }
        }
        let mut imports: Vec<(String, Vec<u8>)> = Vec::new();
        for id in unique {
            let src = self.get_src(ctx, &id, wp_version)?;
            if !src.is_empty() {
                // $imports[ $id ] = $src: a later equal key replaces in place.
                match imports.iter_mut().find(|(k, _)| *k == id) {
                    Some(slot) => slot.1 = src,
                    None => imports.push((id, src)),
                }
            }
        }
        Ok(imports)
    }

    /// print_import_map()
    pub fn print_import_map<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        scripts: Option<&WpDeps>,
        wp_version: &str,
    ) -> Result<()> {
        let imports = self.get_import_map(ctx, scripts, wp_version)?;
        if imports.is_empty() {
            return Ok(());
        }
        let mut map = PhpArray::new();
        for (id, src) in imports {
            map.insert(Key::from_bytes(id.into_bytes()), Value::String(src));
        }
        let mut outer = PhpArray::new();
        outer.insert(Key::from_bytes(b"imports".to_vec()), Value::Array(map));
        let json = wprs_php::functions_php::wp_json_encode(&Value::Array(outer), 1 | 64, 512)
            .unwrap_or_default();
        let tag = crate::wp_get_inline_script_tag(
            ctx,
            &lossy(&json),
            vec![
                ("type".into(), text("importmap")),
                ("id".into(), text("wp-importmap")),
            ],
        )
        .map_err(|e| ModulesError(e.to_string()))?;
        self.out.extend(tag);
        Ok(())
    }

    /// Handles of scripts previously recorded as having missing script module
    /// dependencies (`@since 7.2.0`, prevents duplicate warnings).
    pub fn scripts_with_missing_module_dependencies(&self) -> &[String] {
        &self.scripts_with_missing_module_dependencies
    }

    /// Scans `scripts` (queued, `to_do`, `done`, and their transitive dependencies)
    /// for unregistered `module_dependencies`, recording each newly discovered script
    /// handle once in `scripts_with_missing_module_dependencies` (`@since 7.2.0`).
    ///
    /// Returns `(script_handle, missing_module_ids)` pairs for newly discovered scripts.
    pub fn record_missing_script_module_dependencies(
        &mut self,
        scripts: &WpDeps,
    ) -> Vec<(String, Vec<String>)> {
        let mut handles: Vec<String> = scripts
            .queue
            .iter()
            .chain(&scripts.to_do)
            .chain(&scripts.done)
            .cloned()
            .collect();
        let mut processed: Vec<String> = Vec::new();
        let mut newly_recorded: Vec<(String, Vec<String>)> = Vec::new();
        while let Some(handle) = handles.pop() {
            if processed.contains(&handle) || !scripts.is_registered(&handle) {
                continue;
            }
            processed.push(handle.clone());
            if let Value::Array(modules) = scripts.get_data(&handle, "module_dependencies") {
                let mut missing: Vec<String> = Vec::new();
                for (_, module) in modules.iter() {
                    let id = match module {
                        Value::String(s) => lossy(s),
                        Value::Array(m) => match m.get(&Key::from_bytes(b"id".to_vec())) {
                            Some(Value::String(s)) => lossy(s),
                            _ => continue,
                        },
                        _ => continue,
                    };
                    if !self.is_registered(&id) && !missing.contains(&id) {
                        missing.push(id);
                    }
                }
                if !missing.is_empty()
                    && !self
                        .scripts_with_missing_module_dependencies
                        .contains(&handle)
                {
                    self.scripts_with_missing_module_dependencies
                        .push(handle.clone());
                    newly_recorded.push((handle.clone(), missing));
                }
            }
            let deps = scripts
                .registered
                .iter()
                .find(|d| d.handle == handle)
                .map(|d| d.deps.clone())
                .unwrap_or_default();
            for dep in deps {
                if !processed.contains(&dep) {
                    handles.push(dep);
                }
            }
        }
        newly_recorded
    }

    /// `WP_Script_Modules::get_loadable_script_module_ids()` (`@since 7.2.0`).
    ///
    /// Returns the unique list of script module IDs that can be loaded on this page:
    /// enqueued script modules first, followed by all script modules in the import map
    /// (dependencies of enqueued modules, `module_dependencies` of classic scripts, and
    /// their transitive dependencies).
    pub fn get_loadable_script_module_ids<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        scripts: Option<&WpDeps>,
        wp_version: &str,
    ) -> Result<Vec<String>> {
        let mut ids: Vec<String> = Vec::new();
        for id in &self.queue {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        for (id, _) in self.get_import_map(ctx, scripts, wp_version)? {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    /// Returns the script module IDs whose translations should be printed by
    /// `print_script_module_translations()` (`@since 7.2.0`): enqueued modules
    /// first, followed by import map modules including classic scripts'
    /// `module_dependencies` and their transitive dependencies.
    pub fn get_translation_module_ids<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        scripts: Option<&WpDeps>,
        wp_version: &str,
    ) -> Result<Vec<String>> {
        self.get_loadable_script_module_ids(ctx, scripts, wp_version)
    }

    /// print_script_module_data()
    pub fn print_script_module_data<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        scripts: Option<&WpDeps>,
        wp_version: &str,
    ) -> Result<()> {
        let modules = self.get_loadable_script_module_ids(ctx, scripts, wp_version)?;
        for id in &modules {
            if id == "@wordpress/a11y" {
                self.a11y_available = true;
            }
        }
        for id in modules {
            let data = apply_filters(
                ctx,
                &format!("script_module_data_{id}"),
                Value::Array(PhpArray::new()),
                &[],
            );
            let Value::Array(array) = &data else {
                continue;
            };
            if array.is_empty() {
                continue;
            }
            // JSON_HEX_TAG | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_LINE_TERMINATORS
            let json = wprs_php::functions_php::wp_json_encode(&data, 1 | 64 | 256 | 2048, 512)
                .unwrap_or_default();
            let tag = crate::wp_get_inline_script_tag(
                ctx,
                &lossy(&json),
                vec![
                    ("type".into(), text("application/json")),
                    ("id".into(), text(&format!("wp-script-module-data-{id}"))),
                ],
            )
            .map_err(|e| ModulesError(e.to_string()))?;
            self.out.extend(tag);
        }
        Ok(())
    }

    /// print_a11y_script_module_html()
    pub fn print_a11y_script_module_html(&mut self) {
        if !self.a11y_available {
            return;
        }
        self.out.extend_from_slice(b"<div style=\"position:absolute;margin:-1px;padding:0;height:1px;width:1px;overflow:hidden;clip-path:inset(50%);border:0;word-wrap:normal !important;\"><p id=\"a11y-speak-intro-text\" class=\"a11y-speak-intro-text\" hidden>Notifications</p><div id=\"a11y-speak-assertive\" class=\"a11y-speak-region\" aria-live=\"assertive\" aria-relevant=\"additions text\" aria-atomic=\"true\"></div><div id=\"a11y-speak-polite\" class=\"a11y-speak-region\" aria-live=\"polite\" aria-relevant=\"additions text\" aria-atomic=\"true\"></div></div>");
    }

    /// print_script_module_translations(): no translation files for en_US.
    pub fn print_script_module_translations(&self) {}
}

fn esc_attr<C: ScriptsContext>(ctx: &mut C, bytes: &[u8]) -> Result<Vec<u8>> {
    let escaped = wprs_formatting::escaping::esc_attr(ctx, bytes).map_err(|e| match e {
        wprs_formatting::escaping::EscapeError::Unsupported(part) => ModulesError(part.into()),
        wprs_formatting::escaping::EscapeError::Context(_) => {
            ModulesError("esc_attr context failure".into())
        }
    })?;
    Ok(escaped.to_string_bytes())
}

fn is_valid_fetchpriority(value: &Value) -> bool {
    PRIORITIES.iter().any(|p| *value == text(p))
}
