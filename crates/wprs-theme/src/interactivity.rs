//! WP_Interactivity_API: the server-side state store and directive
//! processing (class-wp-interactivity-api.php, 7.1.4).
//!
//! Ported: `data-wp-interactive`, `data-wp-context`, `data-wp-bind`,
//! `data-wp-class`, `data-wp-style`, `data-wp-text`, derived state closures of
//! the core blocks that register them (`Derived`), and the state printed into
//! the `@wordpress/interactivity` script module data. `data-wp-each` and
//! `data-wp-router-region` refuse.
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

/// The `$state_data` and `$derived_state_closures` of the request's
/// WP_Interactivity_API instance.
#[derive(Debug, Clone, Default)]
pub struct InteractivityState {
    /// Namespace => state array. A closure is stored as an empty object (its
    /// wp_json_encode form) with its getter in `derived`.
    pub state: Vec<(String, Map<String, J>)>,
    /// (namespace, path inside the state, getter).
    pub derived: Vec<(String, String, Derived)>,
    /// Namespace => the derived state paths read while rendering.
    pub closures: Vec<(String, Vec<String>)>,
    /// Namespace => config array (wp_interactivity_config).
    pub config: Vec<(String, Map<String, J>)>,
}

impl InteractivityState {
    fn namespace(&mut self, ns: &str) -> &mut Map<String, J> {
        if let Some(at) = self.state.iter().position(|(n, _)| n == ns) {
            return &mut self.state[at].1;
        }
        self.state.push((ns.to_string(), Map::new()));
        &mut self.state.last_mut().unwrap().1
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
    let store = &ctx.theme_state().interactivity;
    if store.state.is_empty() && store.closures.is_empty() && store.config.is_empty() {
        return None;
    }
    let mut data = Map::new();
    let config: Map<String, J> = store
        .config
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k.clone(), J::Object(v.clone())))
        .collect();
    if !config.is_empty() {
        data.insert("config".into(), J::Object(config));
    }
    let state: Map<String, J> = store
        .state
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k.clone(), J::Object(v.clone())))
        .collect();
    if !state.is_empty() {
        data.insert("state".into(), J::Object(state));
    }
    let closures: Map<String, J> = store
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

const PROCESSORS: [&str; 8] = [
    "data-wp-interactive",
    "data-wp-router-region",
    "data-wp-context",
    "data-wp-bind",
    "data-wp-class",
    "data-wp-style",
    "data-wp-text",
    "data-wp-each",
];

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

struct Processor<'a, C: ThemeContext> {
    ctx: &'a mut C,
    namespaces: Vec<Option<String>>,
    contexts: Vec<Map<String, J>>,
}

impl<C: ThemeContext> Processor<'_, C> {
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
            let store = &self.ctx.theme_state().interactivity;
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
                    .theme_state()
                    .interactivity
                    .derived
                    .iter()
                    .find(|(n, k, _)| *n == ns && *k == key)
                    .map(|(_, _, g)| *g);
                if let Some(getter) = getter {
                    self.namespaces.push(Some(ns.clone()));
                    current = self.derive(getter);
                    self.namespaces.pop();
                    let tracked = segments[..=index].join(".");
                    let closures = &mut self.ctx.theme_state().interactivity.closures;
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
            return;
        }
        let mut new_namespace = None;
        if let Some(Attribute::Value(raw)) = p.get_attribute(b"data-wp-interactive")
            && !raw.is_empty()
            && raw != b"0"
        {
            let raw = String::from_utf8_lossy(&raw).into_owned();
            new_namespace = match serde_json::from_str::<J>(&raw) {
                Ok(J::Object(map)) => match map.get("namespace") {
                    Some(J::String(s)) => Some(s.clone()),
                    _ => None,
                },
                Ok(J::Array(_)) => None,
                _ => Some(raw),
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
            if suffix.starts_with("on") {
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
                    (_, Some(text)) => AttributeValue::Text(text),
                    (J::Bool(b), None) if hyphenated => AttributeValue::Text(if *b {
                        b"true".to_vec()
                    } else {
                        b"false".to_vec()
                    }),
                    (J::Bool(b), None) => AttributeValue::Bool(*b),
                    _ => return unsupported("data-wp-bind value"),
                };
                // WP_HTML_Tag_Processor::set_attribute: URI attributes go
                // through esc_url().
                wprs_formatting::html_api::set_attribute(self.ctx, p, suffix.as_bytes(), value)
                    .map_err(|error| {
                        ThemeError::Unsupported(format!("HTML attribute escaping: {error:?}"))
                    })?;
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
            J::String(s) => crate::comments::esc_html(self.ctx, s.as_bytes())?,
            J::Number(n) => {
                let s = n.to_string();
                if s.contains(['e', 'E']) {
                    return unsupported("exponent numbers in data-wp-text");
                }
                crate::comments::esc_html(self.ctx, s.as_bytes())?
            }
            _ => Vec::new(),
        };
        self.set_content_between_balanced_tags(p, &content)?;
        Ok(())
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
        let escaped = crate::comments::esc_html(self.ctx, new_content)?;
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

/// WP_Interactivity_API::process_directives.
pub fn process_directives<C: ThemeContext>(
    ctx: &mut C,
    html: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    if !html.windows(8).any(|w| w == b"data-wp-") {
        return Ok(html.to_vec());
    }
    let mut processor = Processor {
        ctx,
        namespaces: Vec::new(),
        contexts: Vec::new(),
    };
    Ok(processor.run(html)?.unwrap_or_else(|| html.to_vec()))
}

impl<C: ThemeContext> Processor<'_, C> {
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
            for (mode_enter, run) in [(true, enter), (false, exit)] {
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
                        "data-wp-bind" | "data-wp-class" | "data-wp-style" | "data-wp-text" => {}
                        other => {
                            return unsupported(format!("{other} directives"));
                        }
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
}
