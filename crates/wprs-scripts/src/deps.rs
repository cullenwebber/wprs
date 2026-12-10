//! WP_Dependencies, WP_Scripts, WP_Styles and _WP_Dependency
//! (class-wp-dependencies.php, class-wp-scripts.php, class-wp-styles.php,
//! class-wp-dependency.php, 7.2) over PHP values.
//!
//! Output that PHP echoes is appended to [`WpDeps::out`]. `_doing_it_wrong`
//! and `_deprecated_argument` notices are not raised (the reference runs
//! without WP_DEBUG). The site locale is en_US, so `load_script_textdomain()`
//! finds no translation file and `print_translations()` is false.
use crate::ScriptsContext;
use std::collections::{HashMap, HashSet};
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepsKind {
    Scripts,
    Styles,
}

/// _WP_Dependency
#[derive(Debug, Clone)]
pub struct WpDependency {
    pub handle: String,
    pub src: Value,
    pub deps: Vec<String>,
    pub ver: Value,
    pub args: Value,
    pub extra: PhpArray,
    pub textdomain: Option<Value>,
    pub translations_path: Value,
}

impl WpDependency {
    /// `_WP_Dependency::__construct( ...$args )`.
    pub fn new(
        handle: impl Into<String>,
        src: Value,
        deps: Option<Vec<String>>,
        ver: Value,
        args: Value,
    ) -> Self {
        Self {
            handle: handle.into(),
            src,
            deps: deps.unwrap_or_default(),
            ver,
            args,
            extra: PhpArray::new(),
            textdomain: None,
            translations_path: Value::Null,
        }
    }

    /// `_WP_Dependency::add_data( $name, $data )`.
    pub fn add_data(&mut self, name: &Value, data: Value) -> bool {
        if !is_scalar(name) {
            return false;
        }
        self.extra.insert(Key::from_bytes(string_of(name)), data);
        true
    }

    /// `_WP_Dependency::set_translations( $domain, $path = '' )`.
    pub fn set_translations(&mut self, domain: &Value, path: Value) -> bool {
        if !matches!(domain, Value::String(_)) {
            return false;
        }
        self.textdomain = Some(domain.clone());
        self.translations_path = path;
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepsError(pub String);

impl std::fmt::Display for DepsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Dependency behavior is not implemented: {}", self.0)
    }
}

type Result<T> = std::result::Result<T, DepsError>;

fn err<T>(part: impl Into<String>) -> Result<T> {
    Err(DepsError(part.into()))
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `(string) $value` for scalars.
fn string_of(value: &Value) -> Vec<u8> {
    value.to_string_bytes()
}

fn is_scalar(value: &Value) -> bool {
    matches!(
        value,
        Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::String(_)
    )
}

/// WP_Dependencies (with the WP_Scripts / WP_Styles state on top).
#[derive(Debug, Clone)]
pub struct WpDeps {
    pub kind: DepsKind,
    pub registered: Vec<WpDependency>,
    pub queue: Vec<String>,
    pub to_do: Vec<String>,
    pub done: Vec<String>,
    pub args: Vec<(String, Value)>,
    pub groups: Vec<(String, i64)>,
    pub group: i64,
    all_queued_deps: Option<HashSet<String>>,
    queued_before_register: Vec<(String, Option<Value>)>,
    dependencies_with_missing_dependencies: Vec<String>,
    pub base_url: Value,
    pub content_url: Value,
    pub default_version: Value,
    pub default_dirs: Value,
    pub text_direction: String,
    pub in_footer: Vec<String>,
    pub concat: String,
    pub concat_version: String,
    pub do_concat: bool,
    pub print_html: Vec<u8>,
    pub print_code: Vec<u8>,
    pub ext_handles: String,
    pub ext_version: String,
    dependents_map: HashMap<String, Vec<String>>,
    /// What the object echoed.
    pub out: Vec<u8>,
}

/// The `$group` argument: `false` or an integer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    False,
    Int(i64),
}

impl WpDeps {
    pub fn new(kind: DepsKind) -> Self {
        Self {
            kind,
            registered: Vec::new(),
            queue: Vec::new(),
            to_do: Vec::new(),
            done: Vec::new(),
            args: Vec::new(),
            groups: Vec::new(),
            group: 0,
            all_queued_deps: None,
            queued_before_register: Vec::new(),
            dependencies_with_missing_dependencies: Vec::new(),
            base_url: Value::Null,
            content_url: Value::Null,
            default_version: Value::Null,
            default_dirs: Value::Null,
            text_direction: "ltr".into(),
            in_footer: Vec::new(),
            concat: String::new(),
            concat_version: String::new(),
            do_concat: false,
            print_html: Vec::new(),
            print_code: Vec::new(),
            ext_handles: String::new(),
            ext_version: String::new(),
            dependents_map: HashMap::new(),
            out: Vec::new(),
        }
    }

    pub fn get(&self, handle: &str) -> Option<&WpDependency> {
        self.registered.iter().find(|d| d.handle == handle)
    }

    fn get_mut(&mut self, handle: &str) -> Option<&mut WpDependency> {
        self.registered.iter_mut().find(|d| d.handle == handle)
    }

    pub fn is_registered(&self, handle: &str) -> bool {
        self.get(handle).is_some()
    }

    fn group_of(&self, handle: &str) -> Option<i64> {
        self.groups
            .iter()
            .find(|(h, _)| h == handle)
            .map(|(_, g)| *g)
    }

    fn arg_of(&self, handle: &str) -> Option<&Value> {
        self.args.iter().find(|(h, _)| h == handle).map(|(_, v)| v)
    }

    fn set_arg(&mut self, handle: &str, value: Value) {
        match self.args.iter_mut().find(|(h, _)| h == handle) {
            Some(slot) => slot.1 = value,
            None => self.args.push((handle.to_string(), value)),
        }
    }

    // --- WP_Dependencies ---------------------------------------------------

    /// do_items( $handles, $group ): the done list.
    pub fn do_items<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        handles: Option<Vec<String>>,
        group: Group,
    ) -> Result<Vec<String>> {
        let handles = handles.unwrap_or_else(|| self.queue.clone());
        self.all_deps(ctx, &handles, false, Group::False)?;
        // foreach iterates over a copy of $this->to_do.
        let snapshot = self.to_do.clone();
        for handle in snapshot {
            if !self.done.contains(&handle) && self.is_registered(&handle) {
                if self.do_item(ctx, &handle, group)? {
                    self.done.push(handle.clone());
                }
                if let Some(at) = self.to_do.iter().position(|h| *h == handle) {
                    self.to_do.remove(at);
                }
            }
        }
        Ok(self.done.clone())
    }

    /// all_deps( $handles, $recursion, $group )
    pub fn all_deps<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        handles: &[String],
        recursion: bool,
        group: Group,
    ) -> Result<bool> {
        let result = self.all_deps_inner(handles, recursion, group);
        if !recursion {
            let hook = match self.kind {
                DepsKind::Scripts => "print_scripts_array",
                DepsKind::Styles => "print_styles_array",
            };
            let mut list = PhpArray::new();
            for (i, h) in self.to_do.iter().enumerate() {
                list.insert(Key::Int(i as i64), text(h));
            }
            let filtered = apply_filters(ctx, hook, Value::Array(list), &[]);
            let Value::Array(filtered) = filtered else {
                return err(format!("non-array {hook} results"));
            };
            self.to_do = filtered.iter().map(|(_, v)| lossy(&string_of(v))).collect();
        }
        Ok(result)
    }

    fn all_deps_inner(&mut self, handles: &[String], recursion: bool, group: Group) -> bool {
        if handles.is_empty() {
            return false;
        }
        for raw in handles {
            // explode( '?', $handle ): the first two pieces.
            let mut parts = raw.split('?');
            let handle = parts.next().unwrap_or("").to_string();
            let extra_arg = parts.next().map(str::to_string);
            let queued = self.to_do.contains(&handle);
            if self.done.contains(&handle) {
                continue;
            }
            let moved = self.set_group(&handle, recursion, group);
            let new_group = self.group_of(&handle).unwrap_or(0);
            if queued && !moved {
                continue;
            }
            let mut keep_going = true;
            let registered = self.get(&handle).cloned();
            match registered {
                None => keep_going = false,
                Some(dep) => {
                    let missing: Vec<String> = dep
                        .deps
                        .iter()
                        .filter(|d| !self.is_registered(d))
                        .cloned()
                        .collect();
                    if !missing.is_empty() {
                        if !self
                            .dependencies_with_missing_dependencies
                            .contains(&handle)
                        {
                            self.dependencies_with_missing_dependencies
                                .push(handle.clone());
                        }
                        keep_going = false;
                    } else if !dep.deps.is_empty()
                        && !self.all_deps_inner(&dep.deps, true, Group::Int(new_group))
                    {
                        keep_going = false;
                    }
                }
            }
            if !keep_going {
                if recursion {
                    return false;
                }
                continue;
            }
            if queued {
                continue;
            }
            if let Some(arg) = extra_arg {
                self.set_arg(&handle, text(&arg));
            }
            self.to_do.push(handle);
        }
        true
    }

    /// add( $handle, $src, $deps, $ver, $args )
    pub fn add(&mut self, handle: &str, src: Value, deps: Value, ver: Value, args: Value) -> bool {
        if self.is_registered(handle) {
            return false;
        }
        let deps = match deps {
            Value::Array(list) => list.iter().map(|(_, v)| lossy(&string_of(v))).collect(),
            _ => Vec::new(),
        };
        self.registered.push(WpDependency {
            handle: handle.to_string(),
            src,
            deps,
            ver,
            args,
            extra: PhpArray::new(),
            textdomain: None,
            translations_path: Value::Null,
        });
        if let Some(at) = self
            .queued_before_register
            .iter()
            .position(|(h, _)| h == handle)
        {
            let (_, arg) = self.queued_before_register.remove(at);
            match arg {
                Some(arg) => {
                    let joined = format!("{handle}?{}", lossy(&string_of(&arg)));
                    self.enqueue(&[joined]);
                }
                None => self.enqueue(&[handle.to_string()]),
            }
        }
        true
    }

    fn base_add_data(&mut self, handle: &str, name: &Value, data: Value) -> bool {
        let Some(dep) = self.get_mut(handle) else {
            return false;
        };
        // _WP_Dependency::add_data()
        if !is_scalar(name) {
            return false;
        }
        let k = match name {
            Value::Int(n) => Key::Int(*n),
            Value::Bool(b) => Key::Int(i64::from(*b)),
            other => Key::from_bytes(string_of(other)),
        };
        dep.extra.insert(k, data);
        true
    }

    /// get_data( $handle, $key ): `false` when unset or null.
    pub fn get_data(&self, handle: &str, name: &str) -> Value {
        self.get(handle)
            .and_then(|d| d.extra.get(&key(name)))
            .filter(|v| **v != Value::Null)
            .cloned()
            .unwrap_or(Value::Bool(false))
    }

    /// remove( $handles )
    pub fn remove(&mut self, handles: &[String]) {
        for handle in handles {
            self.registered.retain(|d| d.handle != *handle);
        }
    }

    /// enqueue( $handles )
    pub fn enqueue(&mut self, handles: &[String]) {
        for raw in handles {
            let mut parts = raw.split('?');
            let handle = parts.next().unwrap_or("").to_string();
            let arg = parts.next().map(str::to_string);
            if !self.queue.contains(&handle) && self.is_registered(&handle) {
                self.queue.push(handle.clone());
                self.all_queued_deps = None;
                if let Some(arg) = arg {
                    self.set_arg(&handle, text(&arg));
                }
            } else if !self.is_registered(&handle) {
                let value = arg.map(|a| text(&a));
                match self
                    .queued_before_register
                    .iter_mut()
                    .find(|(h, _)| *h == handle)
                {
                    Some(slot) => slot.1 = value,
                    None => self.queued_before_register.push((handle, value)),
                }
            }
        }
    }

    /// dequeue( $handles )
    pub fn dequeue(&mut self, handles: &[String]) {
        for raw in handles {
            let handle = raw.split('?').next().unwrap_or("").to_string();
            if let Some(at) = self.queue.iter().position(|h| *h == handle) {
                self.all_queued_deps = None;
                self.queue.remove(at);
                self.args.retain(|(h, _)| *h != handle);
            } else if let Some(at) = self
                .queued_before_register
                .iter()
                .position(|(h, _)| *h == handle)
            {
                self.queued_before_register.remove(at);
            }
        }
    }

    fn recurse_deps(&mut self, handle: &str) -> bool {
        if let Some(all) = &self.all_queued_deps {
            return all.contains(handle);
        }
        let mut all: HashSet<String> = self.queue.iter().cloned().collect();
        let mut queues: Vec<Vec<String>> = Vec::new();
        let mut done: HashSet<String> = HashSet::new();
        let mut queue = self.queue.clone();
        while !queue.is_empty() {
            for queued in &queue {
                if !done.contains(queued)
                    && let Some(dep) = self.get(queued)
                {
                    if !dep.deps.is_empty() {
                        all.extend(dep.deps.iter().cloned());
                        queues.push(dep.deps.clone());
                    }
                    done.insert(queued.clone());
                }
            }
            queue = queues.pop().unwrap_or_default();
        }
        let found = all.contains(handle);
        self.all_queued_deps = Some(all);
        found
    }

    /// query( $handle, $status ): `Some(true)` for a registered object.
    pub fn query(&mut self, handle: &str, status: &str) -> bool {
        match status {
            "registered" | "scripts" => self.is_registered(handle),
            "enqueued" | "queue" => {
                self.queue.iter().any(|h| h == handle) || self.recurse_deps(handle)
            }
            "to_do" | "to_print" => self.to_do.iter().any(|h| h == handle),
            "done" | "printed" => self.done.iter().any(|h| h == handle),
            _ => false,
        }
    }

    fn base_set_group(&mut self, handle: &str, group: i64) -> bool {
        if let Some(current) = self.group_of(handle)
            && current <= group
        {
            return false;
        }
        match self.groups.iter_mut().find(|(h, _)| h == handle) {
            Some(slot) => slot.1 = group,
            None => self.groups.push((handle.to_string(), group)),
        }
        true
    }

    /// set_group( $handle, $recursion, $group )
    pub fn set_group(&mut self, handle: &str, _recursion: bool, group: Group) -> bool {
        match self.kind {
            DepsKind::Styles => {
                let group = match group {
                    Group::False => 0,
                    Group::Int(n) => n,
                };
                self.base_set_group(handle, group)
            }
            DepsKind::Scripts => {
                let in_footer = self.get(handle).is_some_and(|d| d.args == Value::Int(1));
                let mut calculated = if in_footer {
                    1
                } else {
                    self.get_data(handle, "group").to_int()
                };
                if let Group::Int(limit) = group
                    && calculated > limit
                {
                    calculated = limit;
                }
                self.base_set_group(handle, calculated)
            }
        }
    }

    /// get_etag( $load )
    pub fn get_etag(&self, load: &[String], wp_version: &str) -> String {
        let mut etag = format!("WP:{wp_version};");
        for handle in load {
            let Some(dep) = self.get(handle) else {
                continue;
            };
            let ver = if dep.ver == Value::Null {
                wp_version.as_bytes().to_vec()
            } else {
                string_of(&dep.ver)
            };
            etag.push_str(&format!("{handle}:{};", lossy(&ver)));
        }
        format!("W/\"{}\"", wprs_php::functions::md5_hex(etag.as_bytes()))
    }

    /// add_data( $handle, $key, $value ) of the subclass.
    pub fn add_data(&mut self, handle: &str, name: &Value, value: Value) -> bool {
        if !self.is_registered(handle) {
            return false;
        }
        let name_text = match name {
            Value::String(s) => Some(s.as_slice()),
            _ => None,
        };
        if name_text == Some(b"conditional")
            && let Some(dep) = self.get_mut(handle)
        {
            dep.deps.clear();
        }
        let mut value = value;
        if self.kind == DepsKind::Scripts {
            let src_empty = !self.get(handle).is_some_and(|d| d.src.to_bool());
            match name_text {
                Some(b"strategy") => {
                    // An invalid strategy, or a delayed one on an alias.
                    let invalid = value.to_bool() && !is_delayed_strategy(&value);
                    if invalid || (src_empty && is_delayed_strategy(&value)) {
                        return false;
                    }
                }
                Some(b"fetchpriority") => {
                    if !value.to_bool() {
                        value = text("auto");
                    }
                    if !is_valid_fetchpriority(&value) || src_empty {
                        return false;
                    }
                }
                Some(b"module_dependencies") => {
                    let Value::Array(list) = &value else {
                        return false;
                    };
                    let mut sanitized = PhpArray::new();
                    let mut index = 0;
                    for (_, module) in list.iter() {
                        let ok = match module {
                            Value::String(_) => true,
                            Value::Array(m) => matches!(m.get(&key("id")), Some(Value::String(_))),
                            _ => false,
                        };
                        if ok {
                            sanitized.insert(Key::Int(index), module.clone());
                            index += 1;
                        }
                    }
                    value = Value::Array(sanitized);
                }
                _ => {}
            }
        }
        self.base_add_data(handle, name, value)
    }

    // --- WP_Scripts ---------------------------------------------------------

    /// in_default_dir( $src )
    pub fn in_default_dir(&self, src: &[u8]) -> bool {
        if !self.default_dirs.to_bool() {
            return true;
        }
        if self.kind == DepsKind::Scripts && src.starts_with(b"/wp-includes/js/l10n") {
            return false;
        }
        let dirs: Vec<Vec<u8>> = match &self.default_dirs {
            Value::Array(list) => list.iter().map(|(_, v)| string_of(v)).collect(),
            other => vec![string_of(other)],
        };
        dirs.iter().any(|dir| src.starts_with(dir))
    }

    /// print_extra_script( $handle, $display ): the output, or None (null).
    pub fn print_extra_script<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        handle: &str,
        display: bool,
    ) -> Result<Option<Value>> {
        let output = self.get_data(handle, "data");
        if !output.to_bool() {
            return Ok(None);
        }
        let mut output = string_of(&output);
        if !self.do_concat {
            output.extend(
                format!(
                    "\n//# sourceURL={}",
                    crate::rawurlencode(&format!("{handle}-js-extra"))
                )
                .into_bytes(),
            );
        }
        if !display {
            return Ok(Some(Value::String(output)));
        }
        let tag = crate::wp_get_inline_script_tag(
            ctx,
            &lossy(&output),
            vec![("id".into(), text(&format!("{handle}-js-extra")))],
        )
        .map_err(|e| DepsError(e.to_string()))?;
        self.out.extend(tag);
        Ok(Some(Value::Bool(true)))
    }

    fn get_dependents(&mut self, handle: &str) -> Vec<String> {
        if let Some(cached) = self.dependents_map.get(handle) {
            return cached.clone();
        }
        let dependents: Vec<String> = self
            .registered
            .iter()
            .filter(|d| d.deps.iter().any(|x| x == handle))
            .map(|d| d.handle.clone())
            .collect();
        self.dependents_map
            .insert(handle.to_string(), dependents.clone());
        dependents
    }

    fn are_all_dependents_in_footer(&mut self, handle: &str) -> bool {
        for dep in self.get_dependents(handle) {
            if self.group_of(&dep) == Some(0) {
                return false;
            }
        }
        true
    }

    fn has_inline_script(&self, handle: &str, position: Option<&str>) -> bool {
        match position {
            Some(p @ ("before" | "after")) => self.get_data(handle, p).to_bool(),
            _ => {
                self.get_data(handle, "before").to_bool()
                    || self.get_data(handle, "after").to_bool()
            }
        }
    }

    fn get_eligible_loading_strategy(&mut self, handle: &str) -> String {
        let intended = lossy(&string_of(&self.get_data(handle, "strategy")));
        if intended.is_empty() || intended == "0" {
            return String::new();
        }
        let initial = (intended == "defer").then(|| vec!["defer".to_string()]);
        let mut stored = HashMap::new();
        let eligible =
            self.filter_eligible_strategies(handle, initial, HashSet::new(), &mut stored);
        if eligible.is_empty() {
            return String::new();
        }
        if eligible.iter().any(|s| s == "async") {
            "async".into()
        } else {
            "defer".into()
        }
    }

    fn filter_eligible_strategies(
        &mut self,
        handle: &str,
        eligible: Option<Vec<String>>,
        mut checked: HashSet<String>,
        stored: &mut HashMap<String, Vec<String>>,
    ) -> Vec<String> {
        if let Some(result) = stored.get(handle) {
            return result.clone();
        }
        let mut eligible =
            eligible.unwrap_or_else(|| vec!["defer".to_string(), "async".to_string()]);
        if checked.contains(handle) {
            return eligible;
        }
        checked.insert(handle.to_string());
        if !self.is_registered(handle) {
            return eligible;
        }
        if !self.query(handle, "enqueued") {
            return eligible;
        }
        let is_alias = !self.get(handle).is_some_and(|d| d.src.to_bool());
        let intended = self.get_data(handle, "strategy");
        if !is_alias && !intended.to_bool() {
            return Vec::new();
        }
        if self.has_inline_script(handle, Some("after")) {
            return Vec::new();
        }
        if intended == text("defer") {
            eligible = vec!["defer".to_string()];
        }
        for dependent in self.get_dependents(handle) {
            if eligible.is_empty() {
                return Vec::new();
            }
            eligible = self.filter_eligible_strategies(
                &dependent,
                Some(eligible),
                checked.clone(),
                stored,
            );
        }
        stored.insert(handle.to_string(), eligible.clone());
        eligible
    }

    fn get_highest_fetchpriority_with_dependents(
        &mut self,
        handle: &str,
        mut checked: HashSet<String>,
        stored: &mut HashMap<String, &'static str>,
    ) -> Option<&'static str> {
        const PRIORITIES: [&str; 3] = ["low", "auto", "high"];
        if let Some(result) = stored.get(handle) {
            return Some(result);
        }
        if checked.contains(handle) {
            return None;
        }
        checked.insert(handle.to_string());
        if !self.query(handle, "enqueued") {
            return None;
        }
        let mut priority = self.get_data(handle, "fetchpriority");
        if !is_valid_fetchpriority(&priority) {
            priority = text("auto");
        }
        let mut highest = PRIORITIES
            .iter()
            .position(|p| priority == text(p))
            .unwrap_or(0);
        if highest != 2 {
            for dependent in self.get_dependents(handle) {
                if let Some(dp) = self.get_highest_fetchpriority_with_dependents(
                    &dependent,
                    checked.clone(),
                    stored,
                ) {
                    highest = highest.max(PRIORITIES.iter().position(|p| *p == dp).unwrap_or(0));
                    if highest == 2 {
                        break;
                    }
                }
            }
        }
        stored.insert(handle.to_string(), PRIORITIES[highest]);
        Some(PRIORITIES[highest])
    }

    /// get_inline_script_data( $handle, $position )
    pub fn get_inline_script_data(&self, handle: &str, position: &str) -> Vec<u8> {
        let data = self.get_data(handle, position);
        let Value::Array(list) = data else {
            return Vec::new();
        };
        if list.is_empty() {
            return Vec::new();
        }
        let mut parts: Vec<Vec<u8>> = list.iter().map(|(_, v)| string_of(v)).collect();
        parts.push(
            format!(
                "//# sourceURL={}",
                crate::rawurlencode(&format!("{handle}-js-{position}"))
            )
            .into_bytes(),
        );
        let joined = parts.join(&b'\n');
        let start = joined
            .iter()
            .position(|b| *b != b'\n')
            .unwrap_or(joined.len());
        let end = joined
            .iter()
            .rposition(|b| *b != b'\n')
            .map_or(start, |p| p + 1);
        joined[start..end].to_vec()
    }

    /// `get_dependency_warning_message( $handle, $missing_dependency_handles )` of
    /// `WP_Dependencies` (`kind` None), `WP_Scripts` or `WP_Styles` (en_US list separator).
    pub fn get_dependency_warning_message(
        kind: Option<DepsKind>,
        handle: &str,
        missing_dependency_handles: &[String],
    ) -> String {
        let subject = match kind {
            None => "handle",
            Some(DepsKind::Scripts) => "script with the handle",
            Some(DepsKind::Styles) => "style with the handle",
        };
        format!(
            "The {subject} \"{handle}\" was enqueued with dependencies that are not registered: {}.",
            missing_dependency_handles.join(", ")
        )
    }

    /// `WP_Scripts::print_inline_script( $handle, $position = 'after', $display = true )`
    /// (deprecated since 6.3.0). Returns what the method returns (`false` or the data) and
    /// what it echoes; the `_deprecated_function()` notice is the caller's to record.
    pub fn print_inline_script<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        handle: &str,
        position: &str,
        display: bool,
    ) -> Result<(Value, Vec<u8>)> {
        let output = self.get_inline_script_data(handle, position);
        if output.is_empty() || output == b"0" {
            return Ok((Value::Bool(false), Vec::new()));
        }
        let echoed = if display {
            self.get_inline_script_tag(ctx, handle, position)?
        } else {
            Vec::new()
        };
        Ok((Value::String(output), echoed))
    }

    /// `WP_Scripts::print_scripts_l10n( $handle, $display = true )` (deprecated since 3.3.0):
    /// `print_extra_script()`.
    pub fn print_scripts_l10n<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        handle: &str,
        display: bool,
    ) -> Result<Option<Value>> {
        self.print_extra_script(ctx, handle, display)
    }

    /// get_inline_script_tag( $handle, $position )
    pub fn get_inline_script_tag<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        handle: &str,
        position: &str,
    ) -> Result<Vec<u8>> {
        let js = self.get_inline_script_data(handle, position);
        if js.is_empty() || js == b"0" {
            return Ok(Vec::new());
        }
        crate::wp_get_inline_script_tag(
            ctx,
            &lossy(&js),
            vec![("id".into(), text(&format!("{handle}-js-{position}")))],
        )
        .map_err(|e| DepsError(e.to_string()))
    }

    /// add_inline_script( $handle, $data, $position )
    pub fn add_inline_script(&mut self, handle: &str, data: Value, position: &str) -> bool {
        if !data.to_bool() {
            return false;
        }
        let position = if position == "after" {
            "after"
        } else {
            "before"
        };
        let mut script = match self.get_data(handle, position) {
            Value::Array(list) => list,
            Value::Null => PhpArray::new(),
            scalar => {
                let mut list = PhpArray::new();
                list.insert(Key::Int(0), scalar);
                list
            }
        };
        let next = script
            .iter()
            .filter_map(|(k, _)| {
                if let Key::Int(n) = k {
                    Some(*n + 1)
                } else {
                    None
                }
            })
            .max()
            .unwrap_or(0);
        script.insert(Key::Int(next), data);
        self.add_data(handle, &text(position), Value::Array(script))
    }

    /// localize( $handle, $object_name, $l10n )
    pub fn localize(&mut self, handle: &str, object_name: &str, l10n: Value) -> bool {
        let handle = if handle == "jquery" {
            "jquery-core"
        } else {
            handle
        };
        let mut l10n = l10n;
        let mut after = None;
        if let Value::Array(list) = &mut l10n
            && let Some(value) = list
                .get(&key("l10n_print_after"))
                .filter(|v| **v != Value::Null)
                .cloned()
        {
            after = Some(value);
            list.remove(&key("l10n_print_after"));
        }
        if !matches!(l10n, Value::Array(_)) && l10n == Value::Bool(false) {
            let mut list = PhpArray::new();
            list.insert(Key::Int(0), Value::Bool(false));
            l10n = Value::Array(list);
        }
        match &mut l10n {
            Value::String(s) => {
                *s = wprs_formatting::html401::html_entity_decode_quotes(s);
            }
            Value::Array(list) => {
                let keys: Vec<Key> = list.iter().map(|(k, _)| k.clone()).collect();
                for k in keys {
                    let value = list.get(&k).cloned().unwrap_or(Value::Null);
                    if !is_scalar(&value) {
                        continue;
                    }
                    let decoded =
                        wprs_formatting::html401::html_entity_decode_quotes(&string_of(&value));
                    list.insert(k, Value::String(decoded));
                }
            }
            _ => {}
        }
        // JSON_HEX_TAG | JSON_UNESCAPED_SLASHES
        let json = wprs_php::functions_php::wp_json_encode(&l10n, 1 | 64, 512).unwrap_or_default();
        let mut script = format!("var {object_name} = ").into_bytes();
        script.extend(json);
        script.push(b';');
        if let Some(after) = after.filter(Value::to_bool) {
            script.push(b'\n');
            script.extend(string_of(&after));
            script.push(b';');
        }
        let data = self.get_data(handle, "data");
        if data.to_bool() {
            let mut joined = string_of(&data);
            joined.push(b'\n');
            joined.extend(script);
            script = joined;
        }
        self.add_data(handle, &text("data"), Value::String(script))
    }

    /// set_translations( $handle, $domain, $path )
    pub fn set_translations(&mut self, handle: &str, domain: Value, path: Value) -> bool {
        let Some(dep) = self.get_mut(handle) else {
            return false;
        };
        if !dep.deps.iter().any(|d| d == "wp-i18n") {
            dep.deps.push("wp-i18n".into());
        }
        if !matches!(domain, Value::String(_)) {
            return false;
        }
        dep.textdomain = Some(domain);
        dep.translations_path = path;
        true
    }

    /// reset()
    pub fn reset(&mut self) {
        self.do_concat = false;
        self.concat.clear();
        self.concat_version.clear();
        self.print_html.clear();
        if self.kind == DepsKind::Scripts {
            self.print_code.clear();
            self.ext_version.clear();
            self.ext_handles.clear();
        }
    }

    fn base_url_join(&self, src: Vec<u8>) -> Vec<u8> {
        let absolute =
            src.starts_with(b"//") || src.starts_with(b"http://") || src.starts_with(b"https://");
        let content = string_of(&self.content_url);
        let in_content = self.content_url.to_bool() && src.starts_with(&content);
        if absolute || in_content {
            src
        } else {
            [string_of(&self.base_url), src].concat()
        }
    }

    /// The `ver=` and `$this->args` query added to a source URL.
    fn add_version(&self, mut src: Vec<u8>, ver: &Value, handle: &str) -> Vec<u8> {
        let ver_to_add = if !ver.to_bool()
            && *ver != Value::Null
            && matches!(self.default_version, Value::String(_))
        {
            string_of(&self.default_version)
        } else if is_scalar(ver) {
            string_of(ver)
        } else {
            Vec::new()
        };
        let added = self.arg_of(handle).map(string_of).unwrap_or_default();
        if !ver_to_add.is_empty() || !added.is_empty() {
            let fragment = src
                .iter()
                .position(|b| *b == b'#')
                .map(|at| src.split_off(at));
            if !ver_to_add.is_empty() {
                src.push(if src.contains(&b'?') { b'&' } else { b'?' });
                src.extend_from_slice(b"ver=");
                src.extend(wprs_formatting::query_arg::rawurlencode(&ver_to_add));
            }
            if !added.is_empty() {
                src.push(if src.contains(&b'?') { b'&' } else { b'?' });
                src.extend(added);
            }
            if let Some(fragment) = fragment {
                src.extend(fragment);
            }
        }
        src
    }

    /// The `$ver` string do_item() builds for concatenation.
    fn concat_ver(&self, dep: &WpDependency, handle: &str) -> String {
        let mut ver = if dep.ver == Value::Null {
            String::new()
        } else if dep.ver.to_bool() {
            lossy(&string_of(&dep.ver))
        } else {
            lossy(&string_of(&self.default_version))
        };
        if let Some(arg) = self.arg_of(handle) {
            let arg = lossy(&string_of(arg));
            ver = if !ver.is_empty() && ver != "0" {
                format!("{ver}&amp;{arg}")
            } else {
                arg
            };
        }
        ver
    }

    /// do_item( $handle, $group )
    pub fn do_item<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        handle: &str,
        group: Group,
    ) -> Result<bool> {
        match self.kind {
            DepsKind::Scripts => self.do_script(ctx, handle, group),
            DepsKind::Styles => self.do_style(ctx, handle),
        }
    }

    fn do_script<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        handle: &str,
        group: Group,
    ) -> Result<bool> {
        let Some(obj) = self.get(handle).cloned() else {
            return Ok(false);
        };
        let own_group = self.group_of(handle).unwrap_or(0);
        if group == Group::Int(0) && own_group > 0 {
            self.in_footer.push(handle.to_string());
            return Ok(false);
        }
        if group == Group::False {
            self.in_footer.retain(|h| h != handle);
        }
        if obj
            .extra
            .get(&key("conditional"))
            .is_some_and(Value::to_bool)
        {
            return Ok(false);
        }
        let ver = self.concat_ver(&obj, handle);
        let src = obj.src.clone();
        let strategy = self.get_eligible_loading_strategy(handle);
        let mut intended = lossy(&string_of(&self.get_data(handle, "strategy")));
        if !is_delayed_strategy(&text(&intended)) {
            intended.clear();
        }
        if group == Group::Int(0)
            && own_group == 0
            && !intended.is_empty()
            && !is_delayed_strategy(&text(&strategy))
            && self.are_all_dependents_in_footer(handle)
        {
            self.in_footer.push(handle.to_string());
            return Ok(false);
        }
        let before = self.get_inline_script_tag(ctx, handle, "before")?;
        let after = self.get_inline_script_tag(ctx, handle, "after")?;
        let inline_tag = [before.as_slice(), &after].concat();
        let translations_stop_concat = obj.textdomain.as_ref().is_some_and(Value::to_bool);
        // print_translations(): no translation file for the en_US locale.
        if self.do_concat {
            let filtered = apply_filters(ctx, "script_loader_src", src.clone(), &[text(handle)]);
            let filtered_bytes = string_of(&filtered);
            let in_default = self.in_default_dir(&filtered_bytes);
            if matches!(filtered, Value::String(_))
                && in_default
                && (!before.is_empty()
                    || !after.is_empty()
                    || translations_stop_concat
                    || is_delayed_strategy(&text(&strategy)))
            {
                // The concatenation stops here: print what it holds so far.
                self.do_concat = false;
                let printed = self.print_concat_scripts(ctx)?;
                self.out.extend(printed);
                self.reset();
            } else if in_default {
                if let Some(Value::String(code)) = self.print_extra_script(ctx, handle, false)? {
                    self.print_code.extend(code);
                }
                self.concat.push_str(&format!("{handle},"));
                self.concat_version.push_str(&format!("{handle}{ver}"));
                return Ok(true);
            } else {
                self.ext_handles.push_str(&format!("{handle},"));
                self.ext_version.push_str(&format!("{handle}{ver}"));
            }
        }
        self.print_extra_script(ctx, handle, true)?;
        if !src.to_bool() {
            if !inline_tag.is_empty() {
                if self.do_concat {
                    self.print_html.extend(inline_tag);
                } else {
                    self.out.extend(inline_tag);
                }
            }
            return Ok(true);
        }
        let src = self.get_src(ctx, handle)?;
        let src = wprs_formatting::url::esc_url_raw(ctx, Value::String(src), Value::Null)
            .map_err(|e| DepsError(e.to_string()))?;
        let src = string_of(&src);
        if src.is_empty() || src == b"0" {
            return Ok(true);
        }
        let mut attrs: Vec<(String, Value)> = vec![
            ("src".into(), Value::String(src.clone())),
            ("id".into(), text(&format!("{handle}-js"))),
        ];
        if !strategy.is_empty() {
            attrs.push((strategy.clone(), Value::Bool(true)));
        }
        if !intended.is_empty() {
            attrs.push(("data-wp-strategy".into(), text(&intended)));
        }
        let mut original = obj
            .extra
            .get(&key("fetchpriority"))
            .cloned()
            .unwrap_or(Value::Null);
        if original == Value::Null || !is_valid_fetchpriority(&original) {
            original = text("auto");
        }
        let mut stored = HashMap::new();
        let actual = self
            .get_highest_fetchpriority_with_dependents(handle, HashSet::new(), &mut stored)
            .map_or(original.clone(), text);
        if actual != text("auto") {
            attrs.push(("fetchpriority".into(), actual.clone()));
        }
        if original != actual {
            attrs.push(("data-wp-fetchpriority".into(), original));
        }
        let script = crate::wp_get_script_tag(ctx, attrs).map_err(|e| DepsError(e.to_string()))?;
        let tag = [before.as_slice(), &script, &after].concat();
        let tag = apply_filters(
            ctx,
            "script_loader_tag",
            Value::String(tag),
            &[text(handle), Value::String(src)],
        );
        let tag = string_of(&tag);
        if self.do_concat {
            self.print_html.extend(tag);
        } else {
            self.out.extend(tag);
        }
        Ok(true)
    }

    /// _print_scripts() for this (the global) WP_Scripts, with
    /// `$compress_scripts` off.
    pub fn print_concat_scripts<C: ScriptsContext>(&mut self, ctx: &mut C) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let concat = self.concat.trim_matches([',', ' ']).to_string();
        if !concat.is_empty() {
            if !self.print_code.is_empty() {
                let mut code = self.print_code.clone();
                code.extend(
                    format!(
                        "\n//# sourceURL={}",
                        crate::rawurlencode(&format!("js-inline-concat-{concat}"))
                    )
                    .into_bytes(),
                );
                out.extend(
                    crate::wp_get_inline_script_tag(ctx, &lossy(&code), Vec::new())
                        .map_err(|e| DepsError(e.to_string()))?,
                );
            }
            let src = format!(
                "{}/wp-admin/load-scripts.php?c=0{}&ver={}",
                lossy(&string_of(&self.base_url)),
                load_chunks(&concat),
                lossy(&string_of(&self.default_version))
            );
            out.extend(
                crate::wp_get_script_tag(ctx, vec![("src".into(), text(&src))])
                    .map_err(|e| DepsError(e.to_string()))?,
            );
        }
        out.extend(self.print_html.iter());
        Ok(out)
    }

    /// _print_styles() for this (the global) WP_Styles, with `$compress_css`
    /// off.
    pub fn print_concat_styles<C: ScriptsContext>(&mut self, ctx: &mut C) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let concat = self.concat.trim_matches([',', ' ']).to_string();
        if !concat.is_empty() {
            let href = format!(
                "{}/wp-admin/load-styles.php?c=0&dir={}{}&ver={}",
                lossy(&string_of(&self.base_url)),
                self.text_direction,
                load_chunks(&concat),
                lossy(&string_of(&self.default_version))
            );
            let escaped =
                wprs_formatting::escaping::esc_attr(ctx, href.as_bytes()).map_err(|e| match e {
                    wprs_formatting::escaping::EscapeError::Unsupported(part) => {
                        DepsError(part.into())
                    }
                    wprs_formatting::escaping::EscapeError::Context(_) => {
                        DepsError("esc_attr context failure".into())
                    }
                })?;
            out.extend(b"<link rel='stylesheet' href='");
            out.extend(string_of(&escaped));
            out.extend(b"' media='all' />\n");
            if !self.print_code.is_empty() {
                let mut contents = b"\n".to_vec();
                contents.extend(&self.print_code);
                contents.extend(
                    format!(
                        "\n/*# sourceURL={} */\n",
                        crate::rawurlencode(&format!("css-inline-concat-{concat}"))
                    )
                    .into_bytes(),
                );
                let mut processor =
                    wprs_html::tag_processor::TagProcessor::new(b"<style></style>".to_vec());
                processor.next_tag(None);
                processor.set_modifiable_text(&contents);
                out.extend(processor.get_updated_html());
                out.push(b'\n');
            }
        }
        out.extend(self.print_html.iter());
        Ok(out)
    }

    /// do_head_items() / do_footer_items()
    pub fn do_group_items<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        group: i64,
    ) -> Result<Vec<String>> {
        self.do_items(ctx, None, Group::Int(group))
    }

    // --- WP_Styles ----------------------------------------------------------

    /// add_inline_style( $handle, $code )
    pub fn add_inline_style(&mut self, handle: &str, code: Value) -> bool {
        if !code.to_bool() {
            return false;
        }
        let mut after = match self.get_data(handle, "after") {
            Value::Array(list) => list,
            v if !v.to_bool() => PhpArray::new(),
            scalar => {
                // $after[] on a non-array scalar is a PHP error.
                let mut list = PhpArray::new();
                list.insert(Key::Int(0), scalar);
                list
            }
        };
        let next = after
            .iter()
            .filter_map(|(k, _)| {
                if let Key::Int(n) = k {
                    Some(*n + 1)
                } else {
                    None
                }
            })
            .max()
            .unwrap_or(0);
        after.insert(Key::Int(next), code);
        self.add_data(handle, &text("after"), Value::Array(after))
    }

    /// print_inline_style( $handle, $display ): the output, `false`, or `true`.
    pub fn print_inline_style<C: ScriptsContext>(
        &mut self,
        ctx: &mut C,
        handle: &str,
        display: bool,
    ) -> Result<Value> {
        let output = self.get_data(handle, "after");
        let Value::Array(list) = output else {
            return Ok(Value::Bool(false));
        };
        if list.is_empty() {
            return Ok(Value::Bool(false));
        }
        let mut parts: Vec<Vec<u8>> = list.iter().map(|(_, v)| string_of(v)).collect();
        if !self.do_concat {
            let inlined = self.get_data(handle, "inlined_src");
            let source_url = match &inlined {
                Value::String(s) if parts.len() == 1 && !s.is_empty() => {
                    let raw = wprs_formatting::url::esc_url_raw(ctx, inlined.clone(), Value::Null)
                        .map_err(|e| DepsError(e.to_string()))?;
                    string_of(&raw)
                }
                _ => wprs_formatting::query_arg::rawurlencode(
                    format!("{handle}-inline-css").as_bytes(),
                ),
            };
            parts.push([b"/*# sourceURL=".as_slice(), &source_url, b" */"].concat());
        }
        let output = parts.join(&b'\n');
        if !display {
            return Ok(Value::String(output));
        }
        let tag = inline_style_tag(handle, &output);
        self.out.extend(tag);
        Ok(Value::Bool(true))
    }

    /// Builds a style's fully-qualified URL and passes it through `style_loader_src`
    /// without escaping (`WP_Styles::build_src()`, `@since 7.2.0`).
    fn build_style_src<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        src: &Value,
        ver: &Value,
        handle: &str,
        filter_handle: Option<&str>,
    ) -> Vec<u8> {
        let mut href = string_of(src);
        if !matches!(src, Value::Bool(_)) {
            href = self.base_url_join(href);
        }
        let href = self.add_version(href, ver, handle);
        let filtered = apply_filters(
            ctx,
            "style_loader_src",
            Value::String(href),
            &[text(filter_handle.unwrap_or(handle))],
        );
        match filtered {
            Value::String(s) => s,
            _ => Vec::new(),
        }
    }

    /// `WP_Scripts::get_src( $handle )` / `WP_Styles::get_src( $handle )` (`@since 7.2.0`).
    ///
    /// Returns the unescaped URL after `script_loader_src` / `style_loader_src`,
    /// or empty bytes when the handle is unregistered, is an alias with no `src`,
    /// or was filtered away.
    pub fn get_src<C: ScriptsContext>(&self, ctx: &mut C, handle: &str) -> Result<Vec<u8>> {
        let Some(obj) = self.get(handle) else {
            return Ok(Vec::new());
        };
        match self.kind {
            DepsKind::Scripts => {
                let Value::String(ref raw_src) = obj.src else {
                    return Ok(Vec::new());
                };
                if raw_src.is_empty() || raw_src == b"0" {
                    return Ok(Vec::new());
                }
                let src = self.base_url_join(raw_src.clone());
                let src = self.add_version(src, &obj.ver, handle);
                let filtered = apply_filters(
                    ctx,
                    "script_loader_src",
                    Value::String(src),
                    &[text(handle)],
                );
                Ok(match filtered {
                    Value::String(s) => s,
                    _ => Vec::new(),
                })
            }
            DepsKind::Styles => {
                if !obj.src.to_bool() {
                    return Ok(Vec::new());
                }
                Ok(self.build_style_src(ctx, &obj.src, &obj.ver, handle, None))
            }
        }
    }

    /// `WP_Styles::get_rtl_src( $handle )` (`@since 7.2.0`).
    ///
    /// Returns the unescaped RTL stylesheet URL after `style_loader_src` (with
    /// `"{handle}-rtl"`), or `None` when not in RTL direction, not a styles
    /// registry, unregistered, has no source, or has no `rtl` data.
    pub fn get_rtl_src<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        handle: &str,
    ) -> Result<Option<Vec<u8>>> {
        if self.kind != DepsKind::Styles || self.text_direction != "rtl" {
            return Ok(None);
        }
        let Some(obj) = self.get(handle) else {
            return Ok(None);
        };
        let Some(rtl) = obj.extra.get(&key("rtl")) else {
            return Ok(None);
        };
        if !obj.src.to_bool() || !rtl.to_bool() {
            return Ok(None);
        }
        let rtl_handle = format!("{handle}-rtl");
        if matches!(rtl, Value::Bool(_)) || *rtl == text("replace") {
            let suffix = match obj.extra.get(&key("suffix")) {
                Some(Value::String(s)) => s.clone(),
                _ => Vec::new(),
            };
            let built = self.build_style_src(ctx, &obj.src, &obj.ver, handle, Some(&rtl_handle));
            let from = [suffix.as_slice(), b".css"].concat();
            let to = [b"-rtl".as_slice(), &suffix, b".css"].concat();
            return Ok(Some(replace_all(&built, &from, &to)));
        }
        if !matches!(rtl, Value::String(_)) {
            return Ok(None);
        }
        Ok(Some(self.build_style_src(
            ctx,
            rtl,
            &obj.ver,
            handle,
            Some(&rtl_handle),
        )))
    }

    /// _css_href( $src, $ver, $handle )
    pub fn css_href<C: ScriptsContext>(
        &self,
        ctx: &mut C,
        src: &Value,
        ver: &Value,
        handle: &str,
    ) -> Result<Vec<u8>> {
        let built = self.build_style_src(ctx, src, ver, handle, None);
        let escaped =
            wprs_formatting::url::esc_url(ctx, Value::String(built), Value::Null, text("display"))
                .map_err(|e| DepsError(e.to_string()))?;
        Ok(string_of(&escaped))
    }

    fn do_style<C: ScriptsContext>(&mut self, ctx: &mut C, handle: &str) -> Result<bool> {
        let Some(obj) = self.get(handle).cloned() else {
            return Ok(false);
        };
        if obj
            .extra
            .get(&key("conditional"))
            .is_some_and(Value::to_bool)
        {
            return Ok(false);
        }
        let ver = self.concat_ver(&obj, handle);
        let src = obj.src.clone();
        let inline_style = self.print_inline_style(ctx, handle, false)?;
        let inline_tag = match &inline_style {
            Value::String(style) if !style.is_empty() && style != b"0" => {
                inline_style_tag(handle, style)
            }
            _ => Vec::new(),
        };
        if self.do_concat
            && let Value::String(s) = &src
            && self.in_default_dir(s)
            && obj.extra.get(&key("alt")).is_none_or(|v| *v == Value::Null)
        {
            self.concat.push_str(&format!("{handle},"));
            self.concat_version.push_str(&format!("{handle}{ver}"));
            if let Value::String(style) = &inline_style {
                self.print_code.extend(style);
            }
            return Ok(true);
        }
        let media = if obj.args == Value::Null {
            text("all")
        } else {
            obj.args.clone()
        };
        if !src.to_bool() {
            if !inline_tag.is_empty() {
                if self.do_concat {
                    self.print_html.extend(inline_tag);
                } else {
                    self.out.extend(inline_tag);
                }
            }
            return Ok(true);
        }
        let href = self.css_href(ctx, &src, &obj.ver, handle)?;
        if href.is_empty() || href == b"0" {
            return Ok(true);
        }
        let alt = obj.extra.get(&key("alt")).is_some_and(Value::to_bool);
        let rel = if alt {
            "alternate stylesheet"
        } else {
            "stylesheet"
        };
        let title = obj.extra.get(&key("title")).cloned().unwrap_or(Value::Null);
        let esc = |ctx: &mut C, bytes: &[u8]| -> Result<Vec<u8>> {
            let escaped = wprs_formatting::escaping::esc_attr(ctx, bytes).map_err(|e| match e {
                wprs_formatting::escaping::EscapeError::Unsupported(part) => DepsError(part.into()),
                wprs_formatting::escaping::EscapeError::Context(_) => {
                    DepsError("esc_attr context failure".into())
                }
            })?;
            Ok(string_of(&escaped))
        };
        let title_attr = if title.to_bool() {
            [b" title='".as_slice(), &esc(ctx, &string_of(&title))?, b"'"].concat()
        } else {
            Vec::new()
        };
        let handle_attr = esc(ctx, handle.as_bytes())?;
        let media_attr = esc(ctx, &string_of(&media))?;
        let link = |id_suffix: &[u8], href: &[u8]| -> Vec<u8> {
            [
                b"<link rel='".as_slice(),
                rel.as_bytes(),
                b"' id='",
                &handle_attr,
                id_suffix,
                b"'",
                &title_attr,
                b" href='",
                href,
                b"' media='",
                &media_attr,
                b"' />\n",
            ]
            .concat()
        };
        let tag = link(b"-css", &href);
        let mut tag = string_of(&apply_filters(
            ctx,
            "style_loader_tag",
            Value::String(tag),
            &[text(handle), Value::String(href.clone()), media.clone()],
        ));
        let rtl = obj.extra.get(&key("rtl")).cloned().unwrap_or(Value::Null);
        if let Some(raw_rtl_href) = self.get_rtl_src(ctx, handle)? {
            let escaped = wprs_formatting::url::esc_url(
                ctx,
                Value::String(raw_rtl_href),
                Value::Null,
                text("display"),
            )
            .map_err(|e| DepsError(e.to_string()))?;
            let rtl_href = string_of(&escaped);
            let rtl_tag = link(b"-rtl-css", &rtl_href);
            let rtl_tag = string_of(&apply_filters(
                ctx,
                "style_loader_tag",
                Value::String(rtl_tag),
                &[text(handle), Value::String(rtl_href), media.clone()],
            ));
            if rtl == text("replace") {
                tag = rtl_tag;
            } else {
                tag.extend(rtl_tag);
            }
        }
        if self.do_concat {
            self.print_html.extend(tag);
            if !inline_tag.is_empty() {
                self.print_html.extend(inline_tag);
            }
        } else {
            self.out.extend(tag);
            self.print_inline_style(ctx, handle, true)?;
        }
        Ok(true)
    }
}

/// `<style id="{handle}-inline-css">` through set_modifiable_text().
fn inline_style_tag(handle: &str, style: &[u8]) -> Vec<u8> {
    let mut processor = wprs_html::tag_processor::TagProcessor::new(b"<style></style>".to_vec());
    processor.next_tag(None);
    processor.set_attribute(
        b"id",
        wprs_html::tag_processor::AttributeValue::Text(format!("{handle}-inline-css").into_bytes()),
    );
    processor.set_modifiable_text(&[b"\n".as_slice(), style, b"\n"].concat());
    let mut html = processor.get_updated_html();
    html.push(b'\n');
    html
}

fn replace_all(haystack: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return haystack.to_vec();
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at < haystack.len() {
        if haystack[at..].starts_with(from) {
            out.extend_from_slice(to);
            at += from.len();
        } else {
            out.push(haystack[at]);
            at += 1;
        }
    }
    out
}

/// The `&load%5Bchunk_N%5D=` parameters of str_split( $concat, 128 ).
fn load_chunks(concat: &str) -> String {
    concat
        .as_bytes()
        .chunks(128)
        .enumerate()
        .map(|(key, chunk)| format!("&load%5Bchunk_{key}%5D={}", lossy(chunk)))
        .collect()
}

fn is_delayed_strategy(value: &Value) -> bool {
    *value == text("defer") || *value == text("async")
}

fn is_valid_fetchpriority(value: &Value) -> bool {
    ["auto", "low", "high"].iter().any(|p| *value == text(p))
}
