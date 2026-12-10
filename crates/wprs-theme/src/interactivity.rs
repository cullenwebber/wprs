//! WP_Interactivity_API: the server-side state store and directive
//! processing (class-wp-interactivity-api.php, 7.2).
//!
//! Ported: `data-wp-interactive`, `data-wp-context`, `data-wp-bind`,
//! `data-wp-class`, `data-wp-style`, `data-wp-text`, `data-wp-html` (with
//! `DangerousHtml` / `wp_interactivity_as_dangerous_html` safety gating),
//! derived state closures of the core blocks that register them (`Derived`),
//! and the state printed into the `@wordpress/interactivity` script module
//! data. `data-wp-each` and `data-wp-router-region` refuse.
use crate::{ThemeContext, ThemeError};
use serde_json::{Map, Value as J};
use wprs_html::tag_processor::{Attribute, AttributeValue, Query, TagProcessor};

fn unsupported<T>(part: impl Into<String>) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

/// A derived state closure registered by a core block's render callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Derived {
    /// block_core_accordion_item_render's `isOpen`: the context's
    /// `openByDefault`.
    AccordionIsOpen,
}

/// `WP_Interactivity_Dangerous_HTML` token (WordPress 7.2).
///
/// Created via [`wp_interactivity_as_dangerous_html`]. Only values explicitly
/// marked with this token are injected as raw HTML by `data-wp-html`. Its JSON
/// serialization representation is always `{"wpServerHtml":true}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DangerousHtml {
    html: Option<String>,
}

impl DangerousHtml {
    /// `WP_Interactivity_Dangerous_HTML::get_html()`.
    pub fn html(&self) -> Option<&str> {
        self.html.as_deref()
    }

    /// JSON marker emitted to the client (`{"wpServerHtml":true}`).
    pub fn json_marker() -> J {
        let mut map = Map::new();
        map.insert("wpServerHtml".into(), J::Bool(true));
        J::Object(map)
    }
}

/// `wp_interactivity_as_dangerous_html( string $html )` (WordPress 7.2).
pub fn wp_interactivity_as_dangerous_html(html: impl Into<String>) -> DangerousHtml {
    DangerousHtml {
        html: Some(html.into()),
    }
}

/// WordPress 7.2 router navigation state (`core/router` client/server state).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouterState {
    pub navigating: bool,
    pub initiator: Option<String>,
}

/// The `$state_data` and `$derived_state_closures` of the request's
/// WP_Interactivity_API instance.
#[derive(Debug, Clone, Default)]
pub struct InteractivityState {
    /// Namespace => state array. A closure is stored as an empty object (its
    /// wp_json_encode form) with its getter in `derived`.
    pub state: Vec<(String, Map<String, J>)>,
    /// (namespace, path inside the state, getter).
    pub derived: Vec<(String, String, Derived)>,
    /// (namespace, dotted path inside state, trusted HTML) from
    /// `wp_interactivity_as_dangerous_html()` (WordPress 7.2).
    pub dangerous_html: Vec<(String, String, DangerousHtml)>,
    /// Namespace => the derived state paths read while rendering.
    pub closures: Vec<(String, Vec<String>)>,
    /// Namespace => config array (wp_interactivity_config).
    pub config: Vec<(String, Map<String, J>)>,
    /// Router state (`state.navigating`, `state.initiator`).
    pub router: RouterState,
}

impl InteractivityState {
    fn namespace(&mut self, ns: &str) -> &mut Map<String, J> {
        if let Some(at) = self.state.iter().position(|(n, _)| n == ns) {
            return &mut self.state[at].1;
        }
        self.state.push((ns.to_string(), Map::new()));
        &mut self.state.last_mut().unwrap().1
    }

    /// Stores a `WP_Interactivity_Dangerous_HTML` token at `state.<path>`
    /// (dotted path supported) for `data-wp-html` rendering. The JSON state
    /// serialized to the client receives only `{"wpServerHtml":true}`, never
    /// the raw HTML.
    pub fn set_dangerous_html(&mut self, ns: &str, path: &str, token: DangerousHtml) {
        let segments: Vec<&str> = path.split('.').collect();
        let mut map = self.namespace(ns);
        if let Some((last, parents)) = segments.split_last() {
            for segment in parents {
                let entry = map
                    .entry((*segment).to_string())
                    .or_insert_with(|| J::Object(Map::new()));
                if !entry.is_object() {
                    *entry = J::Object(Map::new());
                }
                map = entry.as_object_mut().expect("object");
            }
            map.insert((*last).to_string(), DangerousHtml::json_marker());
        }
        self.dangerous_html
            .retain(|(n, p, _)| !(n == ns && p == path));
        self.dangerous_html
            .push((ns.to_string(), path.to_string(), token));
    }

    /// Serializes the `@wordpress/interactivity` script module payload.
    pub fn to_script_module_data(&self) -> Option<J> {
        if self.state.is_empty() && self.closures.is_empty() && self.config.is_empty() {
            return None;
        }
        let mut data = Map::new();
        let config: Map<String, J> = self
            .config
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.clone(), J::Object(v.clone())))
            .collect();
        if !config.is_empty() {
            data.insert("config".into(), J::Object(config));
        }
        let state: Map<String, J> = self
            .state
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.clone(), J::Object(v.clone())))
            .collect();
        if !state.is_empty() {
            data.insert("state".into(), J::Object(state));
        }
        let closures: Map<String, J> = self
            .closures
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| {
                (
                    k.clone(),
                    J::Array(v.iter().map(|p| J::String(p.clone())).collect()),
                )
            })
            .collect();
        if !closures.is_empty() {
            data.insert("derivedStateClosures".into(), J::Object(closures));
        }
        Some(J::Object(data))
    }
}

/// wp_interactivity_state( $ns, array( $key => <closure> ) ).
pub fn state_derived<C: ThemeContext>(ctx: &mut C, ns: &str, key: &str, getter: Derived) {
    let store = &mut ctx.theme_state().interactivity;
    store
        .namespace(ns)
        .insert(key.to_string(), J::Object(Map::new()));
    store.derived.retain(|(n, k, _)| !(n == ns && k == key));
    store
        .derived
        .push((ns.to_string(), key.to_string(), getter));
}

/// Stores a `WP_Interactivity_Dangerous_HTML` token at `state.<key>` (dotted
/// path supported) for `data-wp-html` rendering. The JSON state serialized to
/// the client receives only `{"wpServerHtml":true}`, never the raw HTML.
pub fn state_dangerous_html<C: ThemeContext>(
    ctx: &mut C,
    ns: &str,
    path: &str,
    token: DangerousHtml,
) {
    ctx.theme_state()
        .interactivity
        .set_dangerous_html(ns, path, token);
}

/// wp_interactivity_state( $ns, $state ): array_replace_recursive.
pub fn state_merge<C: ThemeContext>(ctx: &mut C, ns: &str, state: J) -> Result<(), ThemeError> {
    let J::Object(state) = state else {
        return unsupported("non-object interactivity state");
    };
    let store = &mut ctx.theme_state().interactivity;
    replace_recursive(store.namespace(ns), state)
}

/// wp_interactivity_config( $ns, $config ): array_replace_recursive.
pub fn config_merge<C: ThemeContext>(ctx: &mut C, ns: &str, config: J) {
    let J::Object(config) = config else {
        return;
    };
    let store = &mut ctx.theme_state().interactivity;
    let at = match store.config.iter().position(|(n, _)| n == ns) {
        Some(at) => at,
        None => {
            store.config.push((ns.to_string(), Map::new()));
            store.config.len() - 1
        }
    };
    for (key, value) in config {
        store.config[at].1.insert(key, value);
    }
}

/// The `@wordpress/interactivity` script module data
/// (filter_script_module_interactivity_data): None when there is none.
pub fn script_module_data<C: ThemeContext>(ctx: &mut C) -> Option<J> {
    ctx.theme_state().interactivity.to_script_module_data()
}

/// PHP truthiness of a json_decode( $v, true ) value.
fn truthy(value: &J) -> bool {
    match value {
        J::Null => false,
        J::Bool(b) => *b,
        J::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        J::String(s) => !s.is_empty() && s != "0",
        J::Array(a) => !a.is_empty(),
        J::Object(o) => !o.is_empty(),
    }
}

/// PHP's empty() on a string.
fn empty(s: &str) -> bool {
    s.is_empty() || s == "0"
}

struct Entry {
    attribute_name: Vec<u8>,
    namespace: Option<String>,
    value: J,
    suffix: Option<String>,
    unique_id: Option<String>,
}

fn is_bindable_object_attribute(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("aria-")
        || (name.starts_with("data-") && !name.starts_with("data-wp-"))
        || matches!(
            name.as_str(),
            "class"
                | "dir"
                | "height"
                | "hidden"
                | "id"
                | "lang"
                | "role"
                | "style"
                | "tabindex"
                | "title"
                | "width"
        )
}

/// parse_directive_name: (prefix, suffix, unique ID).
fn parse_directive_name(name: &[u8]) -> Option<(String, Option<String>, Option<String>)> {
    let name = std::str::from_utf8(name.get(8..)?).ok()?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let suffix_index = name.find("--");
    if suffix_index == Some(0) || name.starts_with('-') {
        return None;
    }
    let Some(suffix_index) = suffix_index else {
        return Some((name.to_string(), None, None));
    };
    let prefix = name[..suffix_index].to_string();
    let remaining = &name[suffix_index..];
    let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_string());
    if remaining.bytes().take_while(|b| *b == b'-').count() == 3 {
        return Some((prefix, None, non_empty(&remaining[3..])));
    }
    let suffix = &remaining[2..];
    if let Some(at) = suffix.find("---")
        && suffix.as_bytes().get(at + 3) != Some(&b'-')
    {
        return Some((
            prefix,
            non_empty(&suffix[..at]),
            non_empty(&suffix[at + 3..]),
        ));
    }
    Some((prefix, non_empty(suffix), None))
}

/// extract_directive_value: (namespace, value).
fn extract_directive_value(
    value: &Attribute,
    default_namespace: Option<String>,
) -> Result<(Option<String>, J), ThemeError> {
    let Attribute::Value(raw) = value else {
        return Ok((default_namespace, J::Null));
    };
    let mut value = String::from_utf8(raw.clone())
        .map_err(|_| ThemeError::Unsupported("non-UTF-8 directive values".into()))?;
    if empty(&value) {
        return Ok((default_namespace, J::Null));
    }
    let mut namespace = default_namespace;
    // preg_match( '/^([\w\-_\/]+)::./', ... )
    let head = value
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/'))
        .count();
    if head > 0 && value[head..].starts_with("::") && value.len() > head + 2 {
        namespace = Some(value[..head].to_string());
        value = value[head + 2..].to_string();
    }
    // json_decode( $value, true ): a decoded value (or the literal null)
    // replaces the string.
    match serde_json::from_str::<J>(&value) {
        Ok(decoded) => Ok((namespace, decoded)),
        Err(_) => Ok((namespace, J::String(value))),
    }
}

/// PHP 8 `<=>` on two strings: numeric strings compare as numbers.
fn spaceship(a: &str, b: &str) -> std::cmp::Ordering {
    let numeric = |s: &str| -> Option<f64> {
        let t = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
        let t = t.trim_end_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
        if t.is_empty() || t.contains(['x', 'X']) {
            return None;
        }
        t.parse::<f64>().ok().filter(|f| f.is_finite())
    };
    match (numeric(a), numeric(b)) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
        _ => a.as_bytes().cmp(b.as_bytes()),
    }
}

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

fn is_reserved_word(name: &str) -> bool {
    name == "__proto__" || name == "constructor" || name == "prototype"
}

fn split_namespaced_value(raw: &str) -> Option<(&str, &str)> {
    let sep = raw.find("::")?;
    if sep == 0 || sep + 2 >= raw.len() {
        return None;
    }
    let ns = &raw[..sep];
    let rest = &raw[sep + 2..];
    if !ns
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/'))
    {
        return None;
    }
    if rest.contains('\n') {
        return None;
    }
    Some((ns, rest))
}

fn generate_html_marker() -> Result<String, ThemeError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| ThemeError::Unsupported("CSPRNG unavailable".into()))?;
    let mut marker = String::with_capacity("wp-interactivity-dangerous-html-".len() + 32);
    marker.push_str("wp-interactivity-dangerous-html-");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut marker, "{b:02x}");
    }
    Ok(marker)
}

fn replace_placeholders(input: Vec<u8>, placeholders: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    if placeholders.is_empty() {
        return input;
    }
    let mut used = vec![false; placeholders.len()];
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        let mut matched = None;
        for (idx, (needle, repl)) in placeholders.iter().enumerate() {
            if !used[idx] && !needle.is_empty() && input[i..].starts_with(needle) {
                used[idx] = true;
                matched = Some((needle.len(), repl.as_slice()));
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
    out
}

fn sanitize_srcset<F>(raw: &[u8], mut escape_url: F) -> Result<Vec<u8>, ThemeError>
where
    F: FnMut(&[u8]) -> Result<Vec<u8>, ThemeError>,
{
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
        let safe_url = escape_url(url_part.as_bytes())?;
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
    Ok(out)
}

/// WP_HTML_Processor::is_void.
fn is_void(tag: &[u8]) -> bool {
    matches!(
        tag,
        b"AREA"
            | b"BASE"
            | b"BASEFONT"
            | b"BGSOUND"
            | b"BR"
            | b"COL"
            | b"EMBED"
            | b"FRAME"
            | b"HR"
            | b"IMG"
            | b"INPUT"
            | b"KEYGEN"
            | b"LINK"
            | b"META"
            | b"PARAM"
            | b"SOURCE"
            | b"TRACK"
            | b"WBR"
    )
}

/// WP_Interactivity_API_Directives_Processor::has_and_visits_its_closer_tag.
fn visits_closer(tag: &[u8]) -> bool {
    !is_void(tag)
        && !matches!(
            tag,
            b"SCRIPT"
                | b"IFRAME"
                | b"NOEMBED"
                | b"NOFRAMES"
                | b"STYLE"
                | b"TEXTAREA"
                | b"TITLE"
                | b"XMP"
        )
}

trait InteractivityHost {
    fn interactivity(&mut self) -> &InteractivityState;
    fn interactivity_mut(&mut self) -> &mut InteractivityState;
    fn escape_html(&mut self, bytes: &[u8]) -> Result<Vec<u8>, ThemeError>;
    fn escape_url(&mut self, bytes: &[u8]) -> Result<Vec<u8>, ThemeError>;
    fn set_attribute(
        &mut self,
        p: &mut TagProcessor,
        name: &[u8],
        value: AttributeValue,
    ) -> Result<bool, ThemeError>;
}

impl<C: ThemeContext> InteractivityHost for C {
    fn interactivity(&mut self) -> &InteractivityState {
        &self.theme_state().interactivity
    }
    fn interactivity_mut(&mut self) -> &mut InteractivityState {
        &mut self.theme_state().interactivity
    }
    fn escape_html(&mut self, bytes: &[u8]) -> Result<Vec<u8>, ThemeError> {
        crate::comments::esc_html(self, bytes)
    }
    fn escape_url(&mut self, bytes: &[u8]) -> Result<Vec<u8>, ThemeError> {
        let escaped = wprs_formatting::url::esc_url(
            self,
            wprs_php::Value::String(bytes.to_vec()),
            wprs_php::Value::Null,
            wprs_php::Value::String(b"display".to_vec()),
        )
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?;
        Ok(match escaped {
            wprs_php::Value::String(s) => s,
            _ => Vec::new(),
        })
    }
    fn set_attribute(
        &mut self,
        p: &mut TagProcessor,
        name: &[u8],
        value: AttributeValue,
    ) -> Result<bool, ThemeError> {
        wprs_formatting::html_api::set_attribute(self, p, name, value)
            .map_err(|e| ThemeError::Unsupported(e.to_string()))
    }
}

struct Processor<'a, C: InteractivityHost> {
    ctx: &'a mut C,
    namespaces: Vec<Option<String>>,
    island_namespaces: Vec<Option<String>>,
    contexts: Vec<Map<String, J>>,
    html_placeholders: Vec<(Vec<u8>, Vec<u8>)>,
    html_marker: String,
}

impl<C: InteractivityHost> Processor<'_, C> {
    fn default_namespace(&self) -> Option<String> {
        self.namespaces.last().cloned().flatten()
    }

    fn entries(&mut self, p: &mut TagProcessor, prefix: &str) -> Result<Vec<Entry>, ThemeError> {
        let Some(names) = p.get_attribute_names_with_prefix(format!("data-wp-{prefix}").as_bytes())
        else {
            return Ok(Vec::new());
        };
        let mut entries = Vec::new();
        for name in names {
            let Some((attr_prefix, suffix, unique_id)) = parse_directive_name(&name) else {
                continue;
            };
            if attr_prefix != prefix {
                continue;
            }
            let Some(value) = p.get_attribute(&name) else {
                continue;
            };
            let (namespace, value) = extract_directive_value(&value, self.default_namespace())?;
            entries.push(Entry {
                attribute_name: name,
                namespace,
                value,
                suffix,
                unique_id,
            });
        }
        entries.sort_by(|a, b| {
            let (sa, sb) = (
                a.suffix.as_deref().unwrap_or(""),
                b.suffix.as_deref().unwrap_or(""),
            );
            if sa != sb {
                return spaceship(sa, sb);
            }
            spaceship(
                a.unique_id.as_deref().unwrap_or(""),
                b.unique_id.as_deref().unwrap_or(""),
            )
        });
        Ok(entries)
    }

    /// evaluate( $entry ).
    fn evaluate(&mut self, entry: &Entry) -> Result<J, ThemeError> {
        let Some(ns) = entry.namespace.clone().filter(|ns| !empty(ns)) else {
            return Ok(J::Null);
        };
        let path = match &entry.value {
            J::Null => return Ok(J::Null),
            J::String(s) if empty(s) => return Ok(J::Null),
            J::String(s) => s.clone(),
            _ => return unsupported("non-string directive reference paths"),
        };
        let (negate, path) = match path.strip_prefix('!') {
            Some(rest) => (true, rest.to_string()),
            None => (false, path),
        };
        let state = {
            let store = self.ctx.interactivity();
            store
                .state
                .iter()
                .find(|(n, _)| *n == ns)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let context = self
            .contexts
            .last()
            .and_then(|c| c.get(&ns))
            .cloned()
            .unwrap_or(J::Array(Vec::new()));
        let mut store = Map::new();
        store.insert("state".into(), J::Object(state));
        store.insert("context".into(), context);
        let segments: Vec<&str> = path.split('.').collect();
        let mut current = J::Object(store);
        for (index, segment) in segments.iter().enumerate() {
            if *segment == "length" {
                match &current {
                    J::Array(list) => {
                        current = J::from(list.len());
                        break;
                    }
                    J::String(s) => {
                        current = J::from(s.len());
                        break;
                    }
                    _ => {}
                }
            }
            // isset( $current[ $segment ] ): present and not null.
            let next = match &current {
                J::Object(map) => map.get(*segment).cloned(),
                J::Array(list) => segment
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| list.get(i).cloned()),
                _ => None,
            };
            current = match next {
                Some(J::Null) | None => {
                    current = J::Null;
                    break;
                }
                Some(value) => value,
            };
            if index >= 1 && segments[0] == "state" {
                let key = segments[1..=index].join(".");
                let getter = self
                    .ctx
                    .interactivity()
                    .derived
                    .iter()
                    .find(|(n, k, _)| *n == ns && *k == key)
                    .map(|(_, _, g)| *g);
                if let Some(getter) = getter {
                    self.namespaces.push(Some(ns.clone()));
                    current = self.derive(getter);
                    self.namespaces.pop();
                    let tracked = segments[..=index].join(".");
                    let closures = &mut self.ctx.interactivity_mut().closures;
                    let at = match closures.iter().position(|(n, _)| *n == ns) {
                        Some(at) => at,
                        None => {
                            closures.push((ns.clone(), Vec::new()));
                            closures.len() - 1
                        }
                    };
                    if !closures[at].1.contains(&tracked) {
                        closures[at].1.push(tracked);
                    }
                }
            }
        }
        Ok(if negate {
            J::Bool(!truthy(&current))
        } else {
            current
        })
    }

    /// wp_interactivity_get_context() for the namespace on top of the stack.
    fn get_context(&self) -> Map<String, J> {
        let Some(ns) = self.default_namespace() else {
            return Map::new();
        };
        match self.contexts.last().and_then(|c| c.get(&ns)) {
            Some(J::Object(map)) => map.clone(),
            _ => Map::new(),
        }
    }

    fn derive(&mut self, getter: Derived) -> J {
        match getter {
            // $context['openByDefault'] (null with a warning when unset).
            Derived::AccordionIsOpen => self
                .get_context()
                .get("openByDefault")
                .cloned()
                .unwrap_or(J::Null),
        }
    }

    fn interactive(&mut self, p: &mut TagProcessor, enter: bool) {
        if !enter {
            self.namespaces.pop();
            self.island_namespaces.pop();
            return;
        }
        let attr = p.get_attribute(b"data-wp-interactive");
        let mut new_namespace = None;
        let mut decoded_obj: Option<Map<String, J>> = None;
        if let Some(Attribute::Value(ref raw)) = attr
            && !raw.is_empty()
            && raw != b"0"
        {
            let raw_str = String::from_utf8_lossy(raw).into_owned();
            new_namespace = match serde_json::from_str::<J>(&raw_str) {
                Ok(J::Object(map)) => {
                    let ns = match map.get("namespace") {
                        Some(J::String(s)) => Some(s.clone()),
                        _ => None,
                    };
                    decoded_obj = Some(map);
                    ns
                }
                Ok(J::Array(_)) => None,
                _ => Some(raw_str),
            };
        }
        let valid = new_namespace.as_deref().is_some_and(|ns| {
            !empty(ns)
                && ns
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/'))
        });
        let next = if valid {
            new_namespace
        } else {
            self.default_namespace()
        };
        self.namespaces.push(next);

        // WordPress 7.2: track island_namespaces for `data-wp-html`.
        let Some(attr) = attr else {
            let enclosing = self.island_namespaces.last().cloned().flatten();
            self.island_namespaces.push(enclosing);
            return;
        };
        let mut island_ns = match attr {
            Attribute::Value(raw) => {
                let raw_str = String::from_utf8_lossy(&raw).into_owned();
                if raw_str.trim_start().starts_with('{')
                    && let Some(ref map) = decoded_obj
                {
                    match map.get("namespace") {
                        Some(J::String(s)) => Some(s.clone()),
                        _ => None,
                    }
                } else {
                    Some(raw_str)
                }
            }
            Attribute::True => None,
        };
        if let Some(ref ns) = island_ns
            && (ns.is_empty() || is_reserved_word(ns))
        {
            island_ns = None;
        }
        self.island_namespaces.push(island_ns);
    }

    fn context(&mut self, p: &mut TagProcessor, enter: bool) -> Result<(), ThemeError> {
        if !enter {
            self.contexts.pop();
            return Ok(());
        }
        let entries = self.entries(p, "context")?;
        let mut context = self.contexts.last().cloned().unwrap_or_default();
        for entry in entries {
            if entry.suffix.is_some() {
                continue;
            }
            let Some(ns) = entry.namespace else {
                continue;
            };
            let value = match entry.value {
                J::Object(map) => J::Object(map),
                J::Array(list) if list.is_empty() => J::Object(Map::new()),
                J::Array(_) => return unsupported("list-valued directive contexts"),
                _ => J::Object(Map::new()),
            };
            let mut replacement = Map::new();
            replacement.insert(ns, value);
            replace_recursive(&mut context, replacement)?;
        }
        self.contexts.push(context);
        Ok(())
    }

    fn bind(&mut self, p: &mut TagProcessor) -> Result<(), ThemeError> {
        for entry in self.entries(p, "bind")? {
            // WordPress 7.2: remove event handler bind directives (`data-wp-bind--on*`).
            if entry.attribute_name.starts_with(b"data-wp-bind--on") {
                p.remove_attribute(&entry.attribute_name);
                continue;
            }
            let Some(suffix) = entry.suffix.clone().filter(|s| !empty(s)) else {
                continue;
            };
            if entry.unique_id.is_some() {
                continue;
            }
            if p.get_tag().as_deref() == Some(b"OBJECT") && !is_bindable_object_attribute(&suffix) {
                p.remove_attribute(&entry.attribute_name);
                continue;
            }
            let mut result = self.evaluate(&entry)?;
            let mut text: Option<Vec<u8>> = None;
            match &result {
                J::Array(_) | J::Object(_) => result = J::Null,
                J::Number(n) => {
                    let s = n.to_string();
                    if s.contains(['e', 'E']) {
                        return unsupported("exponent numbers in data-wp-bind");
                    }
                    text = Some(s.into_bytes());
                }
                J::String(s) => text = Some(s.clone().into_bytes()),
                _ => {}
            }
            let hyphenated = suffix.len() > 5 && suffix.as_bytes()[4] == b'-';
            let set = !result.is_null() && (result != J::Bool(false) || hyphenated);
            if set {
                let value = match (&result, text) {
                    (_, Some(text)) if suffix.eq_ignore_ascii_case("srcset") => {
                        let safe = sanitize_srcset(&text, |u| self.ctx.escape_url(u))?;
                        AttributeValue::Text(safe)
                    }
                    (_, Some(text)) => AttributeValue::Text(text),
                    (J::Bool(b), None) if hyphenated => AttributeValue::Text(if *b {
                        b"true".to_vec()
                    } else {
                        b"false".to_vec()
                    }),
                    (J::Bool(b), None) => AttributeValue::Bool(*b),
                    _ => return unsupported("data-wp-bind value"),
                };
                self.ctx.set_attribute(p, suffix.as_bytes(), value)?;
            } else {
                p.remove_attribute(suffix.as_bytes());
            }
        }
        Ok(())
    }

    fn class(&mut self, p: &mut TagProcessor) -> Result<(), ThemeError> {
        for entry in self.entries(p, "class")? {
            let Some(suffix) = entry.suffix.clone().filter(|s| !empty(s)) else {
                continue;
            };
            let class_name = match entry.unique_id.as_deref() {
                Some(id) if !empty(id) => format!("{suffix}---{id}"),
                _ => suffix,
            };
            if truthy(&self.evaluate(&entry)?) {
                p.add_class(class_name.as_bytes());
            } else {
                p.remove_class(class_name.as_bytes());
            }
        }
        Ok(())
    }

    fn style(&mut self, p: &mut TagProcessor) -> Result<(), ThemeError> {
        for entry in self.entries(p, "style")? {
            let Some(property) = entry.suffix.clone().filter(|s| !empty(s)) else {
                continue;
            };
            if entry.unique_id.is_some() {
                continue;
            }
            let value = self.evaluate(&entry)?;
            let current = match p.get_attribute(b"style") {
                Some(Attribute::Value(v)) if !v.is_empty() && v != b"0" => {
                    String::from_utf8_lossy(&v).into_owned()
                }
                _ => String::new(),
            };
            if truthy(&value) || !current.is_empty() {
                let value = match value {
                    J::String(s) => Some(s),
                    J::Number(n) => Some(n.to_string()),
                    J::Null | J::Bool(false) => None,
                    _ => return unsupported("non-string data-wp-style values"),
                };
                let merged = merge_style_property(&current, &property, value.as_deref());
                if !merged.is_empty() {
                    p.set_attribute(b"style", AttributeValue::Text(merged.into_bytes()));
                } else {
                    p.remove_attribute(b"style");
                }
            }
        }
        Ok(())
    }

    /// data_wp_text_processor (class-wp-interactivity-api.php).
    fn text(&mut self, p: &mut TagProcessor) -> Result<(), ThemeError> {
        let entries = self.entries(p, "text")?;
        let Some(valid_entry) = entries
            .iter()
            .find(|e| e.suffix.is_none() && e.unique_id.is_none() && truthy(&e.value))
        else {
            return Ok(());
        };
        let result = self.evaluate(valid_entry)?;
        // PHP: if ( is_string( $result ) || is_numeric( $result ) ) {
        //   $p->set_content_between_balanced_tags( esc_html( $result ) );
        // } else {
        //   $p->set_content_between_balanced_tags( '' );
        // }
        // Note: set_content_between_balanced_tags() also applies esc_html().
        let content = match &result {
            J::String(s) => self.ctx.escape_html(s.as_bytes())?,
            J::Number(n) => {
                let s = n.to_string();
                if s.contains(['e', 'E']) {
                    return unsupported("exponent numbers in data-wp-text");
                }
                self.ctx.escape_html(s.as_bytes())?
            }
            _ => Vec::new(),
        };
        self.set_content_between_balanced_tags(p, &content)?;
        Ok(())
    }

    /// `data_wp_html_processor` (WordPress 7.2).
    ///
    /// Safety-gated: ONLY values explicitly registered via
    /// [`state_dangerous_html`] / [`wp_interactivity_as_dangerous_html`] are
    /// injected as raw HTML. Any other value (including plain strings) clears
    /// the element content and is NOT injected as raw HTML.
    fn html(&mut self, p: &mut TagProcessor) -> Result<(), ThemeError> {
        // Collect client-kept directives on this element.
        let mut has_conflict = false;
        let mut host_value: Option<Attribute> = None;
        for attr_name in p
            .get_attribute_names_with_prefix(b"data-wp-")
            .unwrap_or_default()
        {
            let Some((prefix, suffix, unique_id)) = parse_directive_name(&attr_name) else {
                continue;
            };
            let mut parts: Vec<&str> = vec![prefix.as_str()];
            if let Some(ref s) = suffix {
                parts.extend(s.split("--"));
            }
            if let Some(ref u) = unique_id {
                parts.push(u.as_str());
            }
            if parts
                .iter()
                .any(|part| is_reserved_word(&part.trim_matches('-').to_ascii_lowercase()))
            {
                continue;
            }
            let Some(val) = p.get_attribute(&attr_name) else {
                continue;
            };
            if let Attribute::Value(ref raw) = val
                && let Ok(s) = std::str::from_utf8(raw)
                && let Some((ns, _)) = split_namespaced_value(s)
                && is_reserved_word(ns)
            {
                continue;
            }
            if matches!(prefix.as_str(), "text" | "each" | "router-region") {
                has_conflict = true;
            }
            if prefix == "html" && suffix.is_none() && unique_id.is_none() && host_value.is_none() {
                host_value = Some(val);
            }
        }
        if has_conflict {
            return Ok(());
        }
        let Some(host_value) = host_value else {
            return Ok(());
        };
        let Some(tag) = p.get_tag() else {
            return Ok(());
        };
        if !visits_closer(&tag) {
            return Ok(());
        }
        // Resolve the raw reference for `data-wp-html`.
        let trusted_html: Option<String> = match host_value {
            Attribute::Value(raw) => {
                let raw_str = String::from_utf8(raw)
                    .map_err(|_| ThemeError::Unsupported("non-UTF-8 data-wp-html value".into()))?;
                let (ns, mut path) = match split_namespaced_value(&raw_str) {
                    Some((ns, rest)) => (Some(ns.to_string()), rest),
                    None => (
                        self.island_namespaces.last().cloned().flatten(),
                        raw_str.as_str(),
                    ),
                };
                let mut negate = false;
                if let Some(rest) = path.strip_prefix('!') {
                    path = rest;
                    negate = !path.is_empty();
                }
                if negate
                    || path.is_empty()
                    || path.starts_with('!')
                    || path.split('.').any(is_reserved_word)
                {
                    None
                } else if let Some(ns) = ns
                    && let Some(state_path) = path.strip_prefix("state.")
                {
                    self.ctx
                        .interactivity()
                        .dangerous_html
                        .iter()
                        .find(|(n, p, _)| *n == ns && *p == state_path)
                        .and_then(|(_, _, token)| token.html().map(str::to_owned))
                } else {
                    None
                }
            }
            Attribute::True => None,
        };
        let Some(html) = trusted_html else {
            self.skip_to_balanced_tag_closer(p, b"");
            return Ok(());
        };
        if self.html_marker.is_empty() {
            self.html_marker = generate_html_marker()?;
        }
        let placeholder = format!(
            "<!--{}:{}-->",
            self.html_marker,
            self.html_placeholders.len()
        )
        .into_bytes();
        if self.skip_to_balanced_tag_closer(p, &placeholder) {
            self.html_placeholders
                .push((placeholder, html.into_bytes()));
        }
        Ok(())
    }

    /// `WP_Interactivity_API_Directives_Processor::skip_to_balanced_tag_closer` (WordPress 7.2).
    fn skip_to_balanced_tag_closer(&mut self, p: &mut TagProcessor, new_content: &[u8]) -> bool {
        let opener = b"opener_tag_of_html_balanced_tag";
        let closer = b"closer_tag_of_html_balanced_tag";
        p.set_bookmark(opener);
        if !next_balanced_tag_closer_tag(p) {
            p.release_bookmark(opener);
            return false;
        }
        p.set_bookmark(closer);
        let Some((opener_start, opener_len)) = p.bookmark_span(opener) else {
            p.release_bookmark(opener);
            p.release_bookmark(closer);
            return false;
        };
        let Some((closer_start, _)) = p.bookmark_span(closer) else {
            p.release_bookmark(opener);
            p.release_bookmark(closer);
            return false;
        };
        p.release_bookmark(opener);
        p.release_bookmark(closer);
        let after_opener = opener_start + opener_len;
        p.replace_span(
            after_opener,
            closer_start.saturating_sub(after_opener),
            new_content,
        );
        true
    }

    /// WP_Interactivity_API_Directives_Processor::set_content_between_balanced_tags.
    fn set_content_between_balanced_tags(
        &mut self,
        p: &mut TagProcessor,
        new_content: &[u8],
    ) -> Result<bool, ThemeError> {
        // Flushes any pending attribute updates before reading byte spans.
        p.get_updated_html();
        let opener = b"opener_tag_of_balanced_tag";
        let closer = b"closer_tag_of_balanced_tag";
        p.set_bookmark(opener);
        if !next_balanced_tag_closer_tag(p) {
            p.release_bookmark(opener);
            return Ok(false);
        }
        p.set_bookmark(closer);
        let Some((opener_start, opener_len)) = p.bookmark_span(opener) else {
            p.release_bookmark(opener);
            p.release_bookmark(closer);
            return Ok(false);
        };
        let Some((closer_start, _)) = p.bookmark_span(closer) else {
            p.release_bookmark(opener);
            p.release_bookmark(closer);
            return Ok(false);
        };
        p.seek(opener);
        p.release_bookmark(opener);
        p.release_bookmark(closer);
        let after_opener = opener_start + opener_len;
        let escaped = self.ctx.escape_html(new_content)?;
        p.replace_span(
            after_opener,
            closer_start.saturating_sub(after_opener),
            &escaped,
        );
        Ok(true)
    }
}

/// WP_Interactivity_API_Directives_Processor::next_balanced_tag_closer_tag.
fn next_balanced_tag_closer_tag(p: &mut TagProcessor) -> bool {
    let Some(tag_name) = p.get_tag() else {
        return false;
    };
    if p.is_tag_closer() || !visits_closer(&tag_name) {
        return false;
    }
    let query = Query {
        tag_name: Some(tag_name),
        visit_closers: true,
        ..Query::default()
    };
    let mut depth = 0usize;
    while p.next_tag(Some(&query)) {
        if !p.is_tag_closer() {
            depth += 1;
            continue;
        }
        if depth == 0 {
            return true;
        }
        depth -= 1;
    }
    false
}

/// merge_style_property.
fn merge_style_property(current: &str, name: &str, value: Option<&str>) -> String {
    let value = value
        .filter(|v| !empty(v))
        .map(|v| v.trim().trim_end_matches(';').to_string());
    let new = match &value {
        Some(v) if !empty(v) => format!("{name}:{v};"),
        _ => String::new(),
    };
    let mut out = String::new();
    for assignment in current.split(';') {
        if empty(assignment.trim()) {
            continue;
        }
        let mut parts = assignment.splitn(3, ':');
        let key = parts.next().unwrap_or_default().trim();
        let val = parts.next().unwrap_or_default().trim();
        if key != name {
            out.push_str(&format!("{key}:{val};"));
        }
    }
    out.push_str(&new);
    out
}

/// array_replace_recursive for json_decode( ..., true ) arrays.
fn replace_recursive(
    base: &mut Map<String, J>,
    replacement: Map<String, J>,
) -> Result<(), ThemeError> {
    for (key, value) in replacement {
        match (base.get_mut(&key), value) {
            (Some(J::Object(existing)), J::Object(new)) => replace_recursive(existing, new)?,
            (Some(J::Array(a)), J::Array(b))
                if a.is_empty()
                    || b.is_empty()
                    || b.iter().all(|v| !v.is_array() && !v.is_object()) =>
            {
                a.splice(..a.len().min(b.len()), b);
            }
            (Some(J::Object(_)), J::Array(b)) if b.is_empty() => {}
            (Some(J::Array(a)), J::Object(o)) if a.is_empty() => {
                base.insert(key, J::Object(o));
            }
            (Some(J::Array(_) | J::Object(_)), J::Array(_) | J::Object(_)) => {
                return unsupported("merging list-valued directive contexts");
            }
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
    Ok(())
}

fn process_directives_with_host<C: InteractivityHost>(
    ctx: &mut C,
    html: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    if !html.windows(8).any(|w| w == b"data-wp-") {
        return Ok(html.to_vec());
    }
    let mut processor = Processor {
        ctx,
        namespaces: Vec::new(),
        island_namespaces: Vec::new(),
        contexts: Vec::new(),
        html_placeholders: Vec::new(),
        html_marker: String::new(),
    };
    let result = processor.run(html)?;
    let placeholders = std::mem::take(&mut processor.html_placeholders);
    Ok(match result {
        Some(processed) => replace_placeholders(processed, &placeholders),
        None => html.to_vec(),
    })
}

/// WP_Interactivity_API::process_directives.
pub fn process_directives<C: ThemeContext>(
    ctx: &mut C,
    html: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    process_directives_with_host(ctx, html)
}

impl<C: InteractivityHost> Processor<'_, C> {
    /// _process_directives: None for unbalanced markup.
    fn run(&mut self, html: &[u8]) -> Result<Option<Vec<u8>>, ThemeError> {
        let mut p = TagProcessor::new(html);
        let visit = Query {
            visit_closers: true,
            ..Query::default()
        };
        let mut stack: Vec<(Vec<u8>, Vec<&'static str>)> = Vec::new();
        while p.next_tag(Some(&visit)) {
            let tag = p.get_tag().unwrap_or_default();
            if tag == b"SVG" || tag == b"MATH" {
                // skip_to_tag_closer().
                let same = Query {
                    tag_name: Some(tag.clone()),
                    visit_closers: true,
                    ..Query::default()
                };
                let mut depth = 1i64;
                while depth > 0 && p.next_tag(Some(&same)) {
                    if p.has_self_closing_flag() {
                        continue;
                    }
                    depth += if p.is_tag_closer() { -1 } else { 1 };
                }
                continue;
            }
            let prefixes: Vec<&'static str>;
            if p.is_tag_closer() {
                match stack.last() {
                    Some((opener, found)) if *opener == tag => {
                        prefixes = found.clone();
                        stack.pop();
                    }
                    _ => return Ok(None),
                }
            } else {
                let Some(each_child) = p.get_attribute_names_with_prefix(b"data-wp-each-child")
                else {
                    continue;
                };
                if !each_child.is_empty() {
                    return unsupported("data-wp-each-child directives");
                }
                let mut found = Vec::new();
                for name in p
                    .get_attribute_names_with_prefix(b"data-wp-")
                    .unwrap_or_default()
                {
                    let Some((prefix, _, _)) = parse_directive_name(&name) else {
                        continue;
                    };
                    let full = format!("data-wp-{prefix}");
                    if let Some(known) = PROCESSORS.iter().find(|p| **p == full) {
                        found.push(*known);
                    }
                }
                if visits_closer(&tag) {
                    stack.push((tag.clone(), found.clone()));
                }
                prefixes = found;
            }
            if prefixes.is_empty() {
                continue;
            }
            let enter = !p.is_tag_closer();
            let exit = p.is_tag_closer() || !visits_closer(&tag);
            let mut is_content_consumed = false;
            for (mode_enter, mut run) in [(true, enter), (false, exit)] {
                if !mode_enter && is_content_consumed {
                    stack.pop();
                    run = true;
                }
                if !run {
                    continue;
                }
                let order: Vec<&str> = if mode_enter {
                    PROCESSORS.to_vec()
                } else {
                    PROCESSORS.iter().rev().copied().collect()
                };
                for prefix in order.into_iter().filter(|o| prefixes.contains(o)) {
                    match prefix {
                        "data-wp-interactive" => self.interactive(&mut p, mode_enter),
                        "data-wp-context" => self.context(&mut p, mode_enter)?,
                        "data-wp-bind" if mode_enter => self.bind(&mut p)?,
                        "data-wp-class" if mode_enter => self.class(&mut p)?,
                        "data-wp-style" if mode_enter => self.style(&mut p)?,
                        "data-wp-text" if mode_enter => self.text(&mut p)?,
                        "data-wp-html" if mode_enter => self.html(&mut p)?,
                        "data-wp-bind" | "data-wp-class" | "data-wp-style" | "data-wp-text"
                        | "data-wp-html" => {}
                        other => {
                            return unsupported(format!("{other} directives"));
                        }
                    }
                    if mode_enter && p.is_tag_closer() {
                        is_content_consumed = prefix != "data-wp-each";
                        break;
                    }
                }
            }
        }
        if !stack.is_empty() {
            return Ok(None);
        }
        Ok(Some(p.get_updated_html()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directive_names() {
        assert_eq!(
            parse_directive_name(b"data-wp-bind--aria-expanded"),
            Some(("bind".into(), Some("aria-expanded".into()), None))
        );
        assert_eq!(
            parse_directive_name(b"data-wp-on-window--hashchange"),
            Some(("on-window".into(), Some("hashchange".into()), None))
        );
        assert_eq!(
            parse_directive_name(b"data-wp-class--is-open---x"),
            Some(("class".into(), Some("is-open".into()), Some("x".into())))
        );
        assert_eq!(parse_directive_name(b"data-wp---x"), None);
        assert_eq!(
            parse_directive_name(b"data-wp-init"),
            Some(("init".into(), None, None))
        );
    }

    #[test]
    fn style_merge() {
        assert_eq!(
            merge_style_property("color: red; width: 1px", "width", Some("2px;")),
            "color:red;width:2px;"
        );
        assert_eq!(merge_style_property("width:1px;", "width", None), "");
    }

    struct TestFmtCtx {
        hooks: wprs_hooks::Hooks<Self>,
        protocols: wprs_formatting::protocols::ProtocolState,
        tables: wprs_formatting::entities::EntityTables,
        utf8: Option<bool>,
    }

    impl Default for TestFmtCtx {
        fn default() -> Self {
            Self {
                hooks: wprs_hooks::Hooks::default(),
                protocols: wprs_formatting::protocols::ProtocolState::default(),
                tables: wprs_formatting::entities::EntityTables::default(),
                utf8: Some(true),
            }
        }
    }

    impl wprs_hooks::HookContext for TestFmtCtx {
        fn hooks(&mut self) -> &mut wprs_hooks::Hooks<Self> {
            &mut self.hooks
        }
    }

    impl wprs_formatting::protocols::ProtocolContext for TestFmtCtx {
        fn protocol_state(&mut self) -> &mut wprs_formatting::protocols::ProtocolState {
            &mut self.protocols
        }
    }

    impl wprs_formatting::utf8::Utf8Context for TestFmtCtx {
        type Error = std::convert::Infallible;
        fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
            &mut self.utf8
        }
        fn blog_charset(&mut self) -> Result<wprs_php::Value, Self::Error> {
            Ok(wprs_php::Value::String(b"UTF-8".to_vec()))
        }
    }

    impl wprs_formatting::url::UrlContext for TestFmtCtx {
        fn url_entity_tables(&self) -> &wprs_formatting::entities::EntityTables {
            &self.tables
        }
    }

    struct TestHost {
        state: InteractivityState,
        fmt: TestFmtCtx,
    }

    impl TestHost {
        fn new() -> Self {
            Self {
                state: InteractivityState::default(),
                fmt: TestFmtCtx::default(),
            }
        }
    }

    impl InteractivityHost for TestHost {
        fn interactivity(&mut self) -> &InteractivityState {
            &self.state
        }
        fn interactivity_mut(&mut self) -> &mut InteractivityState {
            &mut self.state
        }
        fn escape_html(&mut self, bytes: &[u8]) -> Result<Vec<u8>, ThemeError> {
            let s = String::from_utf8_lossy(bytes)
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            Ok(s.into_bytes())
        }
        fn escape_url(&mut self, bytes: &[u8]) -> Result<Vec<u8>, ThemeError> {
            let escaped = wprs_formatting::url::esc_url(
                &mut self.fmt,
                wprs_php::Value::String(bytes.to_vec()),
                wprs_php::Value::Null,
                wprs_php::Value::String(b"display".to_vec()),
            )
            .map_err(|e| ThemeError::Unsupported(e.to_string()))?;
            Ok(match escaped {
                wprs_php::Value::String(s) => s,
                _ => Vec::new(),
            })
        }
        fn set_attribute(
            &mut self,
            p: &mut TagProcessor,
            name: &[u8],
            value: AttributeValue,
        ) -> Result<bool, ThemeError> {
            wprs_formatting::html_api::set_attribute(&mut self.fmt, p, name, value)
                .map_err(|e| ThemeError::Unsupported(e.to_string()))
        }
    }

    #[test]
    fn wp72_data_wp_html_requires_dangerous_html_token_and_masks_json() {
        let mut host = TestHost::new();
        host.state.set_dangerous_html(
            "myPlugin",
            "trustedMarkup",
            wp_interactivity_as_dangerous_html(
                "<strong>Hello</strong><span data-wp-text=\"state.plain\">untouched</span>",
            ),
        );
        host.state
            .namespace("myPlugin")
            .insert("plain".into(), J::String("<b>not trusted</b>".into()));

        // Serialized client JSON must only expose `{"wpServerHtml": true}`, never the raw HTML.
        let payload = host.state.to_script_module_data().expect("payload");
        assert_eq!(
            payload["state"]["myPlugin"]["trustedMarkup"],
            serde_json::json!({ "wpServerHtml": true })
        );
        assert!(!payload.to_string().contains("<strong>Hello</strong>"));

        // Trusted DangerousHtml injects raw HTML without processing directives inside it.
        let html = br#"<div data-wp-interactive="myPlugin"><div data-wp-html="state.trustedMarkup">fallback</div><div data-wp-html="state.plain">fallback</div></div>"#;
        let out = String::from_utf8(process_directives_with_host(&mut host, html).unwrap())
            .expect("utf8");
        assert!(
            out.contains(
                r#"<div data-wp-html="state.trustedMarkup"><strong>Hello</strong><span data-wp-text="state.plain">untouched</span></div>"#
            ),
            "expected raw trusted HTML injection without nested directive processing: {out}"
        );
        // Plain unmarked strings MUST NOT be injected as raw HTML; content is cleared.
        assert!(
            out.contains(r#"<div data-wp-html="state.plain"></div>"#),
            "plain string must not inject raw HTML: {out}"
        );
    }

    #[test]
    fn wp72_data_wp_html_respects_conflicts_and_void_or_raw_elements() {
        let mut host = TestHost::new();
        host.state.set_dangerous_html(
            "myPlugin",
            "markup",
            wp_interactivity_as_dangerous_html("<em>ok</em>"),
        );
        let html = br#"<div data-wp-interactive="myPlugin"><div data-wp-html="state.markup" data-wp-text="state.missing">keep</div><textarea data-wp-html="state.markup">keep</textarea></div>"#;
        let out = String::from_utf8(process_directives_with_host(&mut host, html).unwrap())
            .expect("utf8");
        // Conflict with data-wp-text skips data-wp-html (data-wp-text clears it to empty).
        assert!(!out.contains("<em>ok</em>"), "unexpected injection: {out}");
        // Raw-text element <textarea> is untouched.
        assert!(
            out.contains(r#"<textarea data-wp-html="state.markup">keep</textarea>"#),
            "textarea should be untouched: {out}"
        );
    }

    #[test]
    fn wp72_data_wp_bind_strips_event_handlers_and_tracks_router_state() {
        let mut host = TestHost::new();
        host.state
            .namespace("myPlugin")
            .insert("handler".into(), J::String("alert(1)".into()));
        host.state
            .namespace("myPlugin")
            .insert("title".into(), J::String("safe".into()));
        let html = br#"<button data-wp-interactive="myPlugin" data-wp-bind--onclick="state.handler" data-wp-bind--title="state.title">Hi</button>"#;
        let out = String::from_utf8(process_directives_with_host(&mut host, html).unwrap())
            .expect("utf8");
        assert!(
            !out.contains("onclick"),
            "event handler must be stripped: {out}"
        );
        assert!(
            out.contains(r#"title="safe""#),
            "safe attribute kept: {out}"
        );

        // RouterState defaults and fields.
        assert!(!host.state.router.navigating);
        assert_eq!(host.state.router.initiator, None);
        host.state.router = RouterState {
            navigating: true,
            initiator: Some("link".into()),
        };
        assert!(host.state.router.navigating);
        assert_eq!(host.state.router.initiator.as_deref(), Some("link"));
    }

    #[test]
    fn data_wp_bind_escapes_disallowed_uri_protocols_and_srcset() {
        let mut host = TestHost::new();
        host.state
            .namespace("p")
            .insert("bad".into(), J::String("javascript:alert(1)".into()));
        host.state.namespace("p").insert(
            "good".into(),
            J::String("https://example.com/a?x=1&y=2".into()),
        );
        host.state.namespace("p").insert(
            "srcset".into(),
            J::String("javascript:alert(1) 1x, https://example.com/img.png 2x".into()),
        );
        let html = br#"<div data-wp-interactive="p"><a data-wp-bind--href="state.bad">bad</a><a data-wp-bind--href="state.good">good</a><img data-wp-bind--src="state.bad" data-wp-bind--srcset="state.srcset" /><form data-wp-bind--action="state.bad"></form></div>"#;
        let out = String::from_utf8(process_directives_with_host(&mut host, html).unwrap())
            .expect("utf8");
        assert!(
            !out.contains("javascript:"),
            "javascript: protocol must be stripped by esc_url: {out}"
        );
        assert!(
            out.contains(r#"href="https://example.com/a?x=1&#038;y=2""#),
            "valid https URL must be preserved and escaped: {out}"
        );
        assert!(
            out.contains(r#"srcset="https://example.com/img.png 2x""#),
            "valid srcset candidate must be kept while bad scheme is dropped: {out}"
        );
    }

    #[test]
    fn data_wp_html_uses_random_placeholder_and_ignores_spoofed_comments() {
        let mut host = TestHost::new();
        host.state.set_dangerous_html(
            "myPlugin",
            "markup",
            wp_interactivity_as_dangerous_html("<strong>REAL</strong>"),
        );
        // Attacker embeds the old predictable static comment in untrusted markup.
        let html = br#"<div data-wp-interactive="myPlugin"><p><!--wp-interactivity-dangerous-html-theme:0--></p><div data-wp-html="state.markup">fallback</div></div>"#;
        let out = String::from_utf8(process_directives_with_host(&mut host, html).unwrap())
            .expect("utf8");
        assert_eq!(
            out.matches("<strong>REAL</strong>").count(),
            1,
            "spoofed static comment must not be substituted: {out}"
        );
        assert!(
            out.contains("<p><!--wp-interactivity-dangerous-html-theme:0--></p>"),
            "spoofed static comment should remain untouched: {out}"
        );
        let m1 = generate_html_marker().unwrap();
        let m2 = generate_html_marker().unwrap();
        assert_ne!(m1, m2, "markers must be CSPRNG-random per render");
    }
}
