//! WP_Script_Modules (wp-includes/class-wp-script-modules.php): the default
//! script module registrations (generated from the pinned reference by
//! `harness/php/script-module-registry.php`), the import map with classic
//! scripts' module dependencies, enqueued module tags and preloads.
use crate::{Dependencies, ScriptError, ScriptsContext, unsupported};
use std::collections::HashSet;
use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub struct Module {
    pub id: String,
    pub src: String,
    pub version: Option<String>,
    /// (id, import type).
    pub dependencies: Vec<(String, String)>,
    pub in_footer: bool,
    pub fetchpriority: &'static str,
}

pub fn registry() -> &'static [Module] {
    static DATA: OnceLock<Vec<Module>> = OnceLock::new();
    DATA.get_or_init(|| {
        let document: serde_json::Value =
            serde_json::from_str(include_str!("../../data/script-modules.json"))
                .expect("pinned script module registry");
        document["modules"]
            .as_array()
            .expect("modules")
            .iter()
            .map(|m| Module {
                id: m["id"].as_str().expect("id").into(),
                src: m["src"].as_str().expect("src").into(),
                version: m["version"].as_str().map(Into::into),
                in_footer: m["in_footer"].as_bool().expect("in_footer"),
                fetchpriority: match m["fetchpriority"].as_str() {
                    Some("low") => "low",
                    Some("auto") => "auto",
                    Some("high") => "high",
                    _ => panic!("unsupported fetchpriority in the pinned registry"),
                },
                dependencies: m["dependencies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|d| {
                        (
                            d["id"].as_str().unwrap_or_default().into(),
                            d["import"].as_str().unwrap_or_default().into(),
                        )
                    })
                    .collect(),
            })
            .collect()
    })
}

pub fn get(id: &str) -> Option<&'static Module> {
    static BY_ID: OnceLock<std::collections::HashMap<&'static str, &'static Module>> =
        OnceLock::new();
    let map = BY_ID.get_or_init(|| registry().iter().map(|m| (m.id.as_str(), m)).collect());
    map.get(id).copied()
}

/// The script modules registered/enqueued for one request.
#[derive(Debug, Clone, Default)]
pub struct ScriptModules {
    pub queue: Vec<String>,
    done: Vec<String>,
    registered: Vec<Module>,
    data: Vec<(String, String)>,
    pub a11y_available: bool,
}

impl ScriptModules {
    /// Look up a module in runtime registrations first, then the pinned registry.
    pub fn get(&self, id: &str) -> Option<&Module> {
        self.registered
            .iter()
            .find(|m| m.id == id)
            .or_else(|| get(id))
    }

    /// wp_register_script_module( $id, $src, $deps, $version ).
    pub fn register(&mut self, module: Module) {
        if !self.registered.iter().any(|m| m.id == module.id) && get(&module.id).is_none() {
            self.registered.push(module);
        }
    }

    /// wp_deregister_script_module( $id ) for runtime-registered modules.
    pub fn deregister(&mut self, id: &str) {
        self.registered.retain(|m| m.id != id);
    }

    /// Attach JSON payload for `script_module_data_{id}`.
    pub fn set_data(&mut self, id: &str, json: String) {
        if let Some((_, existing)) = self.data.iter_mut().find(|(k, _)| k == id) {
            *existing = json;
        } else {
            self.data.push((id.into(), json));
        }
    }

    /// wp_enqueue_script_module( $id ) for a registered module.
    pub fn enqueue(&mut self, id: &str) -> Result<(), ScriptError> {
        if self.get(id).is_none() {
            return unsupported(format!("enqueueing the unregistered script module {id}"));
        }
        if !self.queue.iter().any(|q| q == id) {
            self.queue.push(id.into());
        }
        Ok(())
    }

    /// `WP_Script_Modules::get_loadable_script_module_ids()` (`@since 7.2.0`):
    /// returns enqueued module IDs first, followed by import-map module IDs
    /// (including `module_dependencies` of `scripts` and their transitive dependencies).
    pub fn get_loadable_script_module_ids(
        &self,
        scripts: Option<&Dependencies>,
    ) -> Result<Vec<String>, ScriptError> {
        let mut ids: Vec<String> = Vec::new();
        for id in &self.queue {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        let import_ids = match scripts {
            Some(s) => import_map_ids(self, s)?,
            None => dependencies(self, &self.queue, &["static", "dynamic"]),
        };
        for id in import_ids {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Ok(ids)
    }
}

/// WP_Script_Modules::get_src.
fn src<C: ScriptsContext>(
    ctx: &mut C,
    modules: &ScriptModules,
    id: &str,
    site: &str,
) -> Result<String, ScriptError> {
    if ctx
        .hooks()
        .has("script_module_loader_src", None, None)
        .to_bool()
    {
        return unsupported("script_module_loader_src callbacks");
    }
    let Some(module) = modules.get(id) else {
        return Ok(String::new());
    };
    let src = module.src.replace("{{site_url}}", site);
    if src.is_empty() {
        return Ok(src);
    }
    Ok(match &module.version {
        Some(version) => {
            let separator = if src.contains('?') { '&' } else { '?' };
            format!("{src}{separator}ver={version}")
        }
        None => src,
    })
}

/// WP_Script_Modules::get_dependencies (breadth-first, by import types).
fn dependencies(modules: &ScriptModules, ids: &[String], types: &[&str]) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let mut queue: std::collections::VecDeque<String> = ids.iter().cloned().collect();
    while let Some(id) = queue.pop_front() {
        let Some(module) = modules.get(&id) else {
            continue;
        };
        for (dependency, import) in &module.dependencies {
            if !all.contains(dependency)
                && types.contains(&import.as_str())
                && modules.get(dependency).is_some()
            {
                all.push(dependency.clone());
                queue.push_back(dependency.clone());
            }
        }
    }
    all
}

/// WP_Script_Modules::get_sorted_dependencies.
fn sorted(modules: &ScriptModules, ids: &[String], types: &[&str]) -> Vec<String> {
    fn visit(modules: &ScriptModules, id: &str, types: &[&str], sorted: &mut Vec<String>) -> bool {
        if sorted.iter().any(|s| s == id) {
            return true;
        }
        let Some(module) = modules.get(id) else {
            return false;
        };
        let deps: Vec<&String> = module
            .dependencies
            .iter()
            .filter(|(_, import)| types.contains(&import.as_str()))
            .map(|(d, _)| d)
            .collect();
        if deps.iter().any(|d| modules.get(d).is_none()) {
            return false;
        }
        for dep in deps {
            if !visit(modules, dep, types, sorted) {
                return false;
            }
        }
        sorted.push(id.into());
        true
    }
    let mut out = Vec::new();
    for id in ids {
        visit(modules, id, types, &mut out);
    }
    out
}

/// Collect import-map module IDs (classic script module deps + transitive deps of queued modules).
fn import_map_ids(
    modules: &ScriptModules,
    scripts: &Dependencies,
) -> Result<Vec<String>, ScriptError> {
    let owned_handles = scripts.import_map_handles();
    let mut stack: Vec<&str> = owned_handles.iter().map(String::as_str).collect();
    let mut processed: HashSet<&str> = HashSet::with_capacity(stack.len() * 2);
    let mut classic: Vec<String> = Vec::new();
    while let Some(handle) = stack.pop() {
        if processed.contains(handle) {
            continue;
        }
        let Some(item) = scripts.get(handle) else {
            continue;
        };
        processed.insert(item.handle.as_str());
        for id in &item.module_dependencies {
            if modules.get(id).is_none() {
                return unsupported(format!("unregistered module dependency {id}"));
            }
            classic.push(id.clone());
        }
        for dep in &item.deps {
            if !processed.contains(dep.as_str()) {
                stack.push(dep.as_str());
            }
        }
    }
    let mut start = modules.queue.clone();
    start.extend(classic.iter().cloned());
    let mut ids: Vec<String> = Vec::new();
    let mut ids_set: HashSet<String> = HashSet::new();
    for id in classic
        .into_iter()
        .chain(dependencies(modules, &start, &["static", "dynamic"]))
    {
        if ids_set.insert(id.clone()) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// print_import_map (admin_print_footer_scripts, 9).
pub fn print_import_map<C: ScriptsContext>(
    ctx: &mut C,
    modules: &ScriptModules,
    scripts: &Dependencies,
    site: &str,
) -> Result<Vec<u8>, ScriptError> {
    let ids = import_map_ids(modules, scripts)?;
    let mut imports = Vec::new();
    for id in ids {
        let src = src(ctx, modules, &id, site)?;
        if !src.is_empty() {
            imports.push(format!("{}:{}", json_string(&id), json_string(&src)));
        }
    }
    if imports.is_empty() {
        return Ok(Vec::new());
    }
    Ok(format!(
        "<script id=\"wp-importmap\" type=\"importmap\">\n{{\"imports\":{{{}}}}}\n</script>\n",
        imports.join(",")
    )
    .into_bytes())
}

/// wp_json_encode( $string, JSON_HEX_TAG | JSON_UNESCAPED_SLASHES ) for the
/// ASCII module IDs and URLs.
fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '<' => out.push_str("\\u003C"),
            '>' => out.push_str("\\u003E"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// print_enqueued_script_modules, then print_script_module_preloads.
pub fn print_enqueued<C: ScriptsContext>(
    ctx: &mut C,
    modules: &mut ScriptModules,
    site: &str,
) -> Result<Vec<u8>, ScriptError> {
    let mut out = Vec::new();
    let enqueued_ids = sorted(modules, &modules.queue, &["static", "dynamic"]);
    for id in enqueued_ids {
        if modules.done.contains(&id) || !modules.queue.contains(&id) {
            continue;
        }
        modules.done.push(id.clone());
        let src = src(ctx, modules, &id, site)?;
        if src.is_empty() {
            continue;
        }
        // Core modules all use the 'auto' fetch priority.
        let attributes = vec![
            (
                "type".to_string(),
                wprs_php::Value::String(b"module".to_vec()),
            ),
            ("src".to_string(), wprs_php::Value::String(src.into_bytes())),
            (
                "id".to_string(),
                wprs_php::Value::String(format!("{id}-js-module").into_bytes()),
            ),
        ];
        out.extend(crate::wp_get_script_tag(ctx, attributes)?);
    }
    let preload_ids = sorted(modules, &modules.queue, &["static"]);
    for id in preload_ids {
        if modules.queue.contains(&id) {
            continue;
        }
        let src = src(ctx, modules, &id, site)?;
        if src.is_empty() {
            continue;
        }
        let href = wprs_formatting::url::esc_url(
            ctx,
            wprs_php::Value::String(src.into_bytes()),
            wprs_php::Value::Null,
            wprs_php::Value::String(b"display".to_vec()),
        )
        .map_err(|e| ScriptError(format!("esc_url: {e:?}")))?;
        let href = match href {
            wprs_php::Value::String(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            _ => String::new(),
        };
        let attr_id =
            wprs_formatting::escaping::esc_attr(ctx, format!("{id}-js-modulepreload").as_bytes())
                .map_err(|e| match e {
                wprs_formatting::escaping::EscapeError::Unsupported(part) => {
                    ScriptError(part.into())
                }
                wprs_formatting::escaping::EscapeError::Context(_) => {
                    ScriptError("esc_attr option lookup".into())
                }
            })?;
        let attr_id = match attr_id {
            wprs_php::Value::String(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            _ => String::new(),
        };
        let enqueued_dependents: Vec<String> = recursive_dependents(modules, &id)
            .into_iter()
            .filter(|dep| modules.queue.contains(dep))
            .collect();
        let highest = highest_fetchpriority(modules, &enqueued_dependents);
        let own = modules.get(&id).map(|m| m.fetchpriority).unwrap_or("auto");
        let mut tag = format!("<link rel=\"modulepreload\" href=\"{href}\" id=\"{attr_id}\"");
        if highest != "auto" {
            tag.push_str(&format!(" fetchpriority=\"{highest}\""));
        }
        if highest != own && own != "auto" {
            tag.push_str(&format!(" data-wp-fetchpriority=\"{own}\""));
        }
        tag.push_str(">\n");
        out.extend(tag.into_bytes());
    }
    Ok(out)
}

/// WP_Script_Modules::get_recursive_dependents.
fn recursive_dependents(modules: &ScriptModules, id: &str) -> Vec<String> {
    let mut dependents: Vec<String> = Vec::new();
    let mut queue: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    queue.push_back(id.to_string());
    while let Some(target) = queue.pop_front() {
        for m in modules.registered.iter().chain(registry().iter()) {
            if dependents.contains(&m.id) {
                continue;
            }
            if m.dependencies.iter().any(|(dep, _)| dep == &target) {
                dependents.push(m.id.clone());
                queue.push_back(m.id.clone());
            }
        }
    }
    dependents
}

/// WP_Script_Modules::get_highest_fetchpriority ($priorities = ['low', 'auto', 'high']).
fn highest_fetchpriority(modules: &ScriptModules, ids: &[String]) -> &'static str {
    const PRIORITIES: [&str; 3] = ["low", "auto", "high"];
    let mut highest = 0usize;
    for id in ids {
        if let Some(m) = modules.get(id)
            && let Some(idx) = PRIORITIES.iter().position(|&p| p == m.fetchpriority)
        {
            highest = highest.max(idx);
            if highest == PRIORITIES.len() - 1 {
                break;
            }
        }
    }
    PRIORITIES[highest]
}

/// WP_Script_Modules::print_script_module_data (admin_print_footer_scripts, 10).
pub fn print_data<C: ScriptsContext>(
    ctx: &mut C,
    modules: &mut ScriptModules,
    scripts: &Dependencies,
) -> Result<Vec<u8>, ScriptError> {
    let mut ids: Vec<String> = Vec::new();
    for id in modules.queue.iter().cloned() {
        if id == "@wordpress/a11y" {
            modules.a11y_available = true;
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    for id in import_map_ids(modules, scripts)? {
        if id == "@wordpress/a11y" {
            modules.a11y_available = true;
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let mut out = Vec::new();
    for id in ids {
        let hook = format!("script_module_data_{id}");
        if ctx.hooks().has(&hook, None, None).to_bool() {
            return unsupported(format!("{hook} callbacks"));
        }
        if let Some((_, payload)) = modules.data.iter().find(|(k, _)| k == &id) {
            let attributes = vec![
                (
                    "type".to_string(),
                    wprs_php::Value::String(b"application/json".to_vec()),
                ),
                (
                    "id".to_string(),
                    wprs_php::Value::String(format!("wp-script-module-data-{id}").into_bytes()),
                ),
            ];
            out.extend(crate::wp_get_inline_script_tag(ctx, payload, attributes)?);
        }
    }
    Ok(out)
}

/// WP_Script_Modules::print_a11y_script_module_html (admin_print_footer_scripts, 20).
pub fn print_a11y_html(modules: &ScriptModules) -> &'static str {
    if !modules.a11y_available {
        return "";
    }
    "<div style=\"position:absolute;margin:-1px;padding:0;height:1px;width:1px;overflow:hidden;clip-path:inset(50%);border:0;word-wrap:normal !important;\"><p id=\"a11y-speak-intro-text\" class=\"a11y-speak-intro-text\" hidden>Notifications</p><div id=\"a11y-speak-assertive\" class=\"a11y-speak-region\" aria-live=\"assertive\" aria-relevant=\"additions text\" aria-atomic=\"true\"></div><div id=\"a11y-speak-polite\" class=\"a11y-speak-region\" aria-live=\"polite\" aria-relevant=\"additions text\" aria-atomic=\"true\"></div></div>"
}
