//! Port of `wp-includes/interactivity-api/class-wp-interactivity-api.php` (`WP_Interactivity_API`)
//! and the wrapper functions of `interactivity-api.php`.
//!
//! A PHP `Closure` stored in state (a derived state closure) is a [`Value::Object`] of class
//! `Closure` whose properties describe what it does: `throws`, `call` (+ `ns`) or `returns`.
//! `_doing_it_wrong()` notices are collected in [`InteractivityApi::notices`].

use crate::interactivity_directives::DirectivesProcessor;
use crate::interactivity_router_assets::{ROUTER_ANIMATION_STYLES, ROUTER_MARKUP};
use std::cmp::Ordering;
use wprs_blocks::registries::DoingItWrong;
use wprs_formatting::escaping::{EscapeContext, esc_attr, esc_html};
use wprs_formatting::html_api::set_attribute;
use wprs_formatting::url::UrlContext;
use wprs_hooks::HookContext;
use wprs_html::tag_processor::{Attribute, AttributeValue, Query, TagProcessor};
use wprs_php::functions_php::{json_decode_bytes, wp_json_encode};
use wprs_php::{Key, PhpArray, Value};

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn s(v: &str) -> Value {
    Value::String(v.as_bytes().to_vec())
}

fn php_empty(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.is_empty(),
        other => !other.to_bool(),
    }
}

fn is_list(a: &PhpArray) -> bool {
    a.iter()
        .enumerate()
        .all(|(i, (k, _))| *k == Key::Int(i as i64))
}

fn is_numeric_bytes(b: &[u8]) -> Option<f64> {
    let t = std::str::from_utf8(b).ok()?;
    let t = t.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c'));
    if t.is_empty() || t.ends_with(|c: char| c.is_whitespace()) {
        return None;
    }
    t.parse::<f64>()
        .ok()
        .filter(|_| !t.contains(['n', 'N', 'i', 'I']))
}

/// PHP 8 `<=>` for two strings.
fn spaceship(a: &[u8], b: &[u8]) -> Ordering {
    match (is_numeric_bytes(a), is_numeric_bytes(b)) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        _ => a.cmp(b),
    }
}

/// `array_replace_recursive( $base, $replacements )`
pub fn array_replace_recursive(base: &PhpArray, replacements: &PhpArray) -> PhpArray {
    let mut out = base.clone();
    for (k, v) in replacements.iter() {
        let merged = match (out.get(k), v) {
            (Some(Value::Array(existing)), Value::Array(repl)) => {
                Value::Array(array_replace_recursive(existing, repl))
            }
            _ => v.clone(),
        };
        out.insert(k.clone(), merged);
    }
    out
}

fn arr_of(v: &Value) -> PhpArray {
    match v {
        Value::Array(a) => a.clone(),
        _ => PhpArray::new(),
    }
}

fn end(stack: &[Value]) -> Value {
    stack.last().cloned().unwrap_or(Value::Bool(false))
}

/// The directive processors, in `self::$directive_processors` order.
const PROCESSORS: [&str; 9] = [
    "data-wp-interactive",
    "data-wp-router-region",
    "data-wp-context",
    "data-wp-bind",
    "data-wp-class",
    "data-wp-style",
    "data-wp-text",
    "data-wp-html",
    "data-wp-each",
];

/// Class name for `WP_Interactivity_Dangerous_HTML` tokens (WordPress 7.2).
pub const DANGEROUS_HTML_CLASS: &str = "WP_Interactivity_Dangerous_HTML";

/// `wp_interactivity_as_dangerous_html( string $html )` (WordPress 7.2).
///
/// Marks an HTML string as trusted for `data-wp-html` server directive processing.
/// The HTML is stored inside a `WP_Interactivity_Dangerous_HTML` token object
/// and is never emitted in JSON state (which instead encodes as `{"wpServerHtml":true}`).
pub fn wp_interactivity_as_dangerous_html(html: &[u8]) -> Value {
    let mut properties = PhpArray::new();
    properties.insert(key("html"), Value::String(html.to_vec()));
    Value::Object {
        class: DANGEROUS_HTML_CLASS.to_string(),
        properties,
    }
}

/// `WP_Interactivity_Dangerous_HTML::get_html( $value )` (WordPress 7.2).
///
/// Returns `Some(html)` only when `$value` is a live `WP_Interactivity_Dangerous_HTML`
/// token whose HTML string is present; returns `None` for any other value (including
/// plain strings or inert unserialized tokens).
pub fn wp_interactivity_dangerous_html_get_html(value: &Value) -> Option<Vec<u8>> {
    match value {
        Value::Object { class, properties } if class == DANGEROUS_HTML_CLASS => {
            match properties.get(&key("html")) {
                Some(Value::String(html)) => Some(html.clone()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `WP_Interactivity_Dangerous_HTML::jsonSerialize()` marker: `{"wpServerHtml":true}`.
pub fn wp_interactivity_dangerous_html_json_marker() -> PhpArray {
    let mut marker = PhpArray::new();
    marker.insert(key("wpServerHtml"), Value::Bool(true));
    marker
}

/// Replaces any `WP_Interactivity_Dangerous_HTML` token objects with their
/// `{"wpServerHtml":true}` marker before JSON serialization to the client.
fn sanitize_dangerous_html_for_json(value: &Value) -> Value {
    match value {
        Value::Object { class, .. } if class == DANGEROUS_HTML_CLASS => {
            Value::Array(wp_interactivity_dangerous_html_json_marker())
        }
        Value::Array(arr) => {
            let mut out = PhpArray::new();
            for (k, v) in arr.iter() {
                out.insert(k.clone(), sanitize_dangerous_html_for_json(v));
            }
            Value::Array(out)
        }
        other => other.clone(),
    }
}

/// `WP_Interactivity_API::is_reserved_word( string $name )` (WordPress 7.2).
fn is_reserved_word(name: &[u8]) -> bool {
    name == b"__proto__" || name == b"constructor" || name == b"prototype"
}

/// Matches `NAMESPACED_VALUE_REGEX` (`/^([\w\/-]+)::(.+)$/D`): returns `(namespace, rest)`.
fn split_namespaced_value(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    let sep = raw.windows(2).position(|w| w == b"::")?;
    if sep == 0 || sep + 2 >= raw.len() {
        return None;
    }
    let ns = &raw[..sep];
    let rest = &raw[sep + 2..];
    if !ns
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/'))
    {
        return None;
    }
    if rest.contains(&b'\n') {
        return None;
    }
    Some((ns, rest))
}

/// Generate a per-render 128-bit CSPRNG marker for `data-wp-html` placeholders.
fn generate_html_placeholder_marker() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS CSPRNG unavailable");
    let mut marker = String::with_capacity("wp-interactivity-dangerous-html-".len() + 32);
    marker.push_str("wp-interactivity-dangerous-html-");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut marker, "{b:02x}");
    }
    marker
}

/// Non-recursive single-use multi-replacement mirroring PHP's `strtr( $str, $pairs )`.
fn replace_placeholders(mut input: Vec<u8>, placeholders: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    if placeholders.is_empty() {
        return input;
    }
    let mut used = vec![false; placeholders.len()];
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        let mut matched = None;
        for (idx, (needle, replacement)) in placeholders.iter().enumerate() {
            if !used[idx] && !needle.is_empty() && input[i..].starts_with(needle) {
                used[idx] = true;
                matched = Some((needle.len(), replacement.as_slice()));
                break;
            }
        }
        if let Some((len, repl)) = matched {
            out.extend_from_slice(repl);
            i += len;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    input.clear();
    out
}

fn sanitize_srcset_bytes<C: UrlContext>(ctx: &mut C, raw: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(raw);
    let mut out = Vec::new();
    for candidate in text.split(',') {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(url_part) = parts.next() else {
            continue;
        };
        let escaped = wprs_formatting::url::esc_url(
            ctx,
            Value::String(url_part.as_bytes().to_vec()),
            Value::Null,
            Value::String(b"display".to_vec()),
        );
        let safe_url = match escaped {
            Ok(Value::String(s)) => s,
            _ => Vec::new(),
        };
        if safe_url.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.extend_from_slice(b", ");
        }
        out.extend_from_slice(&safe_url);
        for desc in parts {
            out.push(b' ');
            out.extend_from_slice(desc.as_bytes());
        }
    }
    out
}

#[derive(Debug, Clone)]
struct ClientDirectiveEntry {
    suffix: Option<Vec<u8>>,
    unique_id: Option<Vec<u8>>,
    value: Value,
}

#[derive(Debug, Clone)]
struct Entry {
    namespace: Value,
    value: Value,
    suffix: Option<Vec<u8>>,
    unique_id: Option<Vec<u8>>,
    attribute_name: Vec<u8>,
}

impl Entry {
    fn to_value(&self) -> Value {
        let opt = |o: &Option<Vec<u8>>| o.clone().map_or(Value::Null, Value::String);
        let mut a = PhpArray::new();
        a.insert(key("namespace"), self.namespace.clone());
        a.insert(key("value"), self.value.clone());
        a.insert(key("suffix"), opt(&self.suffix));
        a.insert(key("unique_id"), opt(&self.unique_id));
        a.insert(
            key("attribute_name"),
            Value::String(self.attribute_name.clone()),
        );
        Value::Array(a)
    }
}

pub struct ParsedDirective {
    pub prefix: Vec<u8>,
    pub suffix: Option<Vec<u8>>,
    pub unique_id: Option<Vec<u8>>,
}

type TagStack = Vec<(Vec<u8>, Vec<&'static str>)>;

#[derive(Default)]
pub struct InteractivityApi {
    pub state_data: PhpArray,
    pub config_data: PhpArray,
    pub derived_state_closures: PhpArray,
    pub has_processed_router_region: bool,
    pub script_modules_that_can_load_on_client_navigation: Vec<Vec<u8>>,
    namespace_stack: Option<Vec<Value>>,
    island_namespace_stack: Option<Vec<Option<Vec<u8>>>>,
    context_stack: Option<Vec<Value>>,
    current_element: Option<Value>,
    html_placeholder_marker: String,
    html_placeholders: Vec<(Vec<u8>, Vec<u8>)>,
    pub notices: Vec<DoingItWrong>,
    /// `get_self_link()` for the router region state.
    pub self_link: Vec<u8>,
}

impl InteractivityApi {
    pub fn new() -> Self {
        Self::default()
    }

    fn warn(&mut self, method: &str, message: String, version: &str) {
        self.notices.push(DoingItWrong {
            function: format!("WP_Interactivity_API::{method}"),
            message,
            version: version.to_string(),
        });
    }

    /// `state( ?string $store_namespace = null, ?array $state = null )`
    pub fn state(&mut self, store_namespace: Option<&[u8]>, state: Option<&PhpArray>) -> PhpArray {
        let mut ns: Vec<u8> = store_namespace.map(<[u8]>::to_vec).unwrap_or_default();
        if store_namespace.is_none_or(|n| n.is_empty() || n == b"0") {
            if state.is_some_and(|st| !st.is_empty()) {
                self.warn(
                    "state",
                    "The namespace is required when state data is passed.".into(),
                    "6.6.0",
                );
                return PhpArray::new();
            }
            if store_namespace.is_some() {
                self.warn(
                    "state",
                    "The namespace should be a non-empty string.".into(),
                    "6.6.0",
                );
                return PhpArray::new();
            }
            let Some(stack) = &self.namespace_stack else {
                self.warn(
                    "state",
                    "The namespace can only be omitted during directive processing.".into(),
                    "6.6.0",
                );
                return PhpArray::new();
            };
            ns = end(stack).to_string_bytes();
        }
        let k = Key::from_bytes(ns);
        if self.state_data.get(&k).is_none() {
            self.state_data
                .insert(k.clone(), Value::Array(PhpArray::new()));
        }
        if let Some(state) = state {
            let merged = array_replace_recursive(
                &arr_of(&self.state_data.get(&k).cloned().unwrap_or(Value::Null)),
                state,
            );
            self.state_data.insert(k.clone(), Value::Array(merged));
        }
        arr_of(&self.state_data.get(&k).cloned().unwrap_or(Value::Null))
    }

    /// `config( string $store_namespace, array $config = array() )`
    pub fn config(&mut self, store_namespace: &[u8], config: &PhpArray) -> PhpArray {
        let k = Key::from_bytes(store_namespace.to_vec());
        if self.config_data.get(&k).is_none() {
            self.config_data
                .insert(k.clone(), Value::Array(PhpArray::new()));
        }
        let merged = array_replace_recursive(
            &arr_of(&self.config_data.get(&k).cloned().unwrap_or(Value::Null)),
            config,
        );
        self.config_data.insert(k.clone(), Value::Array(merged));
        arr_of(&self.config_data.get(&k).cloned().unwrap_or(Value::Null))
    }

    /// `filter_script_module_interactivity_router_data( array $data )`
    pub fn filter_script_module_interactivity_router_data(&self, data: &PhpArray) -> PhpArray {
        let mut data = data.clone();
        let mut i18n = match data.get(&key("i18n")) {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        i18n.insert(key("loading"), s("Loading page, please wait."));
        i18n.insert(key("loaded"), s("Page Loaded."));
        data.insert(key("i18n"), Value::Array(i18n));
        data
    }

    /// `filter_script_module_interactivity_data( array $data )`
    pub fn filter_script_module_interactivity_data(&self, data: &PhpArray) -> PhpArray {
        if self.state_data.is_empty()
            && self.config_data.is_empty()
            && self.derived_state_closures.is_empty()
        {
            return data.clone();
        }
        let mut data = data.clone();
        let keep = |source: &PhpArray| {
            let mut out = PhpArray::new();
            for (k, v) in source.iter() {
                if !php_empty(v) {
                    out.insert(k.clone(), v.clone());
                }
            }
            out
        };
        let config = keep(&self.config_data);
        if !config.is_empty() {
            data.insert(key("config"), Value::Array(config));
        }
        let state = keep(&self.state_data);
        if !state.is_empty() {
            let sanitized = sanitize_dangerous_html_for_json(&Value::Array(state));
            data.insert(key("state"), sanitized);
        }
        let derived = keep(&self.derived_state_closures);
        if !derived.is_empty() {
            data.insert(key("derivedStateClosures"), Value::Array(derived));
        }
        data
    }

    /// `get_context( ?string $store_namespace = null )`
    pub fn get_context(&mut self, store_namespace: Option<&[u8]>) -> PhpArray {
        let Some(context_stack) = self.context_stack.clone() else {
            self.warn(
                "get_context",
                "The context can only be read during directive processing.".into(),
                "6.6.0",
            );
            return PhpArray::new();
        };
        let mut ns: Vec<u8> = store_namespace.map(<[u8]>::to_vec).unwrap_or_default();
        if store_namespace.is_none_or(|n| n.is_empty() || n == b"0") {
            if store_namespace.is_some() {
                self.warn(
                    "get_context",
                    "The namespace should be a non-empty string.".into(),
                    "6.6.0",
                );
                return PhpArray::new();
            }
            ns = end(self.namespace_stack.as_deref().unwrap_or(&[])).to_string_bytes();
        }
        let context = end(&context_stack);
        if !ns.is_empty()
            && ns != b"0"
            && !php_empty(&context)
            && let Value::Array(c) = &context
            && let Some(v) = c.get(&Key::from_bytes(ns)).filter(|v| **v != Value::Null)
        {
            return arr_of(v);
        }
        PhpArray::new()
    }

    /// `get_element()`: `None` is `null`.
    pub fn get_element(&mut self) -> Option<Value> {
        if self.current_element.is_none() {
            self.warn(
                "get_element",
                "The element can only be read during directive processing.".into(),
                "6.7.0",
            );
        }
        self.current_element.clone()
    }

    /// `add_hooks()`: the three filters it registers, as (hook name, method).
    pub fn hooks() -> [(&'static str, &'static str); 3] {
        [
            (
                "script_module_data_@wordpress/interactivity",
                "filter_script_module_interactivity_data",
            ),
            (
                "script_module_data_@wordpress/interactivity-router",
                "filter_script_module_interactivity_router_data",
            ),
            (
                "wp_script_attributes",
                "add_load_on_client_navigation_attribute_to_script_modules",
            ),
        ]
    }

    /// `add_load_on_client_navigation_attribute_to_script_modules( $attributes )`
    pub fn add_load_on_client_navigation_attribute_to_script_modules(
        &self,
        attributes: &Value,
    ) -> Value {
        let Value::Array(attrs) = attributes else {
            return attributes.clone();
        };
        let kind = attrs.get(&key("type")).filter(|v| **v != Value::Null);
        let id = attrs.get(&key("id")).filter(|v| **v != Value::Null);
        if let (Some(kind), Some(id)) = (kind, id)
            && *kind == s("module")
        {
            let id_bytes = id.to_string_bytes();
            let trimmed = id_bytes.strip_suffix(b"-js-module").unwrap_or(&id_bytes);
            if self
                .script_modules_that_can_load_on_client_navigation
                .iter()
                .any(|m| m == trimmed)
            {
                let mut options = PhpArray::new();
                options.insert(key("loadOnClientNavigation"), Value::Bool(true));
                let encoded = wp_json_encode(&Value::Array(options), 0, 512).unwrap_or_default();
                let mut out = attrs.clone();
                out.insert(key("data-wp-router-options"), Value::String(encoded));
                return Value::Array(out);
            }
        }
        attributes.clone()
    }

    /// `add_client_navigation_support_to_script_module( string $script_module_id )`
    pub fn add_client_navigation_support_to_script_module(&mut self, id: &[u8]) {
        if !self
            .script_modules_that_can_load_on_client_navigation
            .iter()
            .any(|m| m == id)
        {
            self.script_modules_that_can_load_on_client_navigation
                .push(id.to_vec());
        }
    }

    /// `process_directives( string $html )` (WordPress 7.2: re-entrant & `data-wp-html` placeholders).
    pub fn process_directives<C: HookContext + EscapeContext + UrlContext>(
        &mut self,
        ctx: &mut C,
        html: &[u8],
    ) -> Vec<u8> {
        if !html.windows(8).any(|w| w == b"data-wp-") {
            return html.to_vec();
        }
        let saved_ns = self.namespace_stack.replace(Vec::new());
        let saved_island = self.island_namespace_stack.replace(Vec::new());
        let saved_ctx = self.context_stack.replace(Vec::new());
        let saved_el = self.current_element.take();
        let saved_marker = std::mem::take(&mut self.html_placeholder_marker);
        let saved_placeholders = std::mem::take(&mut self.html_placeholders);

        let result = self.process_inner(ctx, html);
        let placeholders = std::mem::replace(&mut self.html_placeholders, saved_placeholders);

        self.namespace_stack = saved_ns;
        self.island_namespace_stack = saved_island;
        self.context_stack = saved_ctx;
        self.current_element = saved_el;
        self.html_placeholder_marker = saved_marker;

        match result {
            Some(processed) => replace_placeholders(processed, &placeholders),
            None => html.to_vec(),
        }
    }

    fn ns_stack(&mut self) -> &mut Vec<Value> {
        self.namespace_stack.get_or_insert_with(Vec::new)
    }

    fn island_ns_stack(&mut self) -> &mut Vec<Option<Vec<u8>>> {
        self.island_namespace_stack.get_or_insert_with(Vec::new)
    }

    fn ctx_stack(&mut self) -> &mut Vec<Value> {
        self.context_stack.get_or_insert_with(Vec::new)
    }

    /// `_process_directives( string $html )`: `None` is `null`.
    fn process_inner<C: HookContext + EscapeContext + UrlContext>(
        &mut self,
        ctx: &mut C,
        html: &[u8],
    ) -> Option<Vec<u8>> {
        let mut dp = DirectivesProcessor::new(html);
        let mut tag_stack: TagStack = Vec::new();
        let mut unbalanced = false;
        let namespace_stack_size = self.ns_stack().len();
        let island_namespace_stack_size = self.island_ns_stack().len();
        let context_stack_size = self.ctx_stack().len();
        let visit = Query {
            visit_closers: true,
            ..Query::default()
        };
        while dp.p.next_tag(Some(&visit)) {
            let tag_name = dp.p.get_tag().unwrap_or_default();
            if tag_name == b"SVG" || tag_name == b"MATH" {
                if dp
                    .p
                    .get_attribute_names_with_prefix(b"data-wp-")
                    .is_some_and(|n| !n.is_empty())
                {
                    let ns = end(self.namespace_stack.as_deref().unwrap_or(&[])).to_string_bytes();
                    self.warn(
                        "_process_directives",
                        format!(
                            "Interactivity directives were detected on an incompatible {} tag when processing \"{}\". These directives will be ignored in the server side render.",
                            String::from_utf8_lossy(&tag_name),
                            String::from_utf8_lossy(&ns)
                        ),
                        "6.6.0",
                    );
                }
                dp.skip_to_tag_closer(&mut self.notices);
                continue;
            }
            let directives_prefixes: Vec<&'static str>;
            if dp.p.is_tag_closer() {
                let top = tag_stack.last().cloned();
                match top {
                    Some((opening, prefixes)) if opening == tag_name => {
                        tag_stack.pop();
                        directives_prefixes = prefixes;
                    }
                    _ => {
                        unbalanced = true;
                        break;
                    }
                }
            } else {
                let Some(each_child) = dp.p.get_attribute_names_with_prefix(b"data-wp-each-child")
                else {
                    continue;
                };
                if !each_child.is_empty() {
                    dp.next_balanced_tag_closer_tag();
                    continue;
                }
                let mut prefixes: Vec<&'static str> = Vec::new();
                for name in
                    dp.p.get_attribute_names_with_prefix(b"data-wp-")
                        .unwrap_or_default()
                {
                    let Some(parsed) = Self::parse_directive_name(&name) else {
                        continue;
                    };
                    let full = [b"data-wp-".as_slice(), &parsed.prefix].concat();
                    if let Some(p) = PROCESSORS.iter().find(|p| p.as_bytes() == full.as_slice()) {
                        prefixes.push(p);
                    }
                }
                if dp.has_and_visits_its_closer_tag() {
                    tag_stack.push((tag_name.clone(), prefixes.clone()));
                }
                directives_prefixes = prefixes;
            }
            if directives_prefixes.is_empty() {
                continue;
            }
            let enter = !dp.p.is_tag_closer();
            let exit = dp.p.is_tag_closer() || !dp.has_and_visits_its_closer_tag();
            let mut element_attrs = PhpArray::new();
            for name in
                dp.p.get_attribute_names_with_prefix(b"")
                    .unwrap_or_default()
            {
                let value = match dp.p.get_attribute(&name) {
                    Some(Attribute::True) => Value::Bool(true),
                    Some(Attribute::Value(v)) => Value::String(v),
                    None => Value::Null,
                };
                element_attrs.insert(Key::from_bytes(name), value);
            }
            let mut element = PhpArray::new();
            element.insert(key("attributes"), Value::Array(element_attrs));
            self.current_element = Some(Value::Array(element));
            let mut is_content_consumed = false;
            for (mode, mut should_run) in [("enter", enter), ("exit", exit)] {
                if mode == "exit" && is_content_consumed {
                    tag_stack.pop();
                    should_run = true;
                }
                if !should_run {
                    continue;
                }
                let order: Vec<&'static str> = if mode == "enter" {
                    PROCESSORS.to_vec()
                } else {
                    PROCESSORS.iter().rev().copied().collect()
                };
                for prefix in order
                    .into_iter()
                    .filter(|p| directives_prefixes.contains(p))
                {
                    self.run_processor(ctx, prefix, &mut dp, mode, &mut tag_stack);
                    if mode == "enter" && dp.p.is_tag_closer() {
                        is_content_consumed = prefix != "data-wp-each";
                        break;
                    }
                }
            }
            self.current_element = None;
        }
        if unbalanced {
            self.ns_stack().truncate(namespace_stack_size);
            self.island_ns_stack().truncate(island_namespace_stack_size);
            self.ctx_stack().truncate(context_stack_size);
        }
        if unbalanced || !tag_stack.is_empty() {
            return None;
        }
        Some(dp.p.get_updated_html())
    }

    fn run_processor<C: HookContext + EscapeContext + UrlContext>(
        &mut self,
        ctx: &mut C,
        prefix: &str,
        dp: &mut DirectivesProcessor,
        mode: &str,
        tag_stack: &mut TagStack,
    ) {
        match prefix {
            "data-wp-interactive" => self.data_wp_interactive_processor(&mut dp.p, mode),
            "data-wp-router-region" => self.data_wp_router_region_processor(mode),
            "data-wp-context" => self.data_wp_context_processor(&mut dp.p, mode),
            "data-wp-bind" => self.data_wp_bind_processor(ctx, &mut dp.p, mode),
            "data-wp-class" => self.data_wp_class_processor(&mut dp.p, mode),
            "data-wp-style" => self.data_wp_style_processor(&mut dp.p, mode),
            "data-wp-text" => self.data_wp_text_processor(ctx, dp, mode),
            "data-wp-html" => self.data_wp_html_processor(ctx, dp, mode),
            "data-wp-each" => self.data_wp_each_processor(ctx, dp, mode, tag_stack),
            _ => {}
        }
    }

    /// `parse_directive_name( string $directive_name )`
    pub fn parse_directive_name(directive_name: &[u8]) -> Option<ParsedDirective> {
        let name: &[u8] = directive_name.get(8..).unwrap_or(&[]);
        if name.is_empty()
            || !name
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return None;
        }
        let suffix_index = name.windows(2).position(|w| w == b"--");
        if suffix_index == Some(0) || name[0] == b'-' {
            return None;
        }
        let Some(suffix_index) = suffix_index else {
            return Some(ParsedDirective {
                prefix: name.to_vec(),
                suffix: None,
                unique_id: None,
            });
        };
        let prefix = name[..suffix_index].to_vec();
        let remaining = &name[suffix_index..];
        let dashes = remaining.iter().take_while(|b| **b == b'-').count();
        let none_if_empty = |v: &[u8]| if v.is_empty() { None } else { Some(v.to_vec()) };
        if dashes == 3 {
            return Some(ParsedDirective {
                prefix,
                suffix: None,
                unique_id: none_if_empty(&remaining[3..]),
            });
        }
        let suffix = &remaining[2..];
        if let Some(uid_index) = suffix.windows(3).position(|w| w == b"---")
            && suffix.get(uid_index + 3) != Some(&b'-')
        {
            return Some(ParsedDirective {
                prefix,
                suffix: none_if_empty(&suffix[..uid_index]),
                unique_id: none_if_empty(&suffix[uid_index + 3..]),
            });
        }
        Some(ParsedDirective {
            prefix,
            suffix: none_if_empty(suffix),
            unique_id: None,
        })
    }

    /// `extract_directive_value( $directive_value, $default_namespace = null )`: (namespace, value).
    pub fn extract_directive_value(
        directive_value: &Value,
        default_namespace: Option<&[u8]>,
    ) -> (Value, Value) {
        let default = default_namespace.map_or(Value::Null, |d| Value::String(d.to_vec()));
        if php_empty(directive_value) || matches!(directive_value, Value::Bool(_)) {
            return (default, Value::Null);
        }
        let mut namespace = default;
        let mut text = directive_value.to_string_bytes();
        // preg_match( '/^([\w\-_\/]+)::./', $directive_value )
        let run = text
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/'))
            .count();
        if run > 0
            && text[run..].starts_with(b"::")
            && text.get(run + 2).is_some_and(|b| *b != b'\n')
        {
            namespace = Value::String(text[..run].to_vec());
            text = text[run + 2..].to_vec();
        }
        let decoded = json_decode_bytes(&text, true).unwrap_or(Value::Null);
        if decoded != Value::Null || text == b"null" {
            return (namespace, decoded);
        }
        (namespace, Value::String(text))
    }

    /// `get_directive_entries( WP_Interactivity_API_Directives_Processor $p, string $prefix )`
    fn get_directive_entries(&self, p: &mut TagProcessor, prefix: &str) -> Vec<Entry> {
        let attr_prefix = format!("data-wp-{prefix}");
        let Some(names) = p.get_attribute_names_with_prefix(attr_prefix.as_bytes()) else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for name in names {
            let Some(parsed) = Self::parse_directive_name(&name) else {
                continue;
            };
            if parsed.prefix != prefix.as_bytes() {
                continue;
            }
            let value = match p.get_attribute(&name) {
                None => continue,
                Some(Attribute::True) => Value::Bool(true),
                Some(Attribute::Value(v)) => Value::String(v),
            };
            let default_namespace = self
                .namespace_stack
                .as_ref()
                .and_then(|st| st.last())
                .and_then(|v| match v {
                    Value::String(b) => Some(b.clone()),
                    _ => None,
                });
            let (namespace, value) =
                Self::extract_directive_value(&value, default_namespace.as_deref());
            entries.push(Entry {
                namespace,
                value,
                suffix: parsed.suffix,
                unique_id: parsed.unique_id,
                attribute_name: name,
            });
        }
        entries.sort_by(|a, b| {
            let a_suffix = a.suffix.clone().unwrap_or_default();
            let b_suffix = b.suffix.clone().unwrap_or_default();
            if a_suffix != b_suffix {
                return spaceship(&a_suffix, &b_suffix);
            }
            spaceship(
                &a.unique_id.clone().unwrap_or_default(),
                &b.unique_id.clone().unwrap_or_default(),
            )
        });
        entries
    }

    /// `kebab_to_camel_case( string $str )`
    pub fn kebab_to_camel_case(input: &[u8]) -> Vec<u8> {
        let mut trimmed = input.to_vec();
        while trimmed.last() == Some(&b'-') {
            trimmed.pop();
        }
        let lower = trimmed.to_ascii_lowercase();
        let mut out = Vec::with_capacity(lower.len());
        let mut i = 0;
        while i < lower.len() {
            if lower[i] == b'-' && lower.get(i + 1).is_some_and(u8::is_ascii_lowercase) {
                out.push(lower[i + 1].to_ascii_uppercase());
                i += 2;
            } else {
                out.push(lower[i]);
                i += 1;
            }
        }
        if let Some(first) = out.first_mut() {
            *first = first.to_ascii_lowercase();
        }
        out
    }

    /// Runs the closure model of a derived state value.
    fn call_closure(&mut self, closure: &Value) -> Result<Value, ()> {
        let Value::Object { properties, .. } = closure else {
            return Ok(Value::Null);
        };
        if properties.get(&key("throws")).is_some_and(Value::to_bool) {
            return Err(());
        }
        if let Some(call) = properties.get(&key("call")) {
            let ns = properties
                .get(&key("ns"))
                .filter(|v| **v != Value::Null)
                .map(Value::to_string_bytes);
            return Ok(match call.to_string_bytes().as_slice() {
                b"get_context" => Value::Array(self.get_context(ns.as_deref())),
                b"state" => Value::Array(self.state(ns.as_deref(), None)),
                b"get_element" => self.get_element().unwrap_or(Value::Null),
                _ => Value::Null,
            });
        }
        Ok(properties
            .get(&key("returns"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// `evaluate( $entry )`
    fn evaluate(&mut self, entry: &Entry) -> Value {
        let context = end(self.context_stack.as_deref().unwrap_or(&[]));
        let ns = entry.namespace.clone();
        let path_value = entry.value.clone();
        if php_empty(&ns) || php_empty(&path_value) {
            let encoded = wp_json_encode(&entry.to_value(), 0, 512).unwrap_or_default();
            self.warn(
                "evaluate",
                format!(
                    "Namespace or reference path cannot be empty. Directive value referenced: {}",
                    String::from_utf8_lossy(&encoded)
                ),
                "6.6.0",
            );
            return Value::Null;
        }
        let ns_key = Key::from_bytes(ns.to_string_bytes());
        let mut store = PhpArray::new();
        store.insert(
            key("state"),
            self.state_data
                .get(&ns_key)
                .cloned()
                .unwrap_or(Value::Array(PhpArray::new())),
        );
        let ctx_value = match &context {
            Value::Array(c) => c
                .get(&ns_key)
                .cloned()
                .filter(|v| *v != Value::Null)
                .unwrap_or(Value::Array(PhpArray::new())),
            _ => Value::Array(PhpArray::new()),
        };
        store.insert(key("context"), ctx_value);
        let mut path = path_value.to_string_bytes();
        let negate = matches!(path_value, Value::String(_)) && path.first() == Some(&b'!');
        if negate {
            path.remove(0);
        }
        let segments: Vec<Vec<u8>> = path.split(|b| *b == b'.').map(<[u8]>::to_vec).collect();
        let mut current = Value::Array(store);
        for (index, segment) in segments.iter().enumerate() {
            if segment == b"length" {
                if let Value::Array(a) = &current
                    && is_list(a)
                {
                    current = Value::Int(a.iter().count() as i64);
                    break;
                }
                if let Value::String(text) = &current {
                    current = Value::Int(text.len() as i64);
                    break;
                }
            }
            let seg_key = Key::from_bytes(segment.clone());
            let next = match &current {
                Value::Array(a) => a.get(&seg_key).filter(|v| **v != Value::Null).cloned(),
                Value::Object { properties, .. } => properties
                    .get(&seg_key)
                    .filter(|v| **v != Value::Null)
                    .cloned(),
                _ => None,
            };
            let Some(next) = next else {
                current = Value::Null;
                break;
            };
            current = next;
            if matches!(&current, Value::Object { class, .. } if class == "Closure") {
                let closure = current.clone();
                self.ns_stack().push(ns.clone());
                let result = self.call_closure(&closure);
                self.ns_stack().pop();
                match result {
                    Ok(value) => {
                        current = value;
                        let slot_key = ns_key.clone();
                        let mut list = match self.derived_state_closures.get(&slot_key) {
                            Some(Value::Array(a)) => a.clone(),
                            _ => PhpArray::new(),
                        };
                        let current_path = segments[..=index].join(&b'.');
                        if !list
                            .iter()
                            .any(|(_, v)| *v == Value::String(current_path.clone()))
                        {
                            let next_index = list.iter().count() as i64;
                            list.insert(Key::Int(next_index), Value::String(current_path));
                        }
                        self.derived_state_closures
                            .insert(slot_key, Value::Array(list));
                    }
                    Err(()) => {
                        self.warn(
                            "evaluate",
                            format!(
                                "Uncaught error executing a derived state callback with path \"{}\" and namespace \"{}\".",
                                String::from_utf8_lossy(&path),
                                String::from_utf8_lossy(&ns.to_string_bytes())
                            ),
                            "6.6.0",
                        );
                        return Value::Null;
                    }
                }
            }
        }
        if negate {
            Value::Bool(!current.to_bool())
        } else {
            current
        }
    }

    /// `data_wp_interactive_processor( $p, $mode )`
    fn data_wp_interactive_processor(&mut self, p: &mut TagProcessor, mode: &str) {
        if mode == "exit" {
            self.ns_stack().pop();
            self.island_ns_stack().pop();
            return;
        }
        let attribute_value = p.get_attribute(b"data-wp-interactive");
        let mut new_namespace: Option<Vec<u8>> = None;
        let mut decoded_json: Option<PhpArray> = None;
        if let Some(Attribute::Value(ref text)) = attribute_value
            && !text.is_empty()
            && text != b"0"
        {
            match json_decode_bytes(text, true) {
                Ok(Value::Array(decoded)) => {
                    new_namespace = decoded
                        .get(&key("namespace"))
                        .filter(|v| **v != Value::Null)
                        .map(Value::to_string_bytes);
                    decoded_json = Some(decoded);
                }
                _ => new_namespace = Some(text.clone()),
            }
        }
        let valid = new_namespace.as_ref().is_some_and(|ns| {
            !ns.is_empty()
                && ns.as_slice() != b"0"
                && ns
                    .first()
                    .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/'))
        });
        let pushed = if valid {
            Value::String(new_namespace.unwrap_or_default())
        } else {
            end(self.namespace_stack.as_deref().unwrap_or(&[]))
        };
        self.ns_stack().push(pushed);

        // WordPress 7.2: track island_namespace_stack for `data-wp-html`.
        let Some(attr) = attribute_value else {
            let enclosing = self.island_ns_stack().last().cloned().flatten();
            self.island_ns_stack().push(enclosing);
            return;
        };
        let mut island_namespace: Option<Vec<u8>> = match attr {
            Attribute::Value(text) => {
                let starts_with_brace = text
                    .iter()
                    .find(|b| !b.is_ascii_whitespace())
                    .is_some_and(|b| *b == b'{');
                if starts_with_brace && let Some(ref decoded) = decoded_json {
                    match decoded.get(&key("namespace")) {
                        Some(Value::String(ns)) => Some(ns.clone()),
                        _ => None,
                    }
                } else {
                    Some(text)
                }
            }
            Attribute::True => None,
        };
        if let Some(ref ns) = island_namespace
            && (ns.is_empty() || is_reserved_word(ns))
        {
            island_namespace = None;
        }
        self.island_ns_stack().push(island_namespace);
    }

    /// `data_wp_context_processor( $p, $mode )`
    fn data_wp_context_processor(&mut self, p: &mut TagProcessor, mode: &str) {
        if mode == "exit" {
            self.ctx_stack().pop();
            return;
        }
        let entries = self.get_directive_entries(p, "context");
        let top = end(self.context_stack.as_deref().unwrap_or(&[]));
        let mut context = if top == Value::Bool(false) {
            PhpArray::new()
        } else {
            arr_of(&top)
        };
        for entry in entries {
            if entry.suffix.is_some() || entry.namespace == Value::Null {
                continue;
            }
            let mut repl = PhpArray::new();
            repl.insert(
                Key::from_bytes(entry.namespace.to_string_bytes()),
                match &entry.value {
                    Value::Array(a) => Value::Array(a.clone()),
                    _ => Value::Array(PhpArray::new()),
                },
            );
            context = array_replace_recursive(&context, &repl);
        }
        self.ctx_stack().push(Value::Array(context));
    }

    /// `is_bindable_object_attribute( string $attribute_name )`
    pub fn is_bindable_object_attribute(attribute_name: &[u8]) -> bool {
        let n = attribute_name.to_ascii_lowercase();
        n.starts_with(b"aria-")
            || (n.starts_with(b"data-") && !n.starts_with(b"data-wp-"))
            || [
                "class", "dir", "height", "hidden", "id", "lang", "role", "style", "tabindex",
                "title", "width",
            ]
            .iter()
            .any(|a| a.as_bytes() == n.as_slice())
    }

    fn escaped<C: EscapeContext>(ctx: &mut C, value: &[u8], attr: bool) -> Vec<u8> {
        let r = if attr {
            esc_attr(ctx, value)
        } else {
            esc_html(ctx, value)
        };
        r.map(|v| v.to_string_bytes()).unwrap_or_default()
    }

    /// `data_wp_bind_processor( $p, $mode )`
    fn data_wp_bind_processor<C: HookContext + EscapeContext + UrlContext>(
        &mut self,
        ctx: &mut C,
        p: &mut TagProcessor,
        mode: &str,
    ) {
        if mode != "enter" {
            return;
        }
        let event_handler_prefix = b"data-wp-bind--on";
        for entry in self.get_directive_entries(p, "bind") {
            // WordPress 7.2: remove event handler bind directives.
            if entry.attribute_name.starts_with(event_handler_prefix) {
                p.remove_attribute(&entry.attribute_name);
                let instead = Self::escaped(
                    ctx,
                    &[
                        b"data-wp-on--".as_slice(),
                        &entry.attribute_name[event_handler_prefix.len()..],
                    ]
                    .concat(),
                    true,
                );
                self.warn(
                    "data_wp_bind_processor",
                    format!(
                        "Binding event handler attributes is not supported. Please use \"{}\" instead.",
                        String::from_utf8_lossy(&instead)
                    ),
                    "6.9.2",
                );
                continue;
            }
            let Some(suffix) = entry
                .suffix
                .clone()
                .filter(|x| !x.is_empty() && x.as_slice() != b"0")
            else {
                continue;
            };
            if entry.unique_id.is_some() {
                continue;
            }
            if p.get_tag().as_deref() == Some(b"OBJECT")
                && !Self::is_bindable_object_attribute(&suffix)
            {
                p.remove_attribute(&entry.attribute_name);
                let shown = Self::escaped(ctx, &suffix, false);
                self.warn(
                    "data_wp_bind_processor",
                    format!(
                        "The \"{}\" attribute cannot be bound on an \"object\" element, so the binding was ignored.",
                        String::from_utf8_lossy(&shown)
                    ),
                    "7.1.4",
                );
                continue;
            }
            let mut result = self.evaluate(&entry);
            if matches!(result, Value::Object { .. }) {
                // Plain data objects round-trip through JSON; only arrays remain non-scalar.
                result = Value::Null;
            }
            if result != Value::Null {
                let scalar = matches!(
                    result,
                    Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::String(_)
                );
                if !scalar {
                    let shown = Self::escaped(ctx, &suffix, false);
                    self.warn(
                        "data_wp_bind_processor",
                        format!(
                            "Attempted to bind a non-scalar value to the \"{}\" attribute. Ensure the state/context property or the derived state closure resolves to a string, number, or boolean.",
                            String::from_utf8_lossy(&shown)
                        ),
                        "7.1.0",
                    );
                    result = Value::Null;
                } else if matches!(result, Value::Int(_) | Value::Float(_)) {
                    if matches!(result, Value::Float(f) if !f.is_finite()) {
                        let shown = Self::escaped(ctx, &suffix, false);
                        self.warn(
                            "data_wp_bind_processor",
                            format!(
                                "Attempted to bind a non-finite number to the \"{}\" attribute. Ensure the state/context property or the derived state closure resolves to a finite number or a string.",
                                String::from_utf8_lossy(&shown)
                            ),
                            "7.1.0",
                        );
                        result = Value::Null;
                    } else {
                        result = Value::String(wp_json_encode(&result, 0, 512).unwrap_or_default());
                    }
                }
            }
            let aria_like = suffix.len() > 5 && suffix[4] == b'-';
            if result != Value::Null && (result != Value::Bool(false) || aria_like) {
                if matches!(result, Value::Bool(_)) && aria_like {
                    result = s(if result.to_bool() { "true" } else { "false" });
                }
                let _ = match &result {
                    Value::Bool(b) => set_attribute(ctx, p, &suffix, AttributeValue::Bool(*b)),
                    other if suffix.eq_ignore_ascii_case(b"srcset") => {
                        let safe = sanitize_srcset_bytes(ctx, &other.to_string_bytes());
                        set_attribute(ctx, p, &suffix, AttributeValue::Text(safe))
                    }
                    other => set_attribute(
                        ctx,
                        p,
                        &suffix,
                        AttributeValue::Text(other.to_string_bytes()),
                    ),
                };
            } else {
                p.remove_attribute(&suffix);
            }
        }
    }

    /// `data_wp_class_processor( $p, $mode )`
    fn data_wp_class_processor(&mut self, p: &mut TagProcessor, mode: &str) {
        if mode != "enter" {
            return;
        }
        for entry in self.get_directive_entries(p, "class") {
            let Some(suffix) = entry
                .suffix
                .clone()
                .filter(|x| !x.is_empty() && x.as_slice() != b"0")
            else {
                continue;
            };
            let class_name = match &entry.unique_id {
                Some(id) if !id.is_empty() && id.as_slice() != b"0" => {
                    [suffix.as_slice(), b"---", id].concat()
                }
                _ => suffix,
            };
            if class_name.is_empty() || class_name == b"0" {
                return;
            }
            if self.evaluate(&entry).to_bool() {
                p.add_class(&class_name);
            } else {
                p.remove_class(&class_name);
            }
        }
    }

    /// `merge_style_property( string $style_attribute_value, string $style_property_name, $style_property_value )`
    pub fn merge_style_property(
        style_attribute_value: &[u8],
        name: &[u8],
        value: &Value,
    ) -> Vec<u8> {
        let trim = |b: &[u8]| {
            let set = b" \n\r\t\x0b\0";
            let start = b.iter().position(|c| !set.contains(c)).unwrap_or(b.len());
            let end = b
                .iter()
                .rposition(|c| !set.contains(c))
                .map_or(start, |i| i + 1);
            b[start..end].to_vec()
        };
        let mut result: Vec<Vec<u8>> = Vec::new();
        let new_value: Option<Vec<u8>> = if php_empty(value) {
            None
        } else {
            let mut v = trim(&value.to_string_bytes());
            while v.last() == Some(&b';') {
                v.pop();
            }
            if v.is_empty() || v == b"0" {
                None
            } else {
                Some(v)
            }
        };
        let new_property = new_value.map_or_else(Vec::new, |v| [name, b":", &v, b";"].concat());
        for assignment in style_attribute_value.split(|b| *b == b';') {
            let t = trim(assignment);
            if t.is_empty() || t == b"0" {
                continue;
            }
            let mut parts = assignment.split(|b| *b == b':');
            let n = parts.next().unwrap_or_default();
            let v = parts.next().unwrap_or_default();
            if trim(n) != name {
                result.push([trim(n).as_slice(), b":", trim(v).as_slice(), b";"].concat());
            }
        }
        result.push(new_property);
        result.concat()
    }

    /// `data_wp_style_processor( $p, $mode )`
    fn data_wp_style_processor(&mut self, p: &mut TagProcessor, mode: &str) {
        if mode != "enter" {
            return;
        }
        for entry in self.get_directive_entries(p, "style") {
            let Some(property) = entry
                .suffix
                .clone()
                .filter(|x| !x.is_empty() && x.as_slice() != b"0")
            else {
                continue;
            };
            if entry.unique_id.is_some() {
                continue;
            }
            let property_value = self.evaluate(&entry);
            let style = match p.get_attribute(b"style") {
                Some(Attribute::Value(v)) if !v.is_empty() && v != b"0" => v,
                _ => Vec::new(),
            };
            if property_value.to_bool() || !style.is_empty() {
                let merged = Self::merge_style_property(&style, &property, &property_value);
                if !merged.is_empty() && merged != b"0" {
                    p.set_attribute(b"style", AttributeValue::Text(merged));
                } else {
                    p.remove_attribute(b"style");
                }
            }
        }
    }

    /// `data_wp_text_processor( $p, $mode )`
    fn data_wp_text_processor<C: HookContext + EscapeContext + UrlContext>(
        &mut self,
        ctx: &mut C,
        dp: &mut DirectivesProcessor,
        mode: &str,
    ) {
        if mode != "enter" {
            return;
        }
        let entries = self.get_directive_entries(&mut dp.p, "text");
        let valid = entries
            .into_iter()
            .find(|e| e.suffix.is_none() && e.unique_id.is_none() && !php_empty(&e.value));
        let Some(entry) = valid else {
            return;
        };
        let result = self.evaluate(&entry);
        let is_string_or_numeric =
            matches!(result, Value::String(_) | Value::Int(_) | Value::Float(_));
        if is_string_or_numeric {
            let escaped = Self::escaped(ctx, &result.to_string_bytes(), false);
            dp.set_content_between_balanced_tags(ctx, &escaped);
        } else {
            dp.set_content_between_balanced_tags(ctx, b"");
        }
    }

    /// `data_wp_html_processor( $p, $mode )` (WordPress 7.2).
    fn data_wp_html_processor<C: HookContext + EscapeContext + UrlContext>(
        &mut self,
        ctx: &mut C,
        dp: &mut DirectivesProcessor,
        mode: &str,
    ) {
        if mode != "enter" {
            return;
        }
        let directives = self.get_client_directives(&mut dp.p);
        let Some(html_entries) = directives.get(b"html".as_slice()) else {
            return;
        };
        if html_entries.is_empty() {
            return;
        }
        for conflicting in ["text", "each", "router-region"] {
            if directives
                .get(conflicting.as_bytes())
                .is_some_and(|v| !v.is_empty())
            {
                let shown = Self::escaped(ctx, format!("data-wp-{conflicting}").as_bytes(), false);
                self.warn(
                    "data_wp_html_processor",
                    format!(
                        "The \"data-wp-html\" directive cannot be combined with the \"{}\" directive on the same element. The \"data-wp-html\" directive is ignored.",
                        String::from_utf8_lossy(&shown)
                    ),
                    "7.2.0",
                );
                return;
            }
        }
        let Some(host_entry) = html_entries
            .iter()
            .find(|e| e.suffix.is_none() && e.unique_id.is_none())
        else {
            return;
        };
        if !dp.has_and_visits_its_closer_tag() {
            let tag_lower = dp.p.get_tag().unwrap_or_default().to_ascii_lowercase();
            let shown = Self::escaped(ctx, &tag_lower, false);
            self.warn(
                "data_wp_html_processor",
                format!(
                    "The \"data-wp-html\" directive is not supported on <{}> elements. The directive is ignored.",
                    String::from_utf8_lossy(&shown)
                ),
                "7.2.0",
            );
            return;
        }
        let result = self.resolve_html_reference(&host_entry.value);
        let html = wp_interactivity_dangerous_html_get_html(&result);
        if html.is_none() && result != Value::Null {
            self.warn(
                "data_wp_html_processor",
                "The \"data-wp-html\" directive requires a reference that resolves to the value returned by wp_interactivity_as_dangerous_html(). Other values, such as strings of HTML, are not rendered and the content of the element is removed.".into(),
                "7.2.0",
            );
        }
        let Some(html) = html else {
            dp.skip_to_balanced_tag_closer(b"");
            return;
        };
        if self.html_placeholder_marker.is_empty() {
            self.html_placeholder_marker = generate_html_placeholder_marker();
        }
        let placeholder = format!(
            "<!--{}:{}-->",
            self.html_placeholder_marker,
            self.html_placeholders.len()
        )
        .into_bytes();
        if dp.skip_to_balanced_tag_closer(&placeholder) {
            self.html_placeholders.push((placeholder, html));
        }
    }

    /// `get_client_directives( $p )` (WordPress 7.2).
    fn get_client_directives(
        &self,
        p: &mut TagProcessor,
    ) -> std::collections::HashMap<Vec<u8>, Vec<ClientDirectiveEntry>> {
        let mut directives: std::collections::HashMap<Vec<u8>, Vec<ClientDirectiveEntry>> =
            std::collections::HashMap::new();
        for attr_name in p
            .get_attribute_names_with_prefix(b"data-wp-")
            .unwrap_or_default()
        {
            let Some(parsed) = Self::parse_directive_name(&attr_name) else {
                continue;
            };
            let mut name_parts: Vec<&[u8]> = vec![parsed.prefix.as_slice()];
            if let Some(ref suffix) = parsed.suffix {
                let mut start = 0;
                while let Some(pos) = suffix[start..].windows(2).position(|w| w == b"--") {
                    name_parts.push(&suffix[start..start + pos]);
                    start += pos + 2;
                }
                name_parts.push(&suffix[start..]);
            }
            if let Some(ref uid) = parsed.unique_id {
                name_parts.push(uid.as_slice());
            }
            let has_reserved = name_parts.iter().any(|part| {
                let trimmed = {
                    let s = part.iter().position(|b| *b != b'-').unwrap_or(part.len());
                    let e = part.iter().rposition(|b| *b != b'-').map_or(s, |i| i + 1);
                    &part[s..e]
                };
                is_reserved_word(&trimmed.to_ascii_lowercase())
            });
            if has_reserved {
                continue;
            }
            let value = match p.get_attribute(&attr_name) {
                Some(Attribute::True) => Value::Bool(true),
                Some(Attribute::Value(v)) => {
                    if let Some((ns, _)) = split_namespaced_value(&v)
                        && is_reserved_word(ns)
                    {
                        continue;
                    }
                    Value::String(v)
                }
                None => continue,
            };
            directives
                .entry(parsed.prefix)
                .or_default()
                .push(ClientDirectiveEntry {
                    suffix: parsed.suffix,
                    unique_id: parsed.unique_id,
                    value,
                });
        }
        directives
    }

    /// `resolve_html_reference( $reference )` (WordPress 7.2).
    fn resolve_html_reference(&mut self, reference: &Value) -> Value {
        let Value::String(ref_bytes) = reference else {
            return Value::Null;
        };
        let (namespace, mut path): (Option<Vec<u8>>, &[u8]) =
            if let Some((ns, rest)) = split_namespaced_value(ref_bytes) {
                (Some(ns.to_vec()), rest)
            } else {
                let ns = self
                    .island_namespace_stack
                    .as_ref()
                    .and_then(|st| st.last())
                    .cloned()
                    .flatten();
                (ns, ref_bytes.as_slice())
            };
        let mut should_negate = false;
        if let Some(rest) = path.strip_prefix(b"!") {
            path = rest;
            should_negate = !path.is_empty();
        }
        let value = if path.is_empty()
            || path.starts_with(b"!")
            || path.split(|b| *b == b'.').any(is_reserved_word)
        {
            Value::Null
        } else {
            let entry = Entry {
                namespace: namespace.map_or(Value::Null, Value::String),
                value: Value::String(path.to_vec()),
                suffix: None,
                unique_id: None,
                attribute_name: b"data-wp-html".to_vec(),
            };
            self.evaluate(&entry)
        };
        if should_negate {
            Value::Bool(!value.to_bool())
        } else {
            value
        }
    }

    /// `data_wp_router_region_processor( $p, $mode )`: marks the region and records the router URL.
    fn data_wp_router_region_processor(&mut self, mode: &str) {
        if mode == "enter" && !self.has_processed_router_region {
            self.has_processed_router_region = true;
            let mut url = PhpArray::new();
            url.insert(key("url"), Value::String(self.self_link.clone()));
            self.state(Some(b"core/router"), Some(&url));
        }
    }

    /// `data_wp_each_processor( $p, $mode, array &$tag_stack )`
    fn data_wp_each_processor<C: HookContext + EscapeContext + UrlContext>(
        &mut self,
        ctx: &mut C,
        dp: &mut DirectivesProcessor,
        mode: &str,
        tag_stack: &mut TagStack,
    ) {
        if mode != "enter" || dp.p.get_tag().as_deref() != Some(b"TEMPLATE") {
            return;
        }
        let entries = self.get_directive_entries(&mut dp.p, "each");
        if entries.len() != 1 {
            return;
        }
        let entry = entries[0].clone();
        if entry.unique_id.is_some() {
            return;
        }
        let item_name = entry
            .suffix
            .as_deref()
            .map_or_else(|| b"item".to_vec(), Self::kebab_to_camel_case);
        let result = self.evaluate(&entry);
        let inner_content = dp
            .get_content_between_balanced_template_tags()
            .unwrap_or_default();
        let template_end = b"data-wp-each: template end";
        dp.p.set_bookmark(template_end);
        dp.p.next_tag(None);
        let manual_sdp = match dp.p.get_attribute(b"data-wp-each-child") {
            Some(Attribute::True) => true,
            Some(Attribute::Value(v)) => !v.is_empty() && v != b"0",
            None => false,
        };
        dp.p.seek(template_end);
        dp.p.release_bookmark(template_end);
        let trimmed = {
            let set = b" \n\r\t\x0b\0";
            let start = inner_content
                .iter()
                .position(|c| !set.contains(c))
                .unwrap_or(inner_content.len());
            let end = inner_content
                .iter()
                .rposition(|c| !set.contains(c))
                .map_or(start, |i| i + 1);
            inner_content[start..end].to_vec()
        };
        let list = match &result {
            Value::Array(a) if !a.is_empty() && is_list(a) => Some(a.clone()),
            _ => None,
        };
        let Some(list) = list.filter(|_| {
            !manual_sdp && trimmed.first() == Some(&b'<') && trimmed.last() == Some(&b'>')
        }) else {
            tag_stack.pop();
            return;
        };
        const MAX_EACH_DEPTH: usize = 16;
        const MAX_EACH_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
        if self.ctx_stack().len() >= MAX_EACH_DEPTH {
            tag_stack.pop();
            return;
        }
        let mut processed_content = Vec::new();
        for (_, item) in list.iter() {
            if processed_content.len() >= MAX_EACH_OUTPUT_BYTES {
                break;
            }
            let top = end(self.context_stack.as_deref().unwrap_or(&[]));
            let base = if top == Value::Bool(false) {
                PhpArray::new()
            } else {
                arr_of(&top)
            };
            let mut inner = PhpArray::new();
            inner.insert(Key::from_bytes(item_name.clone()), item.clone());
            let mut repl = PhpArray::new();
            repl.insert(
                Key::from_bytes(entry.namespace.to_string_bytes()),
                Value::Array(inner),
            );
            self.ctx_stack()
                .push(Value::Array(array_replace_recursive(&base, &repl)));
            let Some(processed_item) = self.process_inner(ctx, &inner_content) else {
                self.ctx_stack().pop();
                return;
            };
            let mut i = DirectivesProcessor::new(&processed_item);
            let child_value = [
                entry.namespace.to_string_bytes().as_slice(),
                b"::",
                entry.value.to_string_bytes().as_slice(),
            ]
            .concat();
            while i.p.next_tag(None) {
                i.p.set_attribute(
                    b"data-wp-each-child",
                    AttributeValue::Text(child_value.clone()),
                );
                i.next_balanced_tag_closer_tag();
            }
            processed_content.extend(i.p.get_updated_html());
            self.ctx_stack().pop();
        }
        dp.append_content_after_template_tag_closer(&processed_content);
        tag_stack.pop();
    }

    /// `print_client_interactivity_data()` (deprecated 6.7.0).
    pub fn print_client_interactivity_data<C: HookContext>(&self, ctx: &mut C) {
        wprs_hooks::do_action(
            ctx,
            "deprecated_function_run",
            &[
                Value::String(b"WP_Interactivity_API::print_client_interactivity_data".to_vec()),
                Value::String(Vec::new()),
                Value::String(b"6.7.0".to_vec()),
            ],
        );
    }

    /// `register_script_modules()` (deprecated 6.7.0).
    pub fn register_script_modules<C: HookContext>(&self, ctx: &mut C) {
        wprs_hooks::do_action(
            ctx,
            "deprecated_function_run",
            &[
                Value::String(b"WP_Interactivity_API::register_script_modules".to_vec()),
                Value::String(b"wp_default_script_modules".to_vec()),
                Value::String(b"6.7.0".to_vec()),
            ],
        );
    }

    /// `print_router_loading_and_screen_reader_markup()` (deprecated 6.7.0).
    pub fn print_router_loading_and_screen_reader_markup<C: HookContext>(
        &self,
        ctx: &mut C,
    ) -> &'static str {
        wprs_hooks::do_action(
            ctx,
            "deprecated_function_run",
            &[
                Value::String(
                    b"WP_Interactivity_API::print_router_loading_and_screen_reader_markup".to_vec(),
                ),
                Value::String(b"WP_Interactivity_API::print_router_markup".to_vec()),
                Value::String(b"6.7.0".to_vec()),
            ],
        );
        Self::print_router_markup()
    }

    /// `print_router_markup()`: what it echoes.
    pub fn print_router_markup() -> &'static str {
        ROUTER_MARKUP
    }

    /// `get_router_animation_styles()`
    pub fn get_router_animation_styles() -> &'static str {
        ROUTER_ANIMATION_STYLES
    }
}

// ---- interactivity-api.php ---------------------------------------------------------

/// `wp_interactivity_data_wp_context( array $context, string $store_namespace = '' )`
pub fn wp_interactivity_data_wp_context(context: &PhpArray, store_namespace: &[u8]) -> Vec<u8> {
    let mut out = b"data-wp-context='".to_vec();
    if !store_namespace.is_empty() && store_namespace != b"0" {
        for &b in store_namespace {
            match b {
                b'&' => out.extend_from_slice(b"&amp;"),
                b'\'' => out.extend_from_slice(b"&#039;"),
                b'"' => out.extend_from_slice(b"&quot;"),
                b'<' => out.extend_from_slice(b"&lt;"),
                b'>' => out.extend_from_slice(b"&gt;"),
                _ => out.push(b),
            }
        }
        out.extend_from_slice(b"::");
    }
    if context.is_empty() {
        out.extend_from_slice(b"{}");
    } else {
        // JSON_HEX_TAG | JSON_HEX_APOS | JSON_HEX_QUOT | JSON_HEX_AMP
        out.extend(
            wp_json_encode(&Value::Array(context.clone()), 1 | 2 | 4 | 8, 512).unwrap_or_default(),
        );
    }
    out.push(b'\'');
    out
}
