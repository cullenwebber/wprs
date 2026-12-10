//! block-supports/states.php: per-instance pseudo-state (`:hover`) and
//! responsive (`@mobile`/`@tablet`) styles, stored in the block-supports
//! style store under a `wp-states-<hash>` class.
use crate::{ThemeContext, ThemeError, style_engine, theme_json};
use md5::{Digest, Md5};
use serde_json::{Map, Value as Json};
use wprs_blocks::registry::{self, BlockType};
use wprs_html::tag_processor::TagProcessor;
use wprs_php::{Key, PhpArray, Value};

fn unsupported<T>(what: &str) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(what.to_string()))
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

/// WP_Theme_JSON::VALID_BLOCK_PSEUDO_SELECTORS.
fn pseudo_states(block_name: &[u8]) -> &'static [&'static str] {
    match block_name {
        b"core/button" | b"core/navigation-link" => {
            &[":hover", ":focus", ":focus-visible", ":active"]
        }
        _ => &[],
    }
}

/// PHP `empty($v) || ! is_array($v)` negated: a non-empty array.
fn non_empty_array(value: Option<&Value>) -> Option<&PhpArray> {
    match value {
        Some(Value::Array(array)) if !array.is_empty() => Some(array),
        _ => None,
    }
}

fn style_has_viewport_key(style: &PhpArray) -> bool {
    style.iter().any(|(k, v)| {
        matches!(k, Key::String(bytes) if bytes.starts_with(b"@"))
            && matches!(v, Value::Array(arr) if !arr.is_empty())
    })
}

/// wp_normalize_state_preset_vars.
fn normalize_preset_vars(value: &Value) -> Value {
    match value {
        Value::Array(array) => {
            let mut out = PhpArray::new();
            for (k, v) in array.iter() {
                out.insert(k.clone(), normalize_preset_vars(v));
            }
            Value::Array(out)
        }
        Value::String(s) if s.starts_with(b"var:preset|") => {
            let name: Vec<u8> = s[b"var:".len()..]
                .iter()
                .flat_map(|&b| if b == b'|' { b"--".to_vec() } else { vec![b] })
                .collect();
            Value::String([b"var(--wp--".as_slice(), &name, b")"].concat())
        }
        other => other.clone(),
    }
}

/// array_replace_recursive( $base, $replacement ).
fn replace_recursive(base: &mut PhpArray, replacement: &PhpArray) {
    for (k, value) in replacement.iter() {
        match (base.get_mut(k), value) {
            (Some(Value::Array(existing)), Value::Array(inner)) => {
                replace_recursive(existing, inner)
            }
            _ => base.insert(k.clone(), value.clone()),
        }
    }
}

struct Group {
    selector: Option<String>,
    style: PhpArray,
}

/// wp_add_state_style_group.
fn add_group(groups: &mut Vec<Group>, selector: Option<&str>, style: PhpArray) {
    let group_key = selector.unwrap_or("");
    if let Some(group) = groups
        .iter_mut()
        .find(|group| group.selector.as_deref().unwrap_or("") == group_key)
    {
        replace_recursive(&mut group.style, &style);
        return;
    }
    let mut group = Group {
        selector: selector.map(str::to_string),
        style: PhpArray::new(),
    };
    replace_recursive(&mut group.style, &style);
    groups.push(group);
}

fn single(feature: &Key, value: Value) -> PhpArray {
    let mut array = PhpArray::new();
    array.insert(feature.clone(), value);
    array
}

/// wp_get_state_style_groups.
fn style_groups(
    state_style: &PhpArray,
    selectors: &Map<String, Json>,
) -> Result<Vec<Group>, ThemeError> {
    let root = selectors.get("root").and_then(Json::as_str);
    let mut groups = Vec::new();
    for (feature, feature_styles) in state_style.iter() {
        let feature_name = match feature {
            Key::String(name) => String::from_utf8_lossy(name).into_owned(),
            Key::Int(index) => index.to_string(),
        };
        match (selectors.get(&feature_name), feature_styles) {
            (Some(Json::String(selector)), _) => {
                add_group(
                    &mut groups,
                    Some(selector),
                    single(feature, feature_styles.clone()),
                );
            }
            (Some(Json::Object(sub_selectors)), Value::Array(styles)) => {
                let mut remaining = styles.clone();
                for (subfeature, sub_selector) in sub_selectors {
                    let Json::String(sub_selector) = sub_selector else {
                        continue;
                    };
                    let sub_key = key(subfeature);
                    if subfeature == "root" {
                        continue;
                    }
                    let Some(sub_style) = styles.get(&sub_key) else {
                        continue;
                    };
                    add_group(
                        &mut groups,
                        Some(sub_selector),
                        single(feature, Value::Array(single(&sub_key, sub_style.clone()))),
                    );
                    remaining.remove(&sub_key);
                }
                if !remaining.is_empty() {
                    let selector = match sub_selectors.get("root") {
                        Some(Json::String(selector)) => Some(selector.as_str()),
                        Some(Json::Null) | None => root,
                        Some(_) => return unsupported("non-string feature root selector"),
                    };
                    add_group(
                        &mut groups,
                        selector,
                        single(feature, Value::Array(remaining)),
                    );
                }
            }
            (Some(Json::Array(_)), _) => return unsupported("list-valued block selectors"),
            _ => add_group(&mut groups, root, single(feature, feature_styles.clone())),
        }
    }
    Ok(groups)
}

struct Rule {
    state: String,
    selector: Option<String>,
    declarations: Vec<(Vec<u8>, Value)>,
    rules_group: Option<String>,
}

/// `states.php::wp_state_paints_own_background` (WordPress 7.2).
fn state_paints_own_background(style: &PhpArray) -> bool {
    registry::array_get(style, &["background", "gradient"]).is_some_and(Value::to_bool)
        || registry::array_get(style, &["background", "backgroundImage"])
            .is_some_and(Value::to_bool)
        || registry::array_get(style, &["color", "gradient"]).is_some_and(Value::to_bool)
}

fn valid_background_clip(style: &PhpArray) -> &str {
    match registry::array_get(style, &["background", "backgroundClip"]) {
        Some(Value::String(bytes)) => match std::str::from_utf8(bytes) {
            Ok(s) if style_engine::VALID_BACKGROUND_CLIP_VALUES.contains(&s) => s,
            _ => "",
        },
        _ => "",
    }
}

/// `states.php::wp_get_state_text_clip_escape` (WordPress 7.2).
pub(crate) fn state_text_clip_escape(
    state_style: &PhpArray,
    base_clip: &str,
) -> Vec<(Vec<u8>, Value)> {
    let state_clip = valid_background_clip(state_style);
    if state_clip.is_empty()
        || state_clip == "text"
        || base_clip != "text"
        || state_paints_own_background(state_style)
    {
        return Vec::new();
    }
    vec![(
        b"background-image".to_vec(),
        Value::String(b"unset".to_vec()),
    )]
}

/// `states.php::wp_get_state_text_fill_reset` (WordPress 7.2).
pub(crate) fn state_text_fill_reset(state_style: &PhpArray) -> Vec<(Vec<u8>, Value)> {
    let state_clip = valid_background_clip(state_style);
    let has_text_color =
        registry::array_get(state_style, &["color", "text"]).is_some_and(Value::to_bool);
    if !state_clip.is_empty() || !has_text_color || state_paints_own_background(state_style) {
        return Vec::new();
    }
    vec![(
        b"-webkit-text-fill-color".to_vec(),
        Value::String(b"currentColor".to_vec()),
    )]
}

/// `states.php::wp_get_state_style_with_fallback_dimension_styles` (WordPress 7.2).
fn with_fallback_dimension_styles(style: &PhpArray) -> PhpArray {
    let Some(Value::Array(dimensions)) = style.get(&key("dimensions")) else {
        return style.clone();
    };
    if dimensions.is_empty() {
        return style.clone();
    }
    let explicit_aspect_ratio = match dimensions.get(&key("aspectRatio")) {
        Some(Value::String(s)) => {
            let trimmed = wprs_formatting::protocols::trim(s);
            !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case(b"auto")
        }
        _ => false,
    };
    if explicit_aspect_ratio {
        let mut out = style.clone();
        let mut dims = dimensions.clone();
        dims.insert(key("minHeight"), Value::String(b"unset".to_vec()));
        dims.insert(key("height"), Value::String(b"unset".to_vec()));
        out.insert(key("dimensions"), Value::Array(dims));
        return out;
    }
    let has_non_blank = |name: &str| match dimensions.get(&key(name)) {
        Some(Value::String(s)) => !wprs_formatting::protocols::trim(s).is_empty(),
        Some(Value::Int(_) | Value::Float(_)) => true,
        _ => false,
    };
    if has_non_blank("minHeight") || has_non_blank("height") {
        let mut out = style.clone();
        let mut dims = dimensions.clone();
        dims.insert(key("aspectRatio"), Value::String(b"unset".to_vec()));
        out.insert(key("dimensions"), Value::Array(dims));
        return out;
    }
    style.clone()
}

/// wp_add_block_state_style_rule (WordPress 7.2: adds fallback dimension styles and base_style text clip escapes).
fn add_rule(
    rules: &mut Vec<Rule>,
    state: &str,
    selector: Option<&str>,
    style: &PhpArray,
    rules_group: Option<&str>,
    base_style: Option<&PhpArray>,
) -> Result<(), ThemeError> {
    if style.is_empty() {
        return Ok(());
    }
    let style = with_fallback_dimension_styles(style);
    // wp_normalize_state_style_for_css_output: layout is rendered by the
    // layout support.
    let mut normalized = style.clone();
    normalized.remove(&key("layout"));
    let normalized = normalize_preset_vars(&Value::Array(normalized));
    let mut declarations = style_engine::parse_block_styles(&normalized, false)?
        .declarations
        .0;
    if let Some(Value::Array(typography)) = style.get(&key("typography"))
        && let Some(Value::String(text_align)) = typography.get(&key("textAlign"))
        && !wprs_formatting::protocols::trim(text_align).is_empty()
    {
        set(
            &mut declarations,
            b"text-align",
            Value::String(text_align.clone()),
        );
    }
    if let Some(base) = base_style {
        let base_clip = match registry::array_get(base, &["background", "backgroundClip"]) {
            Some(Value::String(b)) => std::str::from_utf8(b).unwrap_or(""),
            _ => "",
        };
        for (prop, val) in state_text_clip_escape(&style, base_clip) {
            set(&mut declarations, &prop, val);
        }
        for (prop, val) in state_text_fill_reset(&style) {
            set(&mut declarations, &prop, val);
        }
    }
    if declarations.is_empty() {
        return Ok(());
    }
    rules.push(Rule {
        state: state.to_string(),
        selector: selector.map(str::to_string),
        declarations,
        rules_group: rules_group.map(str::to_owned),
    });
    Ok(())
}

fn set(declarations: &mut Vec<(Vec<u8>, Value)>, property: &[u8], value: Value) {
    if let Some((_, existing)) = declarations.iter_mut().find(|(p, _)| p == property) {
        *existing = value;
    } else {
        declarations.push((property.to_vec(), value));
    }
}

/// wp_get_block_state_style_rules for one state.
fn state_rules(
    rules: &mut Vec<Rule>,
    state: &str,
    state_style: &PhpArray,
    block_type: &BlockType,
    rules_group: Option<&str>,
    base_style: Option<&PhpArray>,
) -> Result<(), ThemeError> {
    let base_style = if registry::block_has_support(
        Some(block_type),
        &["background", "backgroundClip"],
        false,
    ) {
        base_style
    } else {
        None
    };
    for group in style_groups(state_style, &block_type.selectors)? {
        add_rule(
            rules,
            state,
            group.selector.as_deref(),
            &group.style,
            rules_group,
            base_style,
        )?;
    }
    Ok(())
}

/// `isset( $d[$p] ) && '' !== $d[$p]`.
fn has(declarations: &[(Vec<u8>, Value)], property: &[u8]) -> bool {
    declarations
        .iter()
        .find(|(p, _)| p == property)
        .is_some_and(|(_, value)| {
            !matches!(value, Value::Null) && *value != Value::String(Vec::new())
        })
}

/// wp_get_state_declarations_with_background_resets.
fn with_background_resets(declarations: &[(Vec<u8>, Value)]) -> Vec<(Vec<u8>, Value)> {
    let mut out = declarations.to_vec();
    if has(declarations, b"background-color")
        && !has(declarations, b"background")
        && !has(declarations, b"background-image")
    {
        set(
            &mut out,
            b"background-image",
            Value::String(b"unset".to_vec()),
        );
    }
    out
}

/// wp_get_state_declarations_with_fallback_border_styles.
fn with_fallback_border_styles(declarations: &[(Vec<u8>, Value)]) -> Vec<(Vec<u8>, Value)> {
    let mut out = declarations.to_vec();
    let has_style = has(declarations, b"border-style");
    if !has_style && (has(declarations, b"border-color") || has(declarations, b"border-width")) {
        set(&mut out, b"border-style", Value::String(b"solid".to_vec()));
    }
    for side in ["top", "right", "bottom", "left"] {
        let style = format!("border-{side}-style");
        let color = format!("border-{side}-color");
        let width = format!("border-{side}-width");
        if !has_style
            && !has(declarations, style.as_bytes())
            && (has(declarations, color.as_bytes()) || has(declarations, width.as_bytes()))
        {
            set(&mut out, style.as_bytes(), Value::String(b"solid".to_vec()));
        }
    }
    out
}

/// wp_split_selector_list.
fn split_selector_list(selector: &str) -> Vec<String> {
    if !selector.contains(',') {
        return vec![selector.to_string()];
    }
    let mut selectors = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    for ch in selector.chars() {
        match ch {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            ',' if depth == 0 => {
                selectors.push(std::mem::take(&mut current));
                continue;
            }
            _ => {}
        }
        current.push(ch);
    }
    selectors.push(current);
    selectors
}

/// The `/^([.#]?[-_a-zA-Z0-9]+|\[[^\]]+\])/` prefix length.
fn leading_selector_len(selector: &str) -> Option<usize> {
    let bytes = selector.as_bytes();
    if bytes.first() == Some(&b'[') {
        let close = bytes[1..].iter().position(|&b| b == b']')?;
        return (close > 0).then_some(close + 2);
    }
    let start = usize::from(matches!(bytes.first(), Some(b'.' | b'#')));
    let len = bytes[start..]
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        .count();
    (len > 0).then_some(start + len)
}

/// PHP trim() default character set.
fn php_trim(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\0' | '\x0b'))
}

/// `states.php::wp_get_state_selector_ancestor` (WordPress 7.2).
fn state_selector_ancestor<'a>(selector: &'a str, block_name: Option<&str>) -> &'a str {
    let Some(block_name) = block_name.filter(|s| !s.is_empty()) else {
        return "";
    };
    let Some(rest) = selector.strip_prefix(".wp-block-") else {
        return "";
    };
    let class_len = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        .count();
    if class_len == 0 {
        return "";
    }
    let leading_class = &selector[1..1 + "wp-block-".len() + class_len];
    let default_class = format!(
        "wp-block-{}",
        block_name.replace("core/", "").replace('/', "-")
    );
    if leading_class == default_class {
        return "";
    }

    let bytes = selector.as_bytes();
    let mut ancestor_length = 0usize;
    let mut next_compound = String::new();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'(' || ch == b'[' {
            depth += 1;
        } else if (ch == b')' || ch == b']') && depth > 0 {
            depth -= 1;
        } else if depth == 0 && b" \t\n\r\x0c>+~".contains(&ch) {
            if ancestor_length > 0 {
                break;
            }
            let mut j = i;
            while j < bytes.len() && b" \t\n\r\x0c>+~".contains(&bytes[j]) {
                j += 1;
            }
            ancestor_length = j;
            i = j;
            continue;
        } else if depth == 0 && ancestor_length > 0 {
            next_compound.push(ch as char);
        }
        i += 1;
    }

    if next_compound.is_empty() || next_compound.contains(".wp-block-") {
        return "";
    }
    &selector[..ancestor_length]
}

/// wp_build_state_selector (WordPress 7.2: adds optional `block_name` for ancestor preservation).
fn build_selector(
    base: &str,
    block_selector: Option<&str>,
    state: &str,
    block_name: Option<&str>,
) -> String {
    let Some(block_selector) = block_selector.filter(|s| !php_trim(s).is_empty()) else {
        return format!("{base}{state}");
    };
    let mut scoped = Vec::new();
    for selector in split_selector_list(block_selector) {
        let selector = php_trim(&selector);
        if selector.is_empty() {
            continue;
        }
        let ancestor = state_selector_ancestor(selector, block_name);
        let selector = &selector[ancestor.len()..];
        match leading_selector_len(selector) {
            Some(len) => scoped.push(format!("{ancestor}{base}{}{state}", &selector[len..])),
            None => scoped.push(format!("{ancestor}{base}{state}")),
        }
    }
    if scoped.is_empty() {
        format!("{base}{state}")
    } else {
        scoped.join(", ")
    }
}

fn declarations_json(declarations: &[(Vec<u8>, Value)]) -> Result<Json, ThemeError> {
    let mut map = Map::new();
    for (property, value) in declarations {
        let Value::String(value) = value else {
            return unsupported("non-string state declaration");
        };
        map.insert(
            String::from_utf8_lossy(property).into_owned(),
            Json::String(String::from_utf8_lossy(value).into_owned()),
        );
    }
    Ok(Json::Object(map))
}

/// wp_get_block_state_unique_class: md5 of wp_json_encode().
fn unique_class(block_name: &str, rules: &[Rule]) -> Result<String, ThemeError> {
    let mut list = Vec::new();
    for rule in rules {
        let mut entry = Map::new();
        entry.insert("state".into(), Json::String(rule.state.clone()));
        entry.insert(
            "selector".into(),
            rule.selector.clone().map_or(Json::Null, Json::String),
        );
        entry.insert(
            "declarations".into(),
            declarations_json(&rule.declarations)?,
        );
        if let Some(group) = &rule.rules_group {
            entry.insert("rules_group".into(), Json::String(group.clone()));
        }
        list.push(Json::Object(entry));
    }
    let mut input = Map::new();
    input.insert("blockName".into(), Json::String(block_name.into()));
    input.insert("rules".into(), Json::Array(list));
    let input = serde_json::to_string(&Json::Object(input))
        .expect("states JSON")
        .replace('/', "\\/");
    if !input.is_ascii() {
        return unsupported("non-ASCII state style hash input");
    }
    let hash = format!("{:x}", Md5::digest(input.as_bytes()));
    Ok(format!("wp-states-{}", &hash[..8]))
}

/// wp_get_block_css_selector( $block_type ) for the `root` target.
fn root_selector(block_type: &BlockType) -> String {
    if let Some(Json::String(root)) = block_type.selectors.get("root") {
        return root.clone();
    }
    if let Some(Value::String(selector)) = block_type.supports.get(&key("__experimentalSelector")) {
        return String::from_utf8_lossy(selector).into_owned();
    }
    format!(
        ".wp-block-{}",
        block_type.name.replace("core/", "").replace('/', "-")
    )
}

/// wp_get_block_state_element_selectors.
fn element_selectors(root_selector: &str) -> Vec<(String, String)> {
    if php_trim(root_selector).is_empty() {
        return Vec::new();
    }
    let block_selectors = split_selector_list(root_selector);
    let mut out = Vec::new();
    let Some(elements) = theme_json::constants()["ELEMENTS"].as_object() else {
        return out;
    };
    for (name, element_selector) in elements {
        let Some(element_selector) = element_selector.as_str() else {
            continue;
        };
        let mut selectors = Vec::new();
        for block_selector in &block_selectors {
            let block_selector = php_trim(block_selector);
            if block_selector.is_empty() {
                continue;
            }
            if block_selector == element_selector {
                selectors = vec![element_selector.to_string()];
                break;
            }
            if !element_selector.contains(',') {
                selectors.push(format!("{block_selector} {element_selector}"));
                continue;
            }
            let prepended: Vec<String> = split_selector_list(element_selector)
                .iter()
                .map(|selector| format!("{block_selector} {selector}"))
                .collect();
            selectors.push(prepended.join(","));
        }
        if !selectors.is_empty() {
            out.push((name.clone(), selectors.join(",")));
        }
    }
    out
}

/// The responsive `elements` branch of wp_render_block_states_support.
fn element_rules(
    rules: &mut Vec<Rule>,
    elements: &PhpArray,
    block_type: &BlockType,
    media_query: &str,
) -> Result<(), ThemeError> {
    let selectors = element_selectors(&root_selector(block_type));
    let pseudo_constants = &theme_json::constants()["VALID_ELEMENT_PSEUDO_SELECTORS"];
    for (element_name, element_style) in elements.iter() {
        let Some(element_style) = non_empty_array(Some(element_style)) else {
            continue;
        };
        let element_name = match element_name {
            Key::String(name) => String::from_utf8_lossy(name).into_owned(),
            Key::Int(index) => index.to_string(),
        };
        let Some((_, selector)) = selectors
            .iter()
            .find(|(name, selector)| *name == element_name && !selector.is_empty())
        else {
            continue;
        };
        let element_pseudo: Vec<&str> = pseudo_constants[element_name.as_str()]
            .as_array()
            .map(|states| states.iter().filter_map(Json::as_str).collect())
            .unwrap_or_default();
        let mut root = element_style.clone();
        for state in &element_pseudo {
            root.remove(&key(state));
        }
        add_rule(rules, "", Some(selector), &root, Some(media_query), None)?;
        for state in &element_pseudo {
            if let Some(state_style) = non_empty_array(element_style.get(&key(state))) {
                add_rule(
                    rules,
                    state,
                    Some(selector),
                    state_style,
                    Some(media_query),
                    None,
                )?;
            }
        }
    }
    Ok(())
}

/// wp_render_block_states_support, called by the render_block filter once
/// the block has a non-empty style attribute and a registered type.
///
/// Returns `Ok(None)` when the block has no active pseudo-state or responsive
/// rules so callers retain the original HTML buffer without copying.
pub fn render<C: ThemeContext>(
    ctx: &mut C,
    value: &Value,
    content: &[u8],
) -> Result<Option<Vec<u8>>, ThemeError> {
    let name = wprs_blocks::render::shallow_block_name(value)
        .map_err(|error| ThemeError::Unsupported(error.to_string()))?;
    let Some(name) = name else {
        return Ok(None);
    };
    let Some(block_type) = registry::get_registered(name) else {
        return Ok(None);
    };
    let Some(attrs) = wprs_blocks::render::shallow_block_attrs(value) else {
        return Ok(None);
    };
    let Some(style) = non_empty_array(registry::array_get(attrs, &["style"])) else {
        return Ok(None);
    };
    let pseudo = pseudo_states(name);
    let has_pseudo = pseudo
        .iter()
        .any(|state| non_empty_array(style.get_bytes(state.as_bytes())).is_some());
    let has_viewport = style_has_viewport_key(style);
    if !has_pseudo && !has_viewport {
        return Ok(None);
    }
    let mut rules = Vec::new();
    if has_pseudo {
        for state in pseudo {
            if let Some(state_style) = non_empty_array(style.get_bytes(state.as_bytes())) {
                state_rules(
                    &mut rules,
                    state,
                    state_style,
                    block_type,
                    None,
                    Some(style),
                )?;
            }
        }
    }
    if has_viewport {
        let queries = crate::layout::viewport_media_queries(ctx)?;
        for (breakpoint, media_query) in queries.iter().map(|(b, q)| (*b, q.as_str())) {
            let Some(viewport) = non_empty_array(style.get_bytes(breakpoint.as_bytes())) else {
                continue;
            };
            let mut root = viewport.clone();
            root.remove_bytes(b"elements");
            for state in pseudo {
                root.remove_bytes(state.as_bytes());
            }
            if !root.is_empty() {
                state_rules(
                    &mut rules,
                    "",
                    &root,
                    block_type,
                    Some(media_query),
                    Some(style),
                )?;
            }
            if let Some(elements) = non_empty_array(viewport.get_bytes(b"elements")) {
                element_rules(&mut rules, elements, block_type, media_query)?;
            }
            let mut viewport_base = style.clone();
            if !root.is_empty() {
                replace_recursive(&mut viewport_base, &root);
            }
            for state in pseudo {
                if let Some(state_style) = non_empty_array(viewport.get_bytes(state.as_bytes())) {
                    state_rules(
                        &mut rules,
                        state,
                        state_style,
                        block_type,
                        Some(media_query),
                        Some(&viewport_base),
                    )?;
                }
            }
        }
    }
    if rules.is_empty() {
        return Ok(None);
    }
    let class = unique_class(block_type.name, &rules)?;
    for rule in &rules {
        let selector = build_selector(
            &format!(".{class}"),
            rule.selector.as_deref(),
            &rule.state,
            Some(block_type.name),
        );
        let group = rule.rules_group.as_deref().unwrap_or("");
        let important = style_engine::declarations_object(
            ctx,
            &style_engine::Declarations(with_background_resets(&rule.declarations)),
        )?;
        style_engine::store_important_rule(ctx, &selector, group, &important)?;
        let mut fallback = with_fallback_border_styles(&rule.declarations);
        fallback.retain(|(property, _)| !rule.declarations.iter().any(|(p, _)| p == property));
        if !fallback.is_empty() {
            let fallback =
                style_engine::declarations_object(ctx, &style_engine::Declarations(fallback))?;
            style_engine::store_grouped_rule(ctx, &selector, group, &fallback)?;
        }
    }
    let mut tags = TagProcessor::new(content);
    if tags.next_tag(None) {
        tags.add_class(class.as_bytes());
    }
    Ok(Some(tags.get_updated_html()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_block_selectors() {
        assert_eq!(build_selector(".c", None, ":hover", None), ".c:hover");
        assert_eq!(
            build_selector(
                ".c",
                Some(".wp-block-button .wp-block-button__link"),
                ":hover",
                Some("core/button")
            ),
            ".c .wp-block-button__link:hover"
        );
        assert_eq!(
            build_selector(
                ".c",
                Some(".wp-block-image img, .wp-block-image .x"),
                "",
                Some("core/image")
            ),
            ".c img, .c .x"
        );
        assert_eq!(build_selector(".c", Some("[data-x] a"), "", None), ".c a");
        assert_eq!(build_selector(".c", Some(":is(a,b)"), "", None), ".c");
        assert_eq!(
            build_selector(
                ".c",
                Some(".wp-block-list > li"),
                ":hover",
                Some("core/list-item")
            ),
            ".wp-block-list > .c:hover"
        );
    }

    #[test]
    fn prefixes_element_selectors() {
        let selectors = element_selectors(".wp-block-group");
        let get = |name: &str| {
            selectors
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, s)| s.clone())
        };
        assert_eq!(
            get("link").as_deref(),
            Some(".wp-block-group a:where(:not(.wp-element-button))")
        );
        assert_eq!(
            get("button").as_deref(),
            Some(".wp-block-group .wp-element-button,.wp-block-group  .wp-block-button__link")
        );
        assert_eq!(
            element_selectors("h1")
                .iter()
                .find(|(n, _)| n == "h1")
                .map(|(_, s)| s.as_str()),
            Some("h1")
        );
        assert!(element_selectors("  ").is_empty());
    }

    #[test]
    fn converts_preset_vars() {
        assert_eq!(
            normalize_preset_vars(&Value::String(b"var:preset|color|contrast".to_vec())),
            Value::String(b"var(--wp--preset--color--contrast)".to_vec())
        );
    }

    #[test]
    fn wp72_text_clip_escapes_and_fallback_dimensions() {
        let state_unclip = match Value::from_json(serde_json::json!({
            "background": { "backgroundClip": "border-box" }
        })) {
            Value::Array(a) => a,
            _ => unreachable!(),
        };
        assert_eq!(
            state_text_clip_escape(&state_unclip, "text"),
            vec![(
                b"background-image".to_vec(),
                Value::String(b"unset".to_vec())
            )]
        );
        assert!(state_text_clip_escape(&state_unclip, "border-box").is_empty());

        let state_text_color = match Value::from_json(serde_json::json!({
            "color": { "text": "#ff0000" }
        })) {
            Value::Array(a) => a,
            _ => unreachable!(),
        };
        assert_eq!(
            state_text_fill_reset(&state_text_color),
            vec![(
                b"-webkit-text-fill-color".to_vec(),
                Value::String(b"currentColor".to_vec())
            )]
        );

        let dim_ratio = match Value::from_json(serde_json::json!({
            "dimensions": { "aspectRatio": "16/9" }
        })) {
            Value::Array(a) => a,
            _ => unreachable!(),
        };
        let with_ratio_fb = with_fallback_dimension_styles(&dim_ratio);
        assert_eq!(
            registry::array_get(&with_ratio_fb, &["dimensions", "minHeight"]),
            Some(&Value::String(b"unset".to_vec()))
        );
        assert_eq!(
            registry::array_get(&with_ratio_fb, &["dimensions", "height"]),
            Some(&Value::String(b"unset".to_vec()))
        );

        let dim_height = match Value::from_json(serde_json::json!({
            "dimensions": { "height": "200px" }
        })) {
            Value::Array(a) => a,
            _ => unreachable!(),
        };
        let with_height_fb = with_fallback_dimension_styles(&dim_height);
        assert_eq!(
            registry::array_get(&with_height_fb, &["dimensions", "aspectRatio"]),
            Some(&Value::String(b"unset".to_vec()))
        );
    }

    #[test]
    fn style_has_viewport_key_detects_non_empty_at_breakpoints_only() {
        let plain = match Value::from_json(serde_json::json!({
            "color": { "text": "#111" },
            "spacing": { "padding": { "top": "10px" } },
            "@mobile": {}
        })) {
            Value::Array(a) => a,
            _ => unreachable!(),
        };
        assert!(!style_has_viewport_key(&plain));

        let responsive = match Value::from_json(serde_json::json!({
            "color": { "text": "#111" },
            "@mobile": { "typography": { "fontSize": "14px" } }
        })) {
            Value::Array(a) => a,
            _ => unreachable!(),
        };
        assert!(style_has_viewport_key(&responsive));
    }
}
