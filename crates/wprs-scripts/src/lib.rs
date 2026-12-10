#![forbid(unsafe_code)]
//! Script and style dependency output: wp-includes/class-wp-dependencies.php,
//! class-wp-scripts.php, class-wp-styles.php and the script-loader.php
//! printing functions (script_concat_settings, print_admin_styles,
//! print_late_styles, print_head_scripts, print_footer_scripts,
//! _print_scripts, _print_styles, wp_get_script_tag and
//! wp_get_inline_script_tag).
//!
//! The registries hold only the ported subset of wp_default_scripts and
//! wp_default_styles ([`defaults`]). Enqueueing any other handle, loading
//! strategies, conditional or alternate items, inline styles, script
//! translations and non-concatenated style tags are refused explicitly.
pub mod class_wp_editor_compat;
#[path = "script_loader/defaults.rs"]
pub mod defaults;
pub mod deps;
pub mod functions;
#[path = "script_loader/functions.rs"]
pub mod loader_functions;
#[path = "wp_script_modules/registry.rs"]
pub mod module_registry;
#[path = "wp_script_modules/defaults.rs"]
pub mod modules;
pub mod prefetch;
pub mod script_loader_compat;
pub mod script_modules_api;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};
use wprs_formatting::{escaping::EscapeContext, url::UrlContext};
use wprs_hooks::{apply_filters, do_action};
use wprs_html::tag_processor::{AttributeValue, TagProcessor};
use wprs_options::OptionsContext;
use wprs_php::{Key, PhpArray, Value};

pub trait ScriptsContext: EscapeContext + UrlContext + OptionsContext {}
impl<T: EscapeContext + UrlContext + OptionsContext> ScriptsContext for T {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError(pub String);
impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Script loader behavior is not implemented: {}", self.0)
    }
}
impl std::error::Error for ScriptError {}

fn unsupported<T>(part: impl Into<String>) -> Result<T, ScriptError> {
    Err(ScriptError(part.into()))
}

fn text(value: &str) -> Value {
    Value::String(value.as_bytes().to_vec())
}

fn string(value: Value, what: &str) -> Result<String, ScriptError> {
    match value {
        Value::String(bytes) => String::from_utf8(bytes)
            .map_err(|_| ScriptError(format!("non-UTF-8 {what} filter results"))),
        Value::Null | Value::Bool(false) => Ok(String::new()),
        _ => unsupported(format!("non-string {what} filter results")),
    }
}

/// A registered item's `$ver`: false (the default version), null or a string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ver {
    Default,
    Null,
    Text(String),
}

/// _WP_Dependency with the extra data the ported paths use.
#[derive(Debug, Clone)]
pub struct Dependency {
    pub handle: String,
    /// `$src`; None is `false` (an alias of its dependencies).
    pub src: Option<String>,
    pub deps: Vec<String>,
    pub ver: Ver,
    /// Scripts registered with `$args === 1` (the footer group).
    pub footer: bool,
    /// `extra['data']` from WP_Scripts::localize.
    pub data: Option<String>,
    pub before: Vec<String>,
    pub after: Vec<String>,
    pub textdomain: Option<String>,
    /// A style registered with `$src === true` ('colors'): the URL the
    /// style_loader_src filter produced for it (empty when it returned false).
    pub bool_src: Option<String>,
    /// A style's `$args` (media); None is 'all'.
    pub media: Option<String>,
    /// `extra['module_dependencies']`: the script module IDs it imports.
    pub module_dependencies: Vec<String>,
}
impl Dependency {
    pub fn new(handle: &str, src: Option<&str>, deps: &[&str], ver: Ver, footer: bool) -> Self {
        Self {
            handle: handle.into(),
            src: src.map(Into::into),
            deps: deps.iter().map(|d| (*d).to_string()).collect(),
            ver,
            footer,
            data: None,
            before: Vec::new(),
            after: Vec::new(),
            textdomain: None,
            bool_src: None,
            media: None,
            module_dependencies: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Scripts,
    Styles,
}

/// A localized value: scalars are entity-decoded strings; nested arrays are
/// encoded as given.
#[derive(Debug, Clone)]
pub enum L10n {
    Text(String),
    Map(Vec<(String, L10n)>),
}

/// Immutable pre-built base registry shared across requests via [`Arc`] for
/// O(1) handle lookup and zero-copy per-request initialization with copy-on-write
/// mutation.
#[derive(Debug)]
pub struct BaseDependencies {
    pub kind: Kind,
    pub default_version: String,
    pub default_dirs: Vec<String>,
    items: Vec<Dependency>,
    index: HashMap<String, usize>,
}

impl BaseDependencies {
    pub fn items(&self) -> &[Dependency] {
        &self.items
    }
}

/// WP_Scripts / WP_Styles state for one request.
#[derive(Debug, Clone)]
pub struct Dependencies {
    pub kind: Kind,
    base: Option<Arc<BaseDependencies>>,
    overrides: HashMap<usize, Dependency>,
    registered: Vec<Dependency>,
    registered_index: HashMap<String, usize>,
    pub queue: Vec<String>,
    to_do: Vec<String>,
    pub done: Vec<String>,
    groups: HashMap<String, i64>,
    in_footer: Vec<String>,
    pub base_url: String,
    pub content_url: String,
    pub default_version: String,
    pub default_dirs: Vec<String>,
    pub text_direction: String,
    pub locale: String,
    pub languages_dir: Option<PathBuf>,
    do_concat: bool,
    print_code: String,
    concat: String,
    print_html: String,
}

impl Dependencies {
    pub fn new(kind: Kind, base_url: &str, default_version: &str, default_dirs: &[&str]) -> Self {
        Self {
            kind,
            base: None,
            overrides: HashMap::new(),
            registered: Vec::new(),
            registered_index: HashMap::new(),
            queue: Vec::new(),
            to_do: Vec::new(),
            done: Vec::new(),
            groups: HashMap::new(),
            in_footer: Vec::new(),
            base_url: base_url.into(),
            content_url: String::new(),
            default_version: default_version.into(),
            default_dirs: default_dirs.iter().map(|d| (*d).to_string()).collect(),
            text_direction: "ltr".into(),
            locale: String::new(),
            languages_dir: None,
            do_concat: false,
            print_code: String::new(),
            concat: String::new(),
            print_html: String::new(),
        }
    }

    /// Initialize a per-request registry from an immutable [`BaseDependencies`]
    /// template without cloning any registered [`Dependency`] items.
    pub fn from_base(base: Arc<BaseDependencies>, base_url: &str) -> Self {
        Self {
            kind: base.kind,
            default_version: base.default_version.clone(),
            default_dirs: base.default_dirs.clone(),
            base: Some(base),
            overrides: HashMap::new(),
            registered: Vec::new(),
            registered_index: HashMap::new(),
            queue: Vec::new(),
            to_do: Vec::new(),
            done: Vec::new(),
            groups: HashMap::new(),
            in_footer: Vec::new(),
            base_url: base_url.into(),
            content_url: String::new(),
            text_direction: "ltr".into(),
            locale: String::new(),
            languages_dir: None,
            do_concat: false,
            print_code: String::new(),
            concat: String::new(),
            print_html: String::new(),
        }
    }

    /// Freeze this registry into an immutable [`BaseDependencies`] template for
    /// sharing across requests via [`OnceLock`] + [`Arc`].
    pub fn into_base(self) -> BaseDependencies {
        let mut items = Vec::with_capacity(
            self.base.as_ref().map_or(0, |b| b.items.len()) + self.registered.len(),
        );
        if let Some(base) = self.base {
            for (idx, dep) in base.items.iter().enumerate() {
                if let Some(overridden) = self.overrides.get(&idx) {
                    items.push(overridden.clone());
                } else {
                    items.push(dep.clone());
                }
            }
        }
        items.extend(self.registered);
        let mut index = HashMap::with_capacity(items.len());
        for (idx, dep) in items.iter().enumerate() {
            index.insert(dep.handle.clone(), idx);
        }
        BaseDependencies {
            kind: self.kind,
            default_version: self.default_version,
            default_dirs: self.default_dirs,
            items,
            index,
        }
    }

    #[inline]
    pub fn get(&self, handle: &str) -> Option<&Dependency> {
        if let Some(base) = &self.base
            && let Some(&idx) = base.index.get(handle)
        {
            return Some(self.overrides.get(&idx).unwrap_or(&base.items[idx]));
        }
        self.registered_index
            .get(handle)
            .map(|&idx| &self.registered[idx])
    }

    #[inline]
    fn get_mut(&mut self, handle: &str) -> Option<&mut Dependency> {
        if let Some(base) = &self.base
            && let Some(&idx) = base.index.get(handle)
        {
            return Some(
                self.overrides
                    .entry(idx)
                    .or_insert_with(|| base.items[idx].clone()),
            );
        }
        self.registered_index
            .get(handle)
            .copied()
            .map(|idx| &mut self.registered[idx])
    }

    /// WP_Dependencies::add.
    pub fn add(&mut self, dependency: Dependency) -> bool {
        if self.get(&dependency.handle).is_some() {
            return false;
        }
        let idx = self.registered.len();
        self.registered_index.insert(dependency.handle.clone(), idx);
        self.registered.push(dependency);
        true
    }

    /// WP_Dependencies::enqueue for a registered (ported) handle without arguments.
    pub fn enqueue(&mut self, handle: &str) -> Result<(), ScriptError> {
        if handle.contains('?') {
            return unsupported("enqueued handles with query arguments");
        }
        if self.get(handle).is_none() {
            return unsupported(format!("enqueueing the unported handle {handle}"));
        }
        if !self.queue.iter().any(|h| h == handle) {
            self.queue.push(handle.into());
        }
        Ok(())
    }

    /// WP_Scripts::add_inline_script.
    pub fn add_inline_script(&mut self, handle: &str, data: &str, after: bool) -> bool {
        if data.is_empty() {
            return false;
        }
        match self.get_mut(handle) {
            Some(d) if after => d.after.push(data.into()),
            Some(d) => d.before.push(data.into()),
            None => return false,
        }
        true
    }

    /// WP_Scripts::localize with data already encoded the way
    /// wp_json_encode( $l10n, JSON_HEX_TAG | JSON_UNESCAPED_SLASHES ) does.
    pub fn localize_raw(&mut self, handle: &str, object_name: &str, json: &str) -> bool {
        let handle = if handle == "jquery" {
            "jquery-core"
        } else {
            handle
        };
        let mut script = format!("var {object_name} = {json};");
        let Some(d) = self.get_mut(handle) else {
            return false;
        };
        if let Some(data) = d.data.as_ref().filter(|d| !d.is_empty()) {
            script = format!("{data}\n{script}");
        }
        d.data = Some(script);
        true
    }

    /// add_data( $handle, 'data', "$data\n$script" ) after a localization.
    pub fn append_data(&mut self, handle: &str, script: &str) {
        if let Some(d) = self.get_mut(handle) {
            d.data = Some(match d.data.take().filter(|d| !d.is_empty()) {
                Some(data) => format!("{data}\n{script}"),
                None => script.into(),
            });
        }
    }

    /// WP_Styles::add_inline_style.
    pub fn add_inline_style(&mut self, handle: &str, code: &str) -> bool {
        if code.is_empty() {
            return false;
        }
        match self.get_mut(handle) {
            Some(d) => {
                d.after.push(code.into());
                true
            }
            None => false,
        }
    }

    /// `array_merge( $queue, $to_do, $done )` as get_import_map walks it.
    pub fn import_map_handles(&self) -> Vec<String> {
        let mut handles = self.queue.clone();
        handles.extend(self.to_do.iter().cloned());
        handles.extend(self.done.iter().cloned());
        handles
    }

    /// Appends a dependency to a registered item (`->deps[] = $dep`).
    pub fn add_dependency(&mut self, handle: &str, dep: &str) {
        if let Some(d) = self.get_mut(handle) {
            d.deps.push(dep.into());
        }
    }

    /// Removes a dependency from a registered item.
    pub fn remove_dependency(&mut self, handle: &str, dep: &str) {
        if let Some(d) = self.get_mut(handle) {
            d.deps.retain(|existing| existing != dep);
        }
    }

    /// The URL the style_loader_src filter produced for a `$src === true` item.
    pub fn set_bool_src(&mut self, handle: &str, url: String) {
        if let Some(d) = self.get_mut(handle) {
            d.bool_src = Some(url);
        }
    }

    /// The registered handles reachable from `handles` through dependencies,
    /// the set WP_Script_Modules::get_import_map walks.
    pub fn closure(&self, handles: &[String]) -> Vec<String> {
        let mut seen: Vec<String> = Vec::with_capacity(handles.len() + self.done.len());
        let mut seen_set: HashSet<&str> = HashSet::with_capacity(handles.len() + self.done.len());
        let mut stack: Vec<&str> = Vec::with_capacity(handles.len() + self.done.len());
        stack.extend(handles.iter().map(String::as_str));
        stack.extend(self.done.iter().map(String::as_str));
        while let Some(handle) = stack.pop() {
            if seen_set.contains(handle) {
                continue;
            }
            let Some(d) = self.get(handle) else {
                continue;
            };
            seen_set.insert(d.handle.as_str());
            stack.extend(d.deps.iter().map(String::as_str));
            seen.push(d.handle.clone());
        }
        seen
    }

    /// The registered items (base items with overrides applied, followed by dynamically added items).
    pub fn iter_registered(&self) -> impl Iterator<Item = &Dependency> {
        let base_iter = self.base.iter().flat_map(|b| {
            b.items
                .iter()
                .enumerate()
                .map(|(idx, dep)| self.overrides.get(&idx).unwrap_or(dep))
        });
        base_iter.chain(self.registered.iter())
    }

    /// The dynamically registered items, in registration order.
    pub fn registered(&self) -> &[Dependency] {
        &self.registered
    }

    /// WP_Scripts::set_translations with the default domain.
    pub fn set_translations(&mut self, handle: &str) -> bool {
        let Some(d) = self.get_mut(handle) else {
            return false;
        };
        if !d.deps.iter().any(|dep| dep == "wp-i18n") {
            d.deps.push("wp-i18n".into());
        }
        d.textdomain = Some("default".into());
        true
    }

    /// WP_Scripts::localize for array data.
    pub fn localize(
        &mut self,
        handle: &str,
        object_name: &str,
        l10n: Vec<(String, L10n)>,
    ) -> Result<bool, ScriptError> {
        let handle = if handle == "jquery" {
            "jquery-core"
        } else {
            handle
        };
        let mut json = String::from("{");
        for (i, (key, value)) in l10n.iter().enumerate() {
            if key == "l10n_print_after" {
                return unsupported("l10n_print_after localization");
            }
            if i > 0 {
                json.push(',');
            }
            json.push_str(&json_string(key));
            json.push(':');
            match value {
                L10n::Text(s) => json.push_str(&json_string(&html_entity_decode(s)?)),
                L10n::Map(_) => json.push_str(&json_value(value)),
            }
        }
        json.push('}');
        let mut script = format!("var {object_name} = {json};");
        let Some(d) = self.get_mut(handle) else {
            return Ok(false);
        };
        if let Some(data) = d.data.as_ref().filter(|d| !d.is_empty()) {
            script = format!("{data}\n{script}");
        }
        d.data = Some(script);
        Ok(true)
    }

    /// Replace an existing `localize` payload for `handle`.
    pub fn replace_localize(
        &mut self,
        handle: &str,
        object_name: &str,
        l10n: Vec<(String, L10n)>,
    ) -> Result<bool, ScriptError> {
        if let Some(d) = self.get_mut(handle) {
            d.data = None;
        }
        self.localize(handle, object_name, l10n)
    }

    /// Replace the inline script list (`before` or `after`) for `handle`.
    pub fn replace_inline_script(&mut self, handle: &str, data: &str, after: bool) -> bool {
        let Some(d) = self.get_mut(handle) else {
            return false;
        };
        let target = if after { &mut d.after } else { &mut d.before };
        target.clear();
        target.push(data.into());
        true
    }

    fn in_default_dir(&self, src: &str) -> bool {
        if self.default_dirs.is_empty() {
            return true;
        }
        if self.kind == Kind::Scripts && src.starts_with("/wp-includes/js/l10n") {
            return false;
        }
        self.default_dirs
            .iter()
            .any(|dir| src.starts_with(dir.as_str()))
    }

    /// WP_Dependencies::all_deps.
    #[allow(clippy::too_many_arguments)]
    fn all_deps_step(
        base: Option<&BaseDependencies>,
        overrides: &HashMap<usize, Dependency>,
        registered: &[Dependency],
        registered_index: &HashMap<String, usize>,
        kind: Kind,
        groups: &mut HashMap<String, i64>,
        to_do: &mut Vec<String>,
        to_do_set: &mut HashSet<String>,
        done_set: &HashSet<&str>,
        handles: &[String],
        recursion: bool,
        group: Option<i64>,
    ) -> Result<bool, ScriptError> {
        if handles.is_empty() {
            return Ok(false);
        }
        #[inline]
        fn lookup_dep<'a>(
            base: Option<&'a BaseDependencies>,
            overrides: &'a HashMap<usize, Dependency>,
            registered: &'a [Dependency],
            registered_index: &HashMap<String, usize>,
            handle: &str,
        ) -> Option<&'a Dependency> {
            if let Some(b) = base
                && let Some(&idx) = b.index.get(handle)
            {
                return Some(overrides.get(&idx).unwrap_or(&b.items[idx]));
            }
            registered_index.get(handle).map(|&idx| &registered[idx])
        }

        for handle in handles {
            if handle.contains('?') {
                return unsupported("dependency handles with query arguments");
            }
            if done_set.contains(handle.as_str()) {
                continue;
            }
            let queued = to_do_set.contains(handle.as_str());
            let dependency = lookup_dep(base, overrides, registered, registered_index, handle);
            let calculated = match kind {
                Kind::Scripts => {
                    let mut c = i64::from(dependency.is_some_and(|d| d.footer));
                    if let Some(g) = group
                        && c > g
                    {
                        c = g;
                    }
                    c
                }
                Kind::Styles => group.unwrap_or(0),
            };
            let (moved, new_group) = match groups.get_mut(handle.as_str()) {
                Some(existing) if *existing <= calculated => (false, *existing),
                Some(existing) => {
                    *existing = calculated;
                    (true, calculated)
                }
                None => {
                    groups.insert(handle.clone(), calculated);
                    (true, calculated)
                }
            };
            if queued && !moved {
                continue;
            }
            let Some(dependency) = dependency else {
                // The registry is a ported subset: an unknown handle may be a
                // real core item, so its absence cannot be reproduced.
                return unsupported(format!("dependency on the unported handle {handle}"));
            };
            if let Some(missing) = dependency
                .deps
                .iter()
                .find(|d| lookup_dep(base, overrides, registered, registered_index, d).is_none())
            {
                return unsupported(format!("dependency on the unported handle {missing}"));
            }
            if !dependency.deps.is_empty()
                && !Self::all_deps_step(
                    base,
                    overrides,
                    registered,
                    registered_index,
                    kind,
                    groups,
                    to_do,
                    to_do_set,
                    done_set,
                    &dependency.deps,
                    true,
                    Some(new_group),
                )?
            {
                if recursion {
                    return Ok(false);
                }
                continue;
            }
            if queued {
                continue;
            }
            to_do_set.insert(handle.clone());
            to_do.push(handle.clone());
        }
        Ok(true)
    }

    /// WP_Scripts::all_deps / WP_Styles::all_deps at the top level.
    fn all_deps<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        handles: &[String],
    ) -> Result<(), ScriptError> {
        let done_set: HashSet<&str> = self.done.iter().map(String::as_str).collect();
        let mut to_do_set: HashSet<String> = self.to_do.iter().cloned().collect();
        Self::all_deps_step(
            self.base.as_deref(),
            &self.overrides,
            &self.registered,
            &self.registered_index,
            self.kind,
            &mut self.groups,
            &mut self.to_do,
            &mut to_do_set,
            &done_set,
            handles,
            false,
            None,
        )?;
        let hook = match self.kind {
            Kind::Scripts => "print_scripts_array",
            Kind::Styles => "print_styles_array",
        };
        if !ctx.hooks().has(hook, None, None).to_bool() {
            return Ok(());
        }
        let mut array = PhpArray::new();
        for (i, handle) in self.to_do.iter().enumerate() {
            array.insert(Key::Int(i as i64), text(handle));
        }
        let filtered = apply_filters(ctx, hook, Value::Array(array), &[]);
        let Value::Array(filtered) = filtered else {
            return unsupported(format!("non-array {hook} filter results"));
        };
        self.to_do = filtered
            .iter()
            .map(|(_, v)| string(v.clone(), hook))
            .collect::<Result<_, _>>()?;
        Ok(())
    }

    /// WP_Dependencies::do_items.
    fn do_items<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        group: Option<i64>,
        settings: &ConcatSettings,
        out: &mut Vec<u8>,
    ) -> Result<(), ScriptError> {
        let handles = self.queue.clone();
        self.all_deps(ctx, &handles)?;
        let to_do = std::mem::take(&mut self.to_do);
        let mut done_set: HashSet<String> = self.done.iter().cloned().collect();
        for handle in to_do {
            if !done_set.contains(&handle) && self.get(&handle).is_some() {
                let printed = match self.kind {
                    Kind::Scripts => self.do_script(ctx, &handle, group, settings, out)?,
                    Kind::Styles => self.do_style(ctx, &handle, out)?,
                };
                if printed {
                    done_set.insert(handle.clone());
                    self.done.push(handle);
                }
            } else {
                self.to_do.push(handle);
            }
        }
        Ok(())
    }

    /// WP_Scripts::reset / WP_Styles::reset. WP_Styles::reset() keeps
    /// print_code: a later concatenated print repeats the inline styles.
    fn reset(&mut self) {
        self.do_concat = false;
        if matches!(self.kind, Kind::Scripts) {
            self.print_code.clear();
        }
        self.concat.clear();
        self.print_html.clear();
    }

    /// WP_Scripts::get_inline_script_data.
    fn inline_script_data(&self, handle: &str, after: bool) -> String {
        let Some(d) = self.get(handle) else {
            return String::new();
        };
        let data = if after { &d.after } else { &d.before };
        if data.is_empty() {
            return String::new();
        }
        let position = if after { "after" } else { "before" };
        let source_url = rawurlencode(&format!("{handle}-js-{position}"));
        let total_len: usize =
            data.iter().map(|s| s.len() + 1).sum::<usize>() + 15 + source_url.len();
        let mut out = String::with_capacity(total_len);
        for part in data {
            out.push_str(part);
            out.push('\n');
        }
        out.push_str("//# sourceURL=");
        out.push_str(&source_url);
        let trimmed = out.trim_matches('\n');
        if trimmed.len() == out.len() {
            out
        } else {
            trimmed.to_owned()
        }
    }

    /// WP_Scripts::get_inline_script_tag.
    fn inline_script_tag<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        handle: &str,
        after: bool,
    ) -> Result<Vec<u8>, ScriptError> {
        let js = self.inline_script_data(handle, after);
        if js.is_empty() {
            return Ok(Vec::new());
        }
        let position = if after { "after" } else { "before" };
        wp_get_inline_script_tag(
            ctx,
            &js,
            vec![("id".into(), text(&format!("{handle}-js-{position}")))],
        )
    }

    /// WP_Scripts::print_extra_script.
    fn extra_script<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        handle: &str,
        display: bool,
        out: &mut Vec<u8>,
    ) -> Result<Option<String>, ScriptError> {
        let Some(data_ref) = self
            .get(handle)
            .and_then(|d| d.data.as_deref())
            .filter(|d| !d.is_empty())
        else {
            return Ok(None);
        };
        let output = if !self.do_concat {
            let source_url = rawurlencode(&format!("{handle}-js-extra"));
            let mut buf = String::with_capacity(data_ref.len() + 16 + source_url.len());
            buf.push_str(data_ref);
            buf.push_str("\n//# sourceURL=");
            buf.push_str(&source_url);
            buf
        } else {
            data_ref.to_owned()
        };
        if display {
            out.extend(wp_get_inline_script_tag(
                ctx,
                &output,
                vec![("id".into(), text(&format!("{handle}-js-extra")))],
            )?);
        }
        Ok(Some(output))
    }

    /// WP_Scripts::do_item.
    fn do_script<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        handle: &str,
        group: Option<i64>,
        settings: &ConcatSettings,
        out: &mut Vec<u8>,
    ) -> Result<bool, ScriptError> {
        let item_group = self.groups.get(handle).copied().unwrap_or(0);
        if group == Some(0) && item_group > 0 {
            self.in_footer.push(handle.into());
            return Ok(false);
        }
        if group.is_none() {
            self.in_footer.retain(|h| h != handle);
        }
        // Extract only small metadata fields without cloning `before`/`after`/`data` payloads!
        let (obj_src, obj_ver, obj_textdomain) = {
            let obj = self.get(handle).expect("registered handle");
            (obj.src.clone(), obj.ver.clone(), obj.textdomain.clone())
        };
        let before = self.inline_script_tag(ctx, handle, false)?;
        let after = self.inline_script_tag(ctx, handle, true)?;
        let translations_stop_concat = obj_textdomain.is_some();
        // WP_Scripts::print_translations: load_script_textdomain finds no
        // JSON translation files for the default en_US locale.
        if self.do_concat {
            let filtered = apply_filters(
                ctx,
                "script_loader_src",
                obj_src.as_deref().map_or(Value::Bool(false), text),
                &[text(handle)],
            );
            let filtered_string = match &filtered {
                Value::String(_) => Some(string(filtered.clone(), "script_loader_src")?),
                _ => None,
            };
            let filtered_text = filtered_string.clone().unwrap_or_default();
            if filtered_string.is_some()
                && self.in_default_dir(&filtered_text)
                && (!before.is_empty() || !after.is_empty() || translations_stop_concat)
            {
                self.do_concat = false;
                // Print the so-far concatenated scripts to keep their order.
                self.print_scripts(ctx, settings, out)?;
                self.reset();
            } else if self.in_default_dir(&filtered_text) {
                if let Some(code) = self.extra_script(ctx, handle, false, out)? {
                    self.print_code.push_str(&code);
                }
                self.concat.push_str(handle);
                self.concat.push(',');
                return Ok(true);
            }
        }
        self.extra_script(ctx, handle, true, out)?;
        let translations_tag = self.print_translations_tag(
            ctx,
            handle,
            obj_textdomain.as_deref(),
            obj_src.as_deref(),
        )?;
        if !translations_tag.is_empty() {
            if self.do_concat {
                self.print_html
                    .push_str(&String::from_utf8_lossy(&translations_tag));
            } else {
                out.extend_from_slice(&translations_tag);
            }
        }
        let Some(mut src) = obj_src.filter(|s| !s.is_empty()) else {
            if !before.is_empty() || !after.is_empty() {
                if self.do_concat {
                    if !before.is_empty() {
                        self.print_html.push_str(&String::from_utf8_lossy(&before));
                    }
                    if !after.is_empty() {
                        self.print_html.push_str(&String::from_utf8_lossy(&after));
                    }
                } else {
                    out.extend_from_slice(&before);
                    out.extend_from_slice(&after);
                }
            }
            return Ok(true);
        };
        let absolute = src.starts_with("//")
            || src.starts_with("http://")
            || src.starts_with("https://")
            || (!self.content_url.is_empty() && src.starts_with(self.content_url.as_str()));
        if !absolute {
            let mut full = String::with_capacity(self.base_url.len() + src.len());
            full.push_str(&self.base_url);
            full.push_str(&src);
            src = full;
        }
        let ver_to_add = match &obj_ver {
            Ver::Default => self.default_version.as_str(),
            Ver::Null => "",
            Ver::Text(v) if v.is_empty() => self.default_version.as_str(),
            Ver::Text(v) => v.as_str(),
        };
        if !ver_to_add.is_empty() {
            let fragment = src.find('#').map(|at| src.split_off(at));
            src.push(if src.contains('?') { '&' } else { '?' });
            src.push_str("ver=");
            src.push_str(&rawurlencode(ver_to_add));
            if let Some(fragment) = fragment {
                src.push_str(&fragment);
            }
        }
        let src = if ctx.hooks().has("script_loader_src", None, None).to_bool() {
            let filtered = apply_filters(ctx, "script_loader_src", text(&src), &[text(handle)]);
            let esc = wprs_formatting::url::esc_url_raw(ctx, filtered, Value::Null)
                .map_err(|e| ScriptError(e.to_string()))?;
            string(esc, "esc_url_raw")?
        } else {
            let esc = wprs_formatting::url::esc_url_raw(ctx, text(&src), Value::Null)
                .map_err(|e| ScriptError(e.to_string()))?;
            string(esc, "esc_url_raw")?
        };
        if src.is_empty() {
            return Ok(true);
        }
        let tag = wp_get_script_tag(
            ctx,
            vec![
                ("src".into(), text(&src)),
                ("id".into(), text(&format!("{handle}-js"))),
            ],
        )?;
        if !ctx.hooks().has("script_loader_tag", None, None).to_bool() {
            if self.do_concat {
                if !before.is_empty() {
                    self.print_html.push_str(&String::from_utf8_lossy(&before));
                }
                self.print_html.push_str(&String::from_utf8_lossy(&tag));
                if !after.is_empty() {
                    self.print_html.push_str(&String::from_utf8_lossy(&after));
                }
            } else {
                out.extend_from_slice(&before);
                out.extend_from_slice(&tag);
                out.extend_from_slice(&after);
            }
            return Ok(true);
        }
        let mut combined = Vec::with_capacity(before.len() + tag.len() + after.len());
        combined.extend_from_slice(&before);
        combined.extend_from_slice(&tag);
        combined.extend_from_slice(&after);
        let tag = string(
            apply_filters(
                ctx,
                "script_loader_tag",
                Value::String(combined),
                &[text(handle), text(&src)],
            ),
            "script_loader_tag",
        )?;
        if self.do_concat {
            self.print_html.push_str(&tag);
        } else {
            out.extend(tag.into_bytes());
        }
        Ok(true)
    }

    /// `WP_Scripts::print_translations()` for JED JSON files in `languages_dir`.
    fn print_translations_tag<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        handle: &str,
        textdomain: Option<&str>,
        raw_src: Option<&str>,
    ) -> Result<Vec<u8>, ScriptError> {
        let Some(domain) = textdomain.filter(|d| !d.is_empty()) else {
            return Ok(Vec::new());
        };
        if self.locale.is_empty() || self.locale == "en_US" {
            return Ok(Vec::new());
        }
        let Some(lang_dir) = &self.languages_dir else {
            return Ok(Vec::new());
        };
        let Some(raw_src) = raw_src.filter(|s| !s.is_empty()) else {
            return Ok(Vec::new());
        };
        let stripped = raw_src
            .strip_prefix(self.base_url.as_str())
            .unwrap_or(raw_src);
        let relative = stripped.trim_start_matches('/');
        let file_base = if domain == "default" {
            self.locale.clone()
        } else {
            format!("{domain}-{}", self.locale)
        };
        let json_translations =
            load_jed_translations_cached(lang_dir, &file_base, handle, relative);
        let Some(json_translations) = json_translations else {
            return Ok(Vec::new());
        };
        let source_url = rawurlencode(&format!("{handle}-js-translations"));
        let js = format!(
            "( function( domain, translations ) {{\n\tvar localeData = translations.locale_data[ domain ] || translations.locale_data.messages;\n\tlocaleData[\"\"].domain = domain;\n\twp.i18n.setLocaleData( localeData, domain );\n}} )( \"{domain}\", {json_translations} );\n//# sourceURL={source_url}"
        );
        wp_get_inline_script_tag(
            ctx,
            &js,
            vec![("id".into(), text(&format!("{handle}-js-translations")))],
        )
    }

    /// WP_Styles::print_inline_style( $handle, false ).
    fn inline_style(&self, handle: &str) -> Option<String> {
        let d = self.get(handle)?;
        if d.after.is_empty() {
            return None;
        }
        let total_len: usize = d.after.iter().map(|s| s.len() + 1).sum::<usize>() + 48;
        let mut out = String::with_capacity(total_len);
        for (i, part) in d.after.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(part);
        }
        if !self.do_concat {
            out.push_str("\n/*# sourceURL=");
            out.push_str(&rawurlencode(&format!("{handle}-inline-css")));
            out.push_str(" */");
        }
        Some(out)
    }

    /// WP_Styles::do_item.
    fn do_style<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        handle: &str,
        out: &mut Vec<u8>,
    ) -> Result<bool, ScriptError> {
        let (obj_bool_src, obj_src, obj_ver, obj_media) = {
            let obj = self.get(handle).expect("registered handle");
            (
                obj.bool_src.clone(),
                obj.src.clone(),
                obj.ver.clone(),
                obj.media.clone(),
            )
        };
        let inline_style = self.inline_style(handle);
        let inline_style_tag = match &inline_style {
            Some(css) => {
                if css.to_ascii_lowercase().contains("</style") {
                    return unsupported("inline styles containing a style closer");
                }
                format!("<style id=\"{handle}-inline-css\">\n{css}\n</style>\n")
            }
            None => String::new(),
        };
        if self.do_concat
            && obj_bool_src.is_none()
            && let Some(src) = obj_src.as_ref().filter(|src| self.in_default_dir(src))
        {
            let _ = src;
            self.concat.push_str(handle);
            self.concat.push(',');
            if let Some(css) = inline_style {
                self.print_code.push_str(&css);
            }
            return Ok(true);
        }
        let href = match (&obj_bool_src, &obj_src) {
            (Some(url), _) => url.clone(),
            (None, Some(src)) if !src.is_empty() => {
                let mut src = src.clone();
                let absolute = src.starts_with("//")
                    || src.starts_with("http://")
                    || src.starts_with("https://")
                    || (!self.content_url.is_empty() && src.starts_with(self.content_url.as_str()));
                if !absolute {
                    src = format!("{}{}", self.base_url, src);
                }
                let ver_to_add = match &obj_ver {
                    Ver::Default => self.default_version.as_str(),
                    Ver::Null => "",
                    Ver::Text(v) if v.is_empty() => self.default_version.as_str(),
                    Ver::Text(v) => v.as_str(),
                };
                if !ver_to_add.is_empty() {
                    let fragment = src.find('#').map(|at| src.split_off(at));
                    src.push(if src.contains('?') { '&' } else { '?' });
                    src.push_str("ver=");
                    src.push_str(&rawurlencode(ver_to_add));
                    if let Some(fragment) = fragment {
                        src.push_str(&fragment);
                    }
                }
                let filtered = apply_filters(ctx, "style_loader_src", text(&src), &[text(handle)]);
                string(filtered, "style_loader_src")?
            }
            _ => {
                if !inline_style_tag.is_empty() {
                    if self.do_concat {
                        self.print_html.push_str(&inline_style_tag);
                    } else {
                        out.extend(inline_style_tag.as_bytes());
                    }
                }
                return Ok(true);
            }
        };
        let href = wprs_formatting::url::esc_url(ctx, text(&href), Value::Null, text("display"))
            .map_err(|e| ScriptError(e.to_string()))?;
        let href = string(href, "esc_url")?;
        if href.is_empty() {
            return Ok(true);
        }
        if self.text_direction == "rtl" {
            return unsupported("right-to-left style link tags");
        }
        let media = obj_media.unwrap_or_else(|| "all".into());
        let attr = |ctx: &mut C, value: &str| -> Result<String, ScriptError> {
            let escaped = wprs_formatting::escaping::esc_attr(ctx, value.as_bytes()).map_err(
                |e| match e {
                    wprs_formatting::escaping::EscapeError::Unsupported(part) => {
                        ScriptError(part.into())
                    }
                    wprs_formatting::escaping::EscapeError::Context(_) => {
                        ScriptError("esc_attr option lookup".into())
                    }
                },
            )?;
            string(escaped, "esc_attr")
        };
        let tag = format!(
            "<link rel='stylesheet' id='{}-css' href='{href}' media='{}' />\n",
            attr(ctx, handle)?,
            attr(ctx, &media)?
        );
        let tag = string(
            apply_filters(
                ctx,
                "style_loader_tag",
                text(&tag),
                &[text(handle), text(&href), text(&media)],
            ),
            "style_loader_tag",
        )?;
        if self.do_concat {
            self.print_html.push_str(&tag);
            self.print_html.push_str(&inline_style_tag);
        } else {
            out.extend(tag.as_bytes());
            out.extend(inline_style_tag.as_bytes());
        }
        Ok(true)
    }

    /// `WP_Scripts::get_src( $handle )` / `WP_Styles::get_src( $handle )` (`@since 7.2.0`).
    ///
    /// Returns the unescaped URL after `script_loader_src` / `style_loader_src`,
    /// or an empty string when the handle is not registered, has no source of its
    /// own, or was filtered away.
    pub fn get_src<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        handle: &str,
    ) -> Result<String, ScriptError> {
        let Some(obj) = self.get(handle) else {
            return Ok(String::new());
        };
        let filter_name = match self.kind {
            Kind::Scripts => "script_loader_src",
            Kind::Styles => "style_loader_src",
        };
        let mut src = match (self.kind, &obj.bool_src, &obj.src) {
            (Kind::Styles, Some(url), _) => return Ok(url.clone()),
            (_, _, Some(s)) if !s.is_empty() => s.clone(),
            _ => return Ok(String::new()),
        };
        let absolute = src.starts_with("//")
            || src.starts_with("http://")
            || src.starts_with("https://")
            || (!self.content_url.is_empty() && src.starts_with(self.content_url.as_str()));
        if !absolute {
            src = format!("{}{}", self.base_url, src);
        }
        let ver_to_add = match &obj.ver {
            Ver::Default => self.default_version.as_str(),
            Ver::Null => "",
            Ver::Text(v) if v.is_empty() => self.default_version.as_str(),
            Ver::Text(v) => v.as_str(),
        };
        if !ver_to_add.is_empty() {
            let fragment = src.find('#').map(|at| src.split_off(at));
            src.push(if src.contains('?') { '&' } else { '?' });
            src.push_str("ver=");
            src.push_str(&rawurlencode(ver_to_add));
            if let Some(fragment) = fragment {
                src.push_str(&fragment);
            }
        }
        let filtered = apply_filters(ctx, filter_name, text(&src), &[text(handle)]);
        string(filtered, filter_name)
    }

    /// _print_scripts.
    fn print_scripts<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        settings: &ConcatSettings,
        out: &mut Vec<u8>,
    ) -> Result<(), ScriptError> {
        let zip = u8::from(settings.compress_scripts);
        let concat = self.concat.trim_matches([',', ' ']).to_string();
        if !concat.is_empty() {
            if !self.print_code.is_empty() {
                let code = format!(
                    "{}\n//# sourceURL={}",
                    self.print_code,
                    rawurlencode(&format!("js-inline-concat-{concat}"))
                );
                out.extend(wp_get_inline_script_tag(ctx, &code, Vec::new())?);
            }
            let src = format!(
                "{}/wp-admin/load-scripts.php?c={zip}{}&ver={}",
                self.base_url,
                chunks(&concat),
                self.default_version
            );
            out.extend(wp_get_script_tag(ctx, vec![("src".into(), text(&src))])?);
        }
        out.extend(self.print_html.as_bytes());
        Ok(())
    }

    /// _print_styles.
    fn print_styles<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        settings: &ConcatSettings,
        out: &mut Vec<u8>,
    ) -> Result<(), ScriptError> {
        let zip = u8::from(settings.compress_css);
        let concat = self.concat.trim_matches([',', ' ']).to_string();
        if !concat.is_empty() {
            let href = format!(
                "{}/wp-admin/load-styles.php?c={zip}&dir={}{}&ver={}",
                self.base_url,
                self.text_direction,
                chunks(&concat),
                self.default_version
            );
            let href =
                wprs_formatting::escaping::esc_attr(ctx, href.as_bytes()).map_err(|e| match e {
                    wprs_formatting::escaping::EscapeError::Unsupported(part) => {
                        ScriptError(part.into())
                    }
                    wprs_formatting::escaping::EscapeError::Context(_) => {
                        ScriptError("esc_attr option lookup".into())
                    }
                })?;
            out.extend(b"<link rel='stylesheet' href='");
            out.extend(string(href, "attribute_escape")?.into_bytes());
            out.extend(b"' media='all' />\n");
            if !self.print_code.is_empty() {
                if self.print_code.to_ascii_lowercase().contains("</style") {
                    return unsupported("inline styles containing a style closer");
                }
                out.extend(
                    format!(
                        "<style>\n{}\n/*# sourceURL={} */\n</style>\n",
                        self.print_code,
                        rawurlencode(&format!("css-inline-concat-{concat}"))
                    )
                    .as_bytes(),
                );
            }
        }
        out.extend(self.print_html.as_bytes());
        Ok(())
    }
}

/// `str_split( $concat, 128 )` joined as load[chunk_N] query arguments.
fn chunks(concat: &str) -> String {
    concat
        .as_bytes()
        .chunks(128)
        .enumerate()
        .map(|(key, chunk)| format!("&load%5Bchunk_{key}%5D={}", String::from_utf8_lossy(chunk)))
        .collect()
}

pub fn rawurlencode(value: &str) -> String {
    String::from_utf8_lossy(&wprs_formatting::query_arg::rawurlencode(value.as_bytes()))
        .into_owned()
}

/// html_entity_decode( $value, ENT_QUOTES, 'UTF-8' ) (HTML 4.01 table):
/// numeric references and the named entities core strings use; other
/// named references refuse.
pub fn html_entity_decode(value: &str) -> Result<String, ScriptError> {
    if !value.contains('&') {
        return Ok(value.into());
    }
    const NAMED: &[(&str, char)] = &[
        ("amp", '&'),
        ("lt", '<'),
        ("gt", '>'),
        ("quot", '"'),
        ("nbsp", '\u{a0}'),
        ("hellip", '\u{2026}'),
        ("ndash", '\u{2013}'),
        ("mdash", '\u{2014}'),
        ("lsquo", '\u{2018}'),
        ("rsquo", '\u{2019}'),
        ("ldquo", '\u{201c}'),
        ("rdquo", '\u{201d}'),
        ("laquo", '\u{ab}'),
        ("raquo", '\u{bb}'),
        ("larr", '\u{2190}'),
        ("rarr", '\u{2192}'),
        ("copy", '\u{a9}'),
        ("reg", '\u{ae}'),
        ("trade", '\u{2122}'),
    ];
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest[1..].find(';').map(|i| i + 1) else {
            out.push_str(rest);
            return Ok(out);
        };
        let name = &rest[1..end];
        let decoded = if let Some(number) = name.strip_prefix('#') {
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) if !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()) => {
                    u32::from_str_radix(hex, 16).ok()
                }
                None if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) => {
                    number.parse::<u32>().ok()
                }
                _ => None,
            };
            match code {
                // ENT_HTML401 decodes ' only through the numeric form.
                Some(code) if code != 0 && !(0x80..=0x9f).contains(&code) => {
                    match char::from_u32(code) {
                        Some(c) => Some(c),
                        None => return unsupported("numeric references outside Unicode scalars"),
                    }
                }
                Some(_) => return unsupported("numeric references to control code points"),
                None => None,
            }
        } else if name.chars().all(|c| c.is_ascii_alphanumeric()) && !name.is_empty() {
            match NAMED.iter().find(|(n, _)| *n == name) {
                Some((_, c)) => Some(*c),
                None => return unsupported("named entity decoding beyond the core table"),
            }
        } else {
            None
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// json_encode string with JSON_HEX_TAG | JSON_UNESCAPED_SLASHES.
pub fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003C"),
            '>' => out.push_str("\\u003E"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if c.is_ascii() => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
    out
}

fn json_value(value: &L10n) -> String {
    match value {
        L10n::Text(s) => json_string(s),
        L10n::Map(entries) => {
            let body: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}:{}", json_string(k), json_value(v)))
                .collect();
            format!("{{{}}}", body.join(","))
        }
    }
}

fn attributes_value(attributes: &[(String, Value)]) -> Value {
    let mut array = PhpArray::new();
    for (name, value) in attributes {
        array.insert(Key::from_bytes(name.as_bytes().to_vec()), value.clone());
    }
    Value::Array(array)
}

/// Builds `<script …></script>` through the tag processor, as both
/// wp_get_script_tag and wp_get_inline_script_tag do.
fn script_tag<C: ScriptsContext>(
    ctx: &mut C,
    attributes: Value,
    hook: &str,
) -> Result<TagProcessor, ScriptError> {
    let Value::Array(attributes) = attributes else {
        return unsupported(format!("non-array {hook} filter results"));
    };
    let mut processor = TagProcessor::new(b"<script></script>".to_vec());
    processor.next_tag(None);
    for (key, value) in attributes.iter() {
        let name = match key {
            Key::String(name) => name.clone(),
            Key::Int(i) => i.to_string().into_bytes(),
        };
        if processor.get_attribute(&name).is_some() {
            continue;
        }
        let value = match value {
            Value::Null | Value::Bool(true) => AttributeValue::Bool(true),
            Value::Bool(false) => AttributeValue::Bool(false),
            Value::String(s) => AttributeValue::Text(s.clone()),
            _ => return unsupported("non-string script attribute values"),
        };
        wprs_formatting::html_api::set_attribute(ctx, &mut processor, &name, value)
            .map_err(|e| ScriptError(e.to_string()))?;
    }
    Ok(processor)
}

/// Cached JED JSON translation lookup keyed by `(lang_dir, file_base, handle, relative_src)`.
fn load_jed_translations_cached(
    lang_dir: &std::path::Path,
    file_base: &str,
    handle: &str,
    relative: &str,
) -> Option<Arc<str>> {
    type JedKey = (PathBuf, String, String, String);
    static JED_CACHE: OnceLock<RwLock<HashMap<JedKey, Option<Arc<str>>>>> = OnceLock::new();
    let cache = JED_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    let key = (
        lang_dir.to_path_buf(),
        file_base.to_owned(),
        handle.to_owned(),
        relative.to_owned(),
    );
    if let Ok(guard) = cache.read()
        && let Some(hit) = guard.get(&key)
    {
        return hit.clone();
    }
    let unmin = relative
        .strip_suffix(".min.js")
        .map(|stem| format!("{stem}.js"))
        .unwrap_or_else(|| relative.to_owned());
    let handle_path = lang_dir.join(format!("{file_base}-{handle}.json"));
    let md5_hex = wprs_php::functions::md5_hex(unmin.as_bytes());
    let md5_path = lang_dir.join(format!("{file_base}-{md5_hex}.json"));
    let loaded = std::fs::read_to_string(&handle_path)
        .or_else(|_| std::fs::read_to_string(&md5_path))
        .ok()
        .map(Arc::<str>::from);
    if let Ok(mut guard) = cache.write() {
        if guard.len() > 2048 {
            guard.clear();
        }
        guard.insert(key, loaded.clone());
    }
    loaded
}

#[inline]
fn is_plain_attr_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

#[inline]
fn is_plain_attr_value(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|&b| (0x20..0x7f).contains(&b) && !matches!(b, b'"' | b'\'' | b'&' | b'<' | b'>'))
}

#[inline]
fn is_plain_src_url(bytes: &[u8]) -> bool {
    (bytes.starts_with(b"http://") || bytes.starts_with(b"https://") || bytes.starts_with(b"/"))
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b"-._~:/?#@!()*+,;=%".contains(&b))
}

/// Fast-path `<script ...>` opener when attributes are unhooked and plain ASCII
/// without entities/quotes/duplicates (matching `TagProcessor::set_attribute` byte-for-byte).
fn try_fast_script_open(attributes: &[(String, Value)], out: &mut Vec<u8>) -> bool {
    // Refuse duplicate attribute names (case-insensitive) or `type` attribute
    // (which can alter `<script>` modifiable text escaping rules).
    for (i, (name, value)) in attributes.iter().enumerate() {
        if !is_plain_attr_name(name) || name == "type" {
            return false;
        }
        if attributes[..i].iter().any(|(prev, _)| prev == name) {
            return false;
        }
        match value {
            Value::String(s) if name == "src" && is_plain_src_url(s) => {}
            Value::String(s) if name != "src" && is_plain_attr_value(s) => {}
            Value::Bool(true) | Value::Null | Value::Bool(false) => {}
            _ => return false,
        }
    }
    out.extend_from_slice(b"<script");
    // Match WP_HTML_Tag_Processor's alphabetical order for newly added attributes.
    let emit = |name: &str, value: &Value, out: &mut Vec<u8>| match value {
        Value::Bool(false) => {}
        Value::Bool(true) | Value::Null => {
            out.push(b' ');
            out.extend_from_slice(name.as_bytes());
        }
        Value::String(s) => {
            out.push(b' ');
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(b"=\"");
            out.extend_from_slice(s);
            out.push(b'"');
        }
        _ => unreachable!(),
    };
    match attributes.len() {
        0 => {}
        1 => emit(&attributes[0].0, &attributes[0].1, out),
        2 => {
            if attributes[0].0 <= attributes[1].0 {
                emit(&attributes[0].0, &attributes[0].1, out);
                emit(&attributes[1].0, &attributes[1].1, out);
            } else {
                emit(&attributes[1].0, &attributes[1].1, out);
                emit(&attributes[0].0, &attributes[0].1, out);
            }
        }
        _ => {
            let mut order: Vec<usize> = (0..attributes.len()).collect();
            order.sort_by(|&a, &b| attributes[a].0.cmp(&attributes[b].0));
            for i in order {
                emit(&attributes[i].0, &attributes[i].1, out);
            }
        }
    }
    out.push(b'>');
    true
}

/// wp_get_script_tag.
pub fn wp_get_script_tag<C: ScriptsContext>(
    ctx: &mut C,
    attributes: Vec<(String, Value)>,
) -> Result<Vec<u8>, ScriptError> {
    if !ctx
        .hooks()
        .has("wp_script_attributes", None, None)
        .to_bool()
        && !ctx.hooks().has("attribute_escape", None, None).to_bool()
        && !ctx.hooks().has("clean_url", None, None).to_bool()
    {
        let mut html = Vec::with_capacity(128);
        if try_fast_script_open(&attributes, &mut html) {
            html.extend_from_slice(b"</script>\n");
            return Ok(html);
        }
    }
    let attributes = apply_filters(
        ctx,
        "wp_script_attributes",
        attributes_value(&attributes),
        &[],
    );
    let mut processor = script_tag(ctx, attributes, "wp_script_attributes")?;
    let mut html = processor.get_updated_html();
    html.push(b'\n');
    Ok(html)
}

/// wp_get_inline_script_tag( $data, $attributes ): the text goes in through
/// WP_HTML_Tag_Processor::set_modifiable_text(), which applies the script
/// type's escaping (and refuses data it cannot hold).
pub fn wp_get_inline_script_tag<C: ScriptsContext>(
    ctx: &mut C,
    data: &str,
    attributes: Vec<(String, Value)>,
) -> Result<Vec<u8>, ScriptError> {
    let trimmed = data.trim_matches(['\n', '\r', ' ']);
    if !ctx
        .hooks()
        .has("wp_inline_script_attributes", None, None)
        .to_bool()
        && !ctx.hooks().has("attribute_escape", None, None).to_bool()
        && !ctx.hooks().has("clean_url", None, None).to_bool()
        && !trimmed.as_bytes().contains(&b'<')
    {
        let mut html = Vec::with_capacity(trimmed.len() + 64);
        if try_fast_script_open(&attributes, &mut html) {
            html.push(b'\n');
            html.extend_from_slice(trimmed.as_bytes());
            html.extend_from_slice(b"\n</script>\n");
            return Ok(html);
        }
    }
    let data = format!("\n{trimmed}\n");
    let attributes = apply_filters(
        ctx,
        "wp_inline_script_attributes",
        attributes_value(&attributes),
        &[text(&data)],
    );
    let mut processor = script_tag(ctx, attributes, "wp_inline_script_attributes")?;
    if !processor.set_modifiable_text(data.as_bytes()) {
        return Ok(Vec::new());
    }
    let mut html = processor.get_updated_html();
    html.push(b'\n');
    Ok(html)
}

/// wp_get_script_polyfill( $scripts, $tests ): `( test ) || document.write(
/// '<script src="..."></scr' + 'ipt>' );` for each registered handle.
pub fn wp_get_script_polyfill<C: ScriptsContext>(
    ctx: &mut C,
    scripts: &Dependencies,
    tests: &[(String, String)],
) -> Result<String, ScriptError> {
    let mut polyfill = String::new();
    for (test, handle) in tests {
        let Some(registered) = scripts.get(handle) else {
            continue;
        };
        let mut src = registered.src.clone().unwrap_or_default();
        let absolute = src.starts_with("//")
            || src.starts_with("http://")
            || src.starts_with("https://")
            || (!scripts.content_url.is_empty() && src.starts_with(scripts.content_url.as_str()));
        if !absolute {
            src = format!("{}{}", scripts.base_url, src);
        }
        // ! empty( $ver ): false, null, '' and '0' are empty.
        if let Ver::Text(ver) = &registered.ver
            && !ver.is_empty()
            && ver != "0"
        {
            let args = vec![(b"ver".to_vec(), text(ver))];
            let with_ver = wprs_formatting::query_arg::add_query_arg(ctx, &args, src.as_bytes())
                .map_err(|e| ScriptError(e.0.to_string()))?;
            src = String::from_utf8_lossy(&with_ver).into_owned();
        }
        let filtered = apply_filters(ctx, "script_loader_src", text(&src), &[text(handle)]);
        let escaped = wprs_formatting::url::esc_url(ctx, filtered, Value::Null, text("display"))
            .map_err(|e| ScriptError(e.to_string()))?;
        let escaped = string(escaped, "esc_url")?;
        if escaped.is_empty() {
            continue;
        }
        polyfill.push_str(&format!(
            "( {test} ) || document.write( '<script src=\"{escaped}\"></scr' + 'ipt>' );"
        ));
    }
    Ok(polyfill)
}

/// wp_remove_surrounding_empty_script_tags for well-formed input.
pub fn wp_remove_surrounding_empty_script_tags(contents: &str) -> Result<String, ScriptError> {
    let contents = contents.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0B']);
    let (opener, closer) = ("<SCRIPT>", "</SCRIPT>");
    if contents.len() > opener.len() + closer.len()
        && contents[..opener.len()].eq_ignore_ascii_case(opener)
        && contents[contents.len() - closer.len()..].eq_ignore_ascii_case(closer)
    {
        return Ok(contents[opener.len()..contents.len() - closer.len()].into());
    }
    unsupported("wp_remove_surrounding_empty_script_tags misuse")
}

/// The `$concatenate_scripts`, `$compress_scripts` and `$compress_css` globals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConcatSettings {
    pub concatenate_scripts: bool,
    pub compress_scripts: bool,
    pub compress_css: bool,
}

/// `script_concat_settings()` (`@deprecated 7.2.0`).
///
/// Since WordPress 7.2.0, scripts and styles are no longer concatenated, and
/// `$concatenate_scripts`, `$compress_scripts`, and `$compress_css` all default
/// to `false` (PHP compression of scripts and styles was removed in 4.9.9).
pub fn script_concat_settings<C: ScriptsContext>(
    _ctx: &mut C,
    _concatenate: bool,
) -> Result<ConcatSettings, ScriptError> {
    Ok(ConcatSettings {
        concatenate_scripts: false,
        compress_scripts: false,
        compress_css: false,
    })
}

fn filter_true<C: ScriptsContext>(ctx: &mut C, hook: &str) -> bool {
    apply_filters(ctx, hook, Value::Bool(true), &[]).to_bool()
}

/// print_admin_styles.
pub fn print_admin_styles<C: ScriptsContext>(
    ctx: &mut C,
    styles: &mut Dependencies,
    settings: &ConcatSettings,
    out: &mut Vec<u8>,
) -> Result<(), ScriptError> {
    styles.do_concat = settings.concatenate_scripts;
    styles.do_items(ctx, None, settings, out)?;
    if filter_true(ctx, "print_admin_styles") {
        styles.print_styles(ctx, settings, out)?;
    }
    styles.reset();
    Ok(())
}

/// print_late_styles.
pub fn print_late_styles<C: ScriptsContext>(
    ctx: &mut C,
    styles: &mut Dependencies,
    settings: &ConcatSettings,
    out: &mut Vec<u8>,
) -> Result<(), ScriptError> {
    styles.do_concat = settings.concatenate_scripts;
    styles.do_items(ctx, Some(1), settings, out)?;
    if filter_true(ctx, "print_late_styles") {
        styles.print_styles(ctx, settings, out)?;
    }
    styles.reset();
    Ok(())
}

/// wp_print_head_scripts / print_head_scripts.
pub fn wp_print_head_scripts<C: ScriptsContext>(
    ctx: &mut C,
    scripts: &mut Dependencies,
    settings: &ConcatSettings,
    out: &mut Vec<u8>,
) -> Result<(), ScriptError> {
    if ctx.hooks().did_action("wp_print_scripts") == 0 {
        do_action(ctx, "wp_print_scripts", &[]);
    }
    scripts.do_concat = settings.concatenate_scripts;
    scripts.do_items(ctx, Some(0), settings, out)?;
    if filter_true(ctx, "print_head_scripts") {
        scripts.print_scripts(ctx, settings, out)?;
    }
    scripts.reset();
    Ok(())
}

/// print_footer_scripts.
pub fn print_footer_scripts<C: ScriptsContext>(
    ctx: &mut C,
    scripts: &mut Dependencies,
    settings: &ConcatSettings,
    out: &mut Vec<u8>,
) -> Result<(), ScriptError> {
    scripts.do_concat = settings.concatenate_scripts;
    scripts.do_items(ctx, Some(1), settings, out)?;
    if filter_true(ctx, "print_footer_scripts") {
        scripts.print_scripts(ctx, settings, out)?;
    }
    scripts.reset();
    Ok(())
}

/// wp_print_scripts( $handles ) / wp_print_styles( $handles ) with explicit
/// handles, outside the admin and login screens: the $concatenate_scripts
/// global is unset, so every group prints without concatenation.
pub fn print_handles<C: ScriptsContext>(
    ctx: &mut C,
    items: &mut Dependencies,
    handles: &[&str],
    out: &mut Vec<u8>,
) -> Result<(), ScriptError> {
    for handle in handles {
        items.enqueue(handle)?;
    }
    let settings = ConcatSettings {
        concatenate_scripts: false,
        compress_scripts: false,
        compress_css: false,
    };
    items.do_concat = false;
    items.do_items(ctx, None, &settings, out)
}

/// wp_print_footer_scripts: the wp_print_footer_scripts action, whose only
/// core callback is _wp_footer_scripts (late styles, then footer scripts).
pub fn wp_print_footer_scripts<C: ScriptsContext>(
    ctx: &mut C,
    scripts: &mut Dependencies,
    styles: &mut Dependencies,
    settings: &ConcatSettings,
    out: &mut Vec<u8>,
) -> Result<(), ScriptError> {
    if ctx
        .hooks()
        .has("wp_print_footer_scripts", None, None)
        .to_bool()
    {
        return unsupported("wp_print_footer_scripts callbacks");
    }
    print_late_styles(ctx, styles, settings, out)?;
    print_footer_scripts(ctx, scripts, settings, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_strings_follow_php_flags() {
        assert_eq!(
            json_string("a/b<c>\"é"),
            "\"a/b\\u003Cc\\u003E\\\"\\u00e9\""
        );
    }

    #[test]
    fn empty_script_tags_are_removed() {
        assert_eq!(
            wp_remove_surrounding_empty_script_tags("\t<script>a</script>\n").unwrap(),
            "a"
        );
    }

    #[test]
    fn fast_script_open_sorts_attributes_alphabetically() {
        let mut out = Vec::new();
        let attrs = vec![
            ("src".into(), text("http://example.org/a.js")),
            ("id".into(), text("a-js")),
        ];
        assert!(try_fast_script_open(&attrs, &mut out));
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "<script id=\"a-js\" src=\"http://example.org/a.js\">"
        );
    }

    struct MockScriptsCtx {
        hooks: wprs_hooks::Hooks<Self>,
        cache: wprs_cache::ObjectCache,
        entities: wprs_formatting::entities::EntityTables,
        utf8_charset: Option<bool>,
        protocols: wprs_formatting::protocols::ProtocolState,
    }

    impl MockScriptsCtx {
        fn new() -> Self {
            Self {
                hooks: wprs_hooks::Hooks::default(),
                cache: wprs_cache::ObjectCache::default(),
                entities: wprs_formatting::entities::EntityTables::default(),
                utf8_charset: Some(true),
                protocols: wprs_formatting::protocols::ProtocolState::default(),
            }
        }
    }

    impl wprs_hooks::HookContext for MockScriptsCtx {
        fn hooks(&mut self) -> &mut wprs_hooks::Hooks<Self> {
            &mut self.hooks
        }
    }

    impl wprs_formatting::utf8::Utf8Context for MockScriptsCtx {
        type Error = ();
        fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
            &mut self.utf8_charset
        }
        fn blog_charset(&mut self) -> Result<Value, Self::Error> {
            Ok(text("UTF-8"))
        }
    }

    impl wprs_formatting::escaping::EscapeContext for MockScriptsCtx {
        fn entity_tables(&self) -> &wprs_formatting::entities::EntityTables {
            &self.entities
        }
    }

    impl wprs_formatting::protocols::ProtocolContext for MockScriptsCtx {
        fn protocol_state(&mut self) -> &mut wprs_formatting::protocols::ProtocolState {
            &mut self.protocols
        }
    }

    impl wprs_formatting::url::UrlContext for MockScriptsCtx {
        fn url_entity_tables(&self) -> &wprs_formatting::entities::EntityTables {
            &self.entities
        }
    }

    impl wprs_options::OptionsContext for MockScriptsCtx {
        fn cache(&mut self) -> &mut wprs_cache::ObjectCache {
            &mut self.cache
        }
        fn option_flags(&self) -> wprs_options::Flags {
            wprs_options::Flags::default()
        }
        fn option_rows(
            &mut self,
            _autoload: Option<&[Vec<u8>]>,
        ) -> Result<wprs_options::Rows, wprs_options::OptionError> {
            Ok(vec![(b"blog_charset".to_vec(), b"UTF-8".to_vec())])
        }
        fn option_rows_named(
            &mut self,
            _names: &[Vec<u8>],
        ) -> Result<wprs_options::Rows, wprs_options::OptionError> {
            Ok(Vec::new())
        }
        fn option_value(
            &mut self,
            name: &[u8],
        ) -> Result<Option<Vec<u8>>, wprs_options::OptionError> {
            if name == b"blog_charset" {
                Ok(Some(b"UTF-8".to_vec()))
            } else {
                Ok(None)
            }
        }
    }

    fn make_wp_deps(kind: deps::DepsKind, base_url: &str, default_version: &str) -> deps::WpDeps {
        let mut d = deps::WpDeps::new(kind);
        d.base_url = text(base_url);
        d.default_version = text(default_version);
        d
    }

    #[test]
    fn script_concat_settings_defaults_all_false_in_wp_7_2() {
        let mut ctx = MockScriptsCtx::new();
        let settings = script_concat_settings(&mut ctx, true).unwrap();
        assert!(!settings.concatenate_scripts);
        assert!(!settings.compress_scripts);
        assert!(!settings.compress_css);
    }

    #[test]
    fn wp_deps_get_src_and_get_rtl_src_match_wp_7_2() {
        let mut ctx = MockScriptsCtx::new();

        // Scripts get_src
        let mut scripts = make_wp_deps(deps::DepsKind::Scripts, "https://example.org", "7.2");
        scripts.add(
            "app",
            text("/wp-includes/js/app.min.js#frag"),
            Value::Array(PhpArray::new()),
            Value::Bool(false),
            Value::Null,
        );
        scripts.add(
            "alias",
            Value::Bool(false),
            Value::Array(PhpArray::new()),
            Value::Null,
            Value::Null,
        );
        assert_eq!(
            String::from_utf8(scripts.get_src(&mut ctx, "app").unwrap()).unwrap(),
            "https://example.org/wp-includes/js/app.min.js?ver=7.2#frag"
        );
        assert!(scripts.get_src(&mut ctx, "alias").unwrap().is_empty());
        assert!(scripts.get_src(&mut ctx, "missing").unwrap().is_empty());

        // Styles get_src & get_rtl_src
        let mut styles = make_wp_deps(deps::DepsKind::Styles, "https://example.org", "7.2");
        styles.add(
            "admin",
            text("/wp-admin/css/admin.min.css"),
            Value::Array(PhpArray::new()),
            Value::Bool(false),
            Value::Null,
        );
        styles.add_data("admin", &text("rtl"), text("replace"));
        styles.add_data("admin", &text("suffix"), text(".min"));

        styles.add(
            "custom-rtl",
            text("/wp-admin/css/custom.css"),
            Value::Array(PhpArray::new()),
            text("1.0"),
            Value::Null,
        );
        styles.add_data(
            "custom-rtl",
            &text("rtl"),
            text("/wp-admin/css/custom-custom-rtl.css"),
        );

        assert_eq!(
            String::from_utf8(styles.get_src(&mut ctx, "admin").unwrap()).unwrap(),
            "https://example.org/wp-admin/css/admin.min.css?ver=7.2"
        );
        // LTR returns None for get_rtl_src.
        assert_eq!(styles.get_rtl_src(&mut ctx, "admin").unwrap(), None);

        // RTL resolves suffix replacement and custom URL.
        styles.text_direction = "rtl".to_string();
        assert_eq!(
            String::from_utf8(styles.get_rtl_src(&mut ctx, "admin").unwrap().unwrap()).unwrap(),
            "https://example.org/wp-admin/css/admin-rtl.min.css?ver=7.2"
        );
        assert_eq!(
            String::from_utf8(styles.get_rtl_src(&mut ctx, "custom-rtl").unwrap().unwrap())
                .unwrap(),
            "https://example.org/wp-admin/css/custom-custom-rtl.css?ver=1.0"
        );
        assert_eq!(styles.get_rtl_src(&mut ctx, "missing").unwrap(), None);

        // Dependencies::get_src (lightweight registry)
        let mut light = Dependencies::new(
            Kind::Scripts,
            "https://example.org",
            "7.2",
            &["/wp-includes/js/"],
        );
        light.add(Dependency::new(
            "foo",
            Some("/wp-includes/js/foo.js#top"),
            &[],
            Ver::Default,
            false,
        ));
        light.add(Dependency::new("alias", None, &["foo"], Ver::Null, false));
        assert_eq!(
            light.get_src(&mut ctx, "foo").unwrap(),
            "https://example.org/wp-includes/js/foo.js?ver=7.2#top"
        );
        assert_eq!(light.get_src(&mut ctx, "alias").unwrap(), "");
        assert_eq!(light.get_src(&mut ctx, "missing").unwrap(), "");
    }

    #[test]
    fn script_modules_loadable_ids_and_missing_script_deps_match_wp_7_2() {
        let mut ctx = MockScriptsCtx::new();
        let mut mods = module_registry::WpScriptModules::new();
        let empty = Value::Array(PhpArray::new());
        mods.register(
            "@wordpress/dep-a",
            "https://example.org/dep-a.js",
            &empty,
            text("1.0"),
            &empty,
        );
        let mut enqueued_deps = PhpArray::new();
        enqueued_deps.insert(Key::Int(0), text("@wordpress/dep-a"));
        mods.register(
            "@wordpress/enqueued",
            "https://example.org/enqueued.js",
            &Value::Array(enqueued_deps),
            text("1.0"),
            &empty,
        );
        mods.register(
            "@wordpress/classic-dep",
            "https://example.org/classic-dep.js",
            &empty,
            text("1.0"),
            &empty,
        );
        mods.enqueue(
            "@wordpress/enqueued",
            "",
            &empty,
            Value::Bool(false),
            &empty,
        );

        let mut scripts = make_wp_deps(deps::DepsKind::Scripts, "https://example.org", "7.2");
        scripts.add(
            "wp-upload-media",
            text("/wp-includes/js/dist/upload-media.min.js"),
            Value::Array(PhpArray::new()),
            text("1.0"),
            Value::Int(1),
        );
        let mut mod_deps = PhpArray::new();
        mod_deps.insert(Key::Int(0), text("@wordpress/classic-dep"));
        mod_deps.insert(Key::Int(1), text("@wordpress/unregistered-mod"));
        scripts.add_data(
            "wp-upload-media",
            &text("module_dependencies"),
            Value::Array(mod_deps),
        );
        scripts.enqueue(&["wp-upload-media".into()]);

        // Enqueued modules come first, followed by import map (including classic script module_dependencies).
        let loadable = mods
            .get_loadable_script_module_ids(&mut ctx, Some(&scripts), "7.2")
            .unwrap();
        assert_eq!(loadable[0], "@wordpress/enqueued");
        assert!(loadable.contains(&"@wordpress/dep-a".to_string()));
        assert!(loadable.contains(&"@wordpress/classic-dep".to_string()));
        assert_eq!(
            mods.get_translation_module_ids(&mut ctx, Some(&scripts), "7.2")
                .unwrap(),
            loadable
        );

        // Missing module dependencies on classic scripts are recorded once without duplicate warnings.
        let first = mods.record_missing_script_module_dependencies(&scripts);
        assert_eq!(
            first,
            vec![(
                "wp-upload-media".to_string(),
                vec!["@wordpress/unregistered-mod".to_string()]
            )]
        );
        assert_eq!(
            mods.scripts_with_missing_module_dependencies(),
            &["wp-upload-media".to_string()]
        );
        let second = mods.record_missing_script_module_dependencies(&scripts);
        assert!(second.is_empty());
    }

    #[test]
    fn wp_7_2_script_modules_and_asset_registry_data_valid() {
        // Verify all 42 WP 7.2 script modules loaded from script-modules.json.
        let all_modules = modules::registry();
        assert_eq!(all_modules.len(), 42);
        for required in [
            "@wordpress/block-library/cover/view",
            "@wordpress/block-library/tabs/view",
            "@wordpress/block-library/video/view",
            "@wordpress/core-actions/page",
            "@wordpress/core-actions/post_type_supports",
            "@wordpress/core-actions/wp_block",
            "@wordpress/core-actions/wp_template_part",
            "@wordpress/core-fields/attachment",
            "@wordpress/core-fields/page",
            "@wordpress/core-fields/post_type_supports",
            "@wordpress/core-fields/root_site",
            "@wordpress/core-fields/wp_block",
            "@wordpress/core-fields/wp_template",
            "@wordpress/core-fields/wp_template_part",
            "@wordpress/dashboard-init",
            "@wordpress/video-conversion/loader",
            "@wordpress/video-conversion/worker",
            "@wordpress/vips/loader",
            "@wordpress/vips/worker",
            "@wordpress/widget-primitives",
        ] {
            assert!(
                modules::get(required).is_some(),
                "missing WP 7.2 script module {required}"
            );
        }
        assert!(
            modules::get("@wordpress/block-library/cover/view")
                .unwrap()
                .in_footer
        );
        assert_eq!(
            modules::get("@wordpress/block-library/cover/view")
                .unwrap()
                .fetchpriority,
            "low"
        );
        assert!(
            !modules::get("@wordpress/core-fields/page")
                .unwrap()
                .in_footer
        );

        // Verify asset-registry.json is bumped to 7.2 and registers the 3 new media upload handles.
        let ar: serde_json::Value =
            serde_json::from_str(defaults::ASSET_REGISTRY_JSON).expect("valid asset-registry.json");
        assert_eq!(ar["version"].as_str(), Some("7.2"));
        for handle in [
            "media-upload-pipeline",
            "media-frame-upload",
            "media-new-upload",
        ] {
            assert!(
                ar["scripts"].get(handle).is_some(),
                "missing WP 7.2 script handle {handle}"
            );
        }
    }

    #[test]
    fn prefetch_admin_assets_matches_wp_7_2() {
        let mut ctx = MockScriptsCtx::new();

        // Login screen targeting admin root prefetches login scripts + styles.
        let login = prefetch::PrefetchScreen::Login {
            admin_url: "https://example.org/wp-admin/",
            next_screen: "https://example.org/wp-admin/",
            use_block_editor: true,
        };
        let (_, s_roots, st_roots) = prefetch::resolve_prefetch_roots(&login).unwrap();
        assert_eq!(s_roots, prefetch::LOGIN_SCRIPT_ROOTS);
        assert_eq!(st_roots, prefetch::LOGIN_STYLE_ROOTS);

        // Login targeting post-new.php also includes block editor styles.
        let login_editor = prefetch::PrefetchScreen::Login {
            admin_url: "https://example.org/wp-admin/",
            next_screen: "https://example.org/wp-admin/post-new.php",
            use_block_editor: true,
        };
        let (_, _, ed_styles) = prefetch::resolve_prefetch_roots(&login_editor).unwrap();
        assert!(ed_styles.contains(&"wp-edit-post"));

        // Off-host or non-admin redirect returns None.
        assert!(
            prefetch::resolve_prefetch_roots(&prefetch::PrefetchScreen::Login {
                admin_url: "https://example.org/wp-admin/",
                next_screen: "https://other.org/wp-admin/",
                use_block_editor: true,
            })
            .is_none()
        );
        assert!(
            prefetch::resolve_prefetch_roots(&prefetch::PrefetchScreen::Login {
                admin_url: "https://example.org/wp-admin/",
                next_screen: "https://example.org/about/",
                use_block_editor: true,
            })
            .is_none()
        );

        // Dashboard prefetches only block editor styles (no scripts) when user can edit posts.
        let dash = prefetch::PrefetchScreen::Admin {
            screen_base: "dashboard",
            post_type: "post",
            can_edit_posts: true,
            admin_url: "https://example.org/wp-admin/",
            use_block_editor: true,
        };
        let (_, dash_scripts, dash_styles) = prefetch::resolve_prefetch_roots(&dash).unwrap();
        assert!(dash_scripts.is_empty());
        assert_eq!(dash_styles, prefetch::BLOCK_EDITOR_STYLE_ROOTS);

        // Collect & render with exclusion of current-screen handles and RTL replace.
        let mut scripts = make_wp_deps(deps::DepsKind::Scripts, "https://example.org", "7.2");
        let mut jquery_deps = PhpArray::new();
        jquery_deps.insert(Key::Int(0), text("jquery-core"));
        scripts.add(
            "jquery",
            Value::Bool(false),
            Value::Array(jquery_deps),
            text("3.7.1"),
            Value::Null,
        );
        scripts.add(
            "jquery-core",
            text("/wp-includes/js/jquery/jquery.min.js"),
            Value::Array(PhpArray::new()),
            text("3.7.1"),
            Value::Null,
        );
        scripts.add(
            "utils",
            text("/wp-includes/js/utils.min.js"),
            Value::Array(PhpArray::new()),
            Value::Bool(false),
            Value::Null,
        );
        // Mark `utils` already queued on current screen -> must be excluded from prefetch.
        scripts.enqueue(&["utils".into()]);

        let mut styles = make_wp_deps(deps::DepsKind::Styles, "https://example.org", "7.2");
        styles.text_direction = "rtl".into();
        styles.add(
            "buttons",
            text("/wp-includes/css/buttons.min.css"),
            Value::Array(PhpArray::new()),
            Value::Bool(false),
            Value::Null,
        );
        styles.add_data("buttons", &text("rtl"), text("replace"));
        styles.add_data("buttons", &text("suffix"), text(".min"));

        let res = prefetch::collect_admin_prefetch_resources(
            &mut ctx,
            &scripts,
            &styles,
            &["jquery", "utils"],
            &["buttons"],
        )
        .unwrap();
        assert_eq!(
            res,
            vec![
                prefetch::PrefetchResource {
                    href: "https://example.org/wp-includes/js/jquery/jquery.min.js?ver=3.7.1"
                        .into(),
                    r#as: "script".into(),
                },
                prefetch::PrefetchResource {
                    href: "https://example.org/wp-includes/css/buttons-rtl.min.css?ver=7.2".into(),
                    r#as: "style".into(),
                },
            ]
        );

        let html =
            String::from_utf8(prefetch::render_prefetch_html(&mut ctx, &res).unwrap()).unwrap();
        assert!(html.contains(
            "<link rel='prefetch' href='https://example.org/wp-includes/js/jquery/jquery.min.js?ver=3.7.1' as='script' />"
        ));
        assert!(html.contains(
            "<link rel='prefetch' href='https://example.org/wp-includes/css/buttons-rtl.min.css?ver=7.2' as='style' />"
        ));
        assert!(html.contains("//# sourceURL=wp_prefetch_admin_assets"));
    }

    #[test]
    fn bundled_ipsum_theme_json_and_structure_are_valid() {
        let ipsum_dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../wp-content/themes/ipsum");
        assert!(ipsum_dir.join("style.css").is_file());
        assert!(ipsum_dir.join("style.min.css").is_file());
        assert!(ipsum_dir.join("screenshot.jpg").is_file());

        let style_css = std::fs::read_to_string(ipsum_dir.join("style.css")).unwrap();
        assert!(style_css.contains("Theme Name: Ipsum"));
        assert!(style_css.contains("Requires at least: 7.2"));

        let theme_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(ipsum_dir.join("theme.json")).unwrap())
                .expect("ipsum theme.json must be valid JSON");
        assert_eq!(theme_json["version"].as_u64(), Some(3));

        // Verify all 7 time-of-day color variations parse as valid JSON.
        let color_files = [
            "01-blue-hour.json",
            "02-sunrise.json",
            "03-morning.json",
            "04-high-noon.json",
            "05-golden-hour.json",
            "06-evening.json",
            "07-after-hours.json",
        ];
        for file in color_files {
            let path = ipsum_dir.join("styles/colors").join(file);
            let doc: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
                    .unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", path.display()));
            assert_eq!(doc["version"].as_u64(), Some(3));
        }

        // Verify every JSON under styles/ parses cleanly.
        for subdir in ["blocks", "colors", "typography"] {
            let dir = ipsum_dir.join("styles").join(subdir);
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().and_then(|e| e.to_str()) == Some("json") {
                    let _: serde_json::Value =
                        serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
                            .unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", path.display()));
                }
            }
        }

        // Verify all 57 patterns are static HTML with no remaining PHP tags.
        let mut pattern_count = 0usize;
        for entry in std::fs::read_dir(ipsum_dir.join("patterns")).unwrap() {
            let path = entry.unwrap().path();
            assert_eq!(
                path.extension().and_then(|e| e.to_str()),
                Some("html"),
                "unexpected non-html pattern {}",
                path.display()
            );
            let content = std::fs::read_to_string(&path).unwrap();
            assert!(
                !content.contains("<?php"),
                "leftover PHP in {}",
                path.display()
            );
            pattern_count += 1;
        }
        assert_eq!(pattern_count, 57);
    }
}
