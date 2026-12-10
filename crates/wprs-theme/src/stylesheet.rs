//! CSS custom properties from the resolved theme hierarchy.
use crate::{ThemeError, theme_json, typography};
use serde_json::Value;
use wprs_blocks::registry;

/// _wp_to_kebab_case().
pub fn kebab_case(text: &str) -> Result<String, ThemeError> {
    kebab(text)
}

/// _wp_to_kebab_case: the words the lodash-derived pattern finds, joined by
/// `-` and lowercased with PHP 8's ASCII-only strtolower.
pub(crate) fn kebab(text: &str) -> Result<String, ThemeError> {
    let bytes = wprs_php::functions_php::_wp_to_kebab_case(text.as_bytes())
        .ok_or_else(|| ThemeError::Unsupported("_wp_to_kebab_case".into()))?;
    String::from_utf8(bytes).map_err(|e| ThemeError::Unsupported(format!("_wp_to_kebab_case: {e}")))
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn selector(block: &str) -> String {
    let metadata = registry::metadata(block).unwrap_or(&Value::Null);
    metadata
        .pointer("/selectors/root")
        .or_else(|| metadata.pointer("/supports/__experimentalSelector"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!(".wp-block-{}", block.replace("core/", "").replace('/', "-")))
}

/// WP_Theme_JSON::get_feature_selector over the block's metadata selectors
/// (get_block_selectors: the selectors API, else the legacy
/// `__experimentalSelector` supports scoped by the root selector).
fn feature_selector(block: &str, feature: &str, root: &str) -> String {
    let selectors = block_meta(block).selectors;
    let feature = &selectors[feature];
    feature
        .as_str()
        .or_else(|| feature["root"].as_str())
        .unwrap_or(root)
        .to_owned()
}

/// A setting node's selector after get_stylesheet's `scope` option.
fn node_selector(block: Option<&str>, scope: Option<&str>) -> String {
    let selector = block.map(selector).unwrap_or_else(|| ":root".into());
    match scope {
        Some(scope) if !scope.is_empty() => scope_selector(scope, &selector),
        _ => selector,
    }
}

fn custom_properties(
    tree: &Value,
    prefix: &str,
    output: &mut Vec<(String, String)>,
) -> Result<(), ThemeError> {
    let children: Vec<(String, &Value)> = match tree {
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| (key.clone(), value))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
        _ => return Ok(()),
    };
    for (key, value) in children {
        let name = format!("{prefix}{}", kebab(&key)?);
        if value.is_object() || value.is_array() {
            custom_properties(value, &format!("{name}--"), output)?;
        } else if let Some(value) = scalar(value) {
            output.push((name, value));
        }
    }
    Ok(())
}

/// The variables portion of WP_Theme_JSON::get_stylesheet. Origin order is
/// significant: later presets override a slug while retaining its position.
pub fn variables(data: &Value) -> Result<String, ThemeError> {
    variables_with(data, None)
}

/// get_stylesheet( array( 'variables' ), null, array( 'scope' => $scope ) ):
/// `scope` prefixes every setting node selector. Feature selectors stay
/// unscoped, as in WP_Theme_JSON::get_css_variables. The `root_selector`
/// option never reaches setting nodes: get_stylesheet looks for the `body`
/// selector among them, and the settings root is `:root`.
pub(crate) fn variables_with(data: &Value, scope: Option<&str>) -> Result<String, ThemeError> {
    let c = theme_json::constants();
    let mut nodes = vec![(None, &data["settings"])];
    if let Some(blocks) = data["settings"]["blocks"].as_object() {
        nodes.extend(
            blocks
                .iter()
                .map(|(name, node)| (Some(name.as_str()), node)),
        );
    }
    let mut css = String::new();
    for (block, node) in nodes {
        let root = node_selector(block, scope);
        let mut rules: Vec<(String, Vec<(String, String)>)> = vec![(root.clone(), Vec::new())];
        for preset in c["PRESETS_METADATA"].as_array().unwrap() {
            let Some(template) = preset["css_vars"].as_str() else {
                continue;
            };
            let path = preset["path"].as_array().unwrap();
            let presets = path
                .iter()
                .fold(node, |value, key| &value[key.as_str().unwrap()]);
            let mut values: Vec<(String, String)> = Vec::new();
            for origin in c["VALID_ORIGINS"].as_array().unwrap() {
                if let Some(items) = presets[origin.as_str().unwrap()].as_array() {
                    for item in items {
                        let Some(slug) = scalar(&item["slug"]) else {
                            continue;
                        };
                        let slug = kebab(&slug)?;
                        let value = if let Some(key) = preset["value_key"].as_str() {
                            scalar(&item[key])
                        } else if preset["value_func"] == "wp_get_typography_font_size_value" {
                            typography::font_size(item, node, &data["settings"])
                        } else {
                            None
                        };
                        if let Some(value) = value {
                            if let Some((_, previous)) =
                                values.iter_mut().find(|(name, _)| *name == slug)
                            {
                                *previous = value;
                            } else {
                                values.push((slug, value));
                            }
                        }
                    }
                }
            }
            if values.is_empty() {
                continue;
            }
            let target = match block {
                Some(block) => feature_selector(block, path[0].as_str().unwrap(), &root),
                None => root.clone(),
            };
            let index = rules
                .iter()
                .position(|(selector, _)| *selector == target)
                .unwrap_or_else(|| {
                    rules.push((target, Vec::new()));
                    rules.len() - 1
                });
            rules[index].1.extend(
                values
                    .into_iter()
                    .map(|(slug, value)| (template.replace("$slug", &slug), value)),
            );
        }
        custom_properties(&node["custom"], "--wp--custom--", &mut rules[0].1)?;
        for (selector, declarations) in rules {
            if declarations.is_empty() {
                continue;
            }
            css.push_str(&selector);
            css.push('{');
            for (name, value) in declarations {
                css.push_str(&format!("{name}: {value};"));
            }
            css.push('}');
        }
    }
    Ok(css)
}

/// Utility classes referencing the variables above. Block rules use :where()
/// so their specificity matches global preset classes in the pinned release.
pub fn presets(data: &Value) -> Result<String, ThemeError> {
    presets_with(data, None)
}

/// get_stylesheet( array( 'presets' ), null, $options ); see variables_with.
pub(crate) fn presets_with(data: &Value, scope: Option<&str>) -> Result<String, ThemeError> {
    let c = theme_json::constants();
    let mut nodes = vec![(None, &data["settings"])];
    if let Some(blocks) = data["settings"]["blocks"].as_object() {
        nodes.extend(
            blocks
                .iter()
                .map(|(name, node)| (Some(name.as_str()), node)),
        );
    }
    let mut css = String::new();
    for (block, node) in nodes {
        // compute_preset_classes drops the bare root selector (`:root`).
        let root = Some(node_selector(block, scope)).filter(|s| s != ":root");
        for preset in c["PRESETS_METADATA"].as_array().unwrap() {
            let Some(classes) = preset["classes"].as_object() else {
                continue;
            };
            let path = preset["path"].as_array().unwrap();
            let values = path
                .iter()
                .fold(node, |value, key| &value[key.as_str().unwrap()]);
            let mut slugs = Vec::new();
            for origin in c["VALID_ORIGINS"].as_array().unwrap() {
                if let Some(items) = values[origin.as_str().unwrap()].as_array() {
                    for item in items {
                        if let Some(slug) = scalar(&item["slug"]) {
                            let slug = kebab(&slug)?;
                            if !slugs.contains(&slug) {
                                slugs.push(slug);
                            }
                        }
                    }
                }
            }
            for (class, property) in classes {
                for slug in &slugs {
                    let class = class.replace("$slug", slug);
                    let selector = root
                        .as_ref()
                        .map_or_else(|| class.clone(), |root| format!(":where({root}){class}"));
                    let variable = preset["css_vars"].as_str().unwrap().replace("$slug", slug);
                    css.push_str(&format!(
                        "{selector}{{{}: var({variable}) !important;}}",
                        property.as_str().unwrap()
                    ));
                }
            }
        }
    }
    Ok(css)
}

fn ruleset(selector: &str, declarations: &[(&str, String)]) -> String {
    if declarations.is_empty() {
        return String::new();
    }
    let declarations: String = declarations
        .iter()
        .map(|(name, value)| format!("{name}: {value};"))
        .collect();
    format!("{selector}{{{declarations}}}")
}

/// Root layout rules for the block-theme canvas. Uses the same bounded CSS
/// values as block layout rendering; unsupported values refuse explicitly.
pub fn root_layout(data: &Value) -> Result<String, ThemeError> {
    root_layout_with(data, false)
}

/// get_root_layout_rules() and the base layout styles of get_layout_styles()
/// with the `base_layout_styles` option classic themes without theme.json
/// get: no `.wp-site-blocks` alignment rules and no flow or constrained base
/// rules.
fn root_layout_with(data: &Value, base_layout_styles: bool) -> Result<String, ThemeError> {
    let settings = &data["settings"];
    let styles = &data["styles"];
    let mut css = String::new();
    let layout = &settings["layout"];
    let content = layout.get("contentSize").filter(|v| !v.is_null());
    let wide = layout.get("wideSize").filter(|v| !v.is_null());
    if let Some(content) = content.or(wide) {
        let content_raw = scalar(content).unwrap_or_default();
        let content = if is_safe_css_declaration("max-width", &content_raw)? {
            content_raw
        } else {
            "initial".into()
        };
        let wide_raw = scalar(wide.unwrap_or(&layout["contentSize"])).unwrap_or_default();
        let wide = if is_safe_css_declaration("max-width", &wide_raw)? {
            wide_raw
        } else {
            "initial".into()
        };
        css.push_str(&format!(":root {{ --wp--style--global--content-size: {content};--wp--style--global--wide-size: {wide}; }}"));
    }
    css.push_str(":where(body) { margin: 0; }");
    if settings["useRootPaddingAwareAlignments"] == true {
        css.push_str(".wp-site-blocks { padding-top: var(--wp--style--root--padding-top); padding-bottom: var(--wp--style--root--padding-bottom); }");
        css.push_str(".has-global-padding { padding-right: var(--wp--style--root--padding-right); padding-left: var(--wp--style--root--padding-left); }");
        css.push_str(".has-global-padding > .alignfull { margin-right: calc(var(--wp--style--root--padding-right) * -1); margin-left: calc(var(--wp--style--root--padding-left) * -1); }");
        css.push_str(".has-global-padding :where(:not(.alignfull.is-layout-flow) > .has-global-padding:not(.wp-block-block, .alignfull)) { padding-right: 0; padding-left: 0; }");
        css.push_str(".has-global-padding :where(:not(.alignfull.is-layout-flow) > .has-global-padding:not(.wp-block-block, .alignfull)) > .alignfull { margin-left: 0; margin-right: 0; }");
    }
    if !base_layout_styles {
        css.push_str(".wp-site-blocks > .alignleft { float: left; margin-right: 2em; }");
        css.push_str(".wp-site-blocks > .alignright { float: right; margin-left: 2em; }");
        css.push_str(".wp-site-blocks > .aligncenter { justify-content: center; margin-left: auto; margin-right: auto; }");
    }
    let gap_support = !settings["spacing"]["blockGap"].is_null();
    let gap = &styles["spacing"]["blockGap"];
    if gap_support {
        // PHP string interpolation turns an array blockGap into "Array".
        let gap = if gap.is_object() || gap.is_array() {
            "Array".to_owned()
        } else {
            scalar(gap).unwrap_or_default()
        };
        if gap.is_empty() || gap == "Array" || is_safe_css_declaration("margin-block-start", &gap)?
        {
            css.push_str(&format!(
                ":where(.wp-site-blocks) > * {{ margin-block-start: {gap}; margin-block-end: 0; }}"
            ));
            css.push_str(":where(.wp-site-blocks) > :first-child { margin-block-start: 0; }");
            css.push_str(":where(.wp-site-blocks) > :last-child { margin-block-end: 0; }");
            css.push_str(&format!(":root {{ --wp--style--block-gap: {gap}; }}"));
        }
    }
    let gap = if gap_support {
        if gap.is_object() {
            match (gap.get("top"), gap.get("left")) {
                (Some(row), Some(column)) => {
                    let row = scalar(row).unwrap_or_default();
                    let column = scalar(column).unwrap_or_default();
                    Some(if row == column {
                        row
                    } else {
                        format!("{row} {column}")
                    })
                }
                _ => None,
            }
        } else {
            scalar(gap).filter(|v| !v.is_empty())
        }
    } else {
        Some("0.5em".into())
    };
    if let Some(gap) = gap {
        for kind in ["flow", "constrained", "flex", "grid"] {
            if !gap_support && matches!(kind, "flow" | "constrained") {
                continue;
            }
            let prefix = if gap_support {
                format!(":root :where(.is-layout-{kind})")
            } else {
                format!(":where(.is-layout-{kind})")
            };
            if matches!(kind, "flow" | "constrained") {
                css.push_str(&ruleset(
                    &format!("{prefix} > :first-child"),
                    &[("margin-block-start", "0".into())],
                ));
                css.push_str(&ruleset(
                    &format!("{prefix} > :last-child"),
                    &[("margin-block-end", "0".into())],
                ));
                let mut decls = Vec::new();
                if is_safe_css_declaration("margin-block-start", &gap)? {
                    decls.push(("margin-block-start", gap.clone()));
                }
                decls.push(("margin-block-end", "0".into()));
                css.push_str(&ruleset(&format!("{prefix} > *"), &decls));
            } else if is_safe_css_declaration("gap", &gap)? {
                css.push_str(&ruleset(&prefix, &[("gap", gap.clone())]));
            }
        }
    }
    // Static base layout definitions from block-supports/layout.php.
    let base_kinds: &[&str] = if base_layout_styles {
        &[]
    } else {
        &["flow", "constrained"]
    };
    for &kind in base_kinds {
        let prefix = format!(".is-layout-{kind}");
        for (suffix, values) in [
            (
                " > .alignleft",
                vec![
                    ("float", "left".into()),
                    ("margin-inline-start", "0".into()),
                    ("margin-inline-end", "2em".into()),
                ],
            ),
            (
                " > .alignright",
                vec![
                    ("float", "right".into()),
                    ("margin-inline-start", "2em".into()),
                    ("margin-inline-end", "0".into()),
                ],
            ),
            (
                " > .aligncenter",
                vec![
                    ("margin-left", "auto !important".into()),
                    ("margin-right", "auto !important".into()),
                ],
            ),
        ] {
            css.push_str(&ruleset(&format!("{prefix}{suffix}"), &values));
        }
        if kind == "constrained" && (content.is_some() || wide.is_some()) {
            css.push_str(&ruleset(
                &format!("{prefix} > :where(:not(.alignleft):not(.alignright):not(.alignfull))"),
                &[
                    ("max-width", "var(--wp--style--global--content-size)".into()),
                    ("margin-left", "auto !important".into()),
                    ("margin-right", "auto !important".into()),
                ],
            ));
            css.push_str(&ruleset(
                &format!("{prefix} > .alignwide"),
                &[("max-width", "var(--wp--style--global--wide-size)".into())],
            ));
        } else if kind == "constrained" {
            // Size declarations disappear, but the alignment rule remains.
            css.push_str(&ruleset(
                &format!("{prefix} > :where(:not(.alignleft):not(.alignright):not(.alignfull))"),
                &[
                    ("margin-left", "auto !important".into()),
                    ("margin-right", "auto !important".into()),
                ],
            ));
        }
    }
    css.push_str(&ruleset(
        "body .is-layout-flex",
        &[("display", "flex".into())],
    ));
    css.push_str(&ruleset(
        ".is-layout-flex",
        &[
            ("flex-wrap", "wrap".into()),
            ("align-items", "center".into()),
        ],
    ));
    css.push_str(&ruleset(
        ".is-layout-flex > :is(*, div)",
        &[("margin", "0".into())],
    ));
    css.push_str(&ruleset(
        "body .is-layout-grid",
        &[("display", "grid".into())],
    ));
    css.push_str(&ruleset(
        ".is-layout-grid > :is(*, div)",
        &[("margin", "0".into())],
    ));
    Ok(css)
}

fn declarations(
    data: &Value,
    node: &Value,
    root: bool,
) -> Result<Vec<(String, String)>, ThemeError> {
    let constants = theme_json::constants();
    let padding = root && data["settings"]["useRootPaddingAwareAlignments"] == true;
    let mut declarations = Vec::new();
    for (property, path) in constants["PROPERTIES_METADATA"].as_object().unwrap() {
        let is_root = property.starts_with("--wp--style--root--");
        if is_root && !padding {
            continue;
        }
        if padding
            && matches!(
                property.as_str(),
                "padding" | "padding-top" | "padding-right" | "padding-bottom" | "padding-left"
            )
        {
            continue;
        }
        let mut value = path
            .as_array()
            .unwrap()
            .iter()
            .fold(node, |value, key| &value[key.as_str().unwrap()])
            .clone();
        if let Some(reference) = value["ref"].as_str() {
            let referenced = reference.split('.').fold(data, |value, key| &value[key]);
            if referenced.is_string() || referenced["url"].is_string() {
                value = referenced.clone();
            }
        }
        if property == "--wp--style--root--padding" && value.is_string() {
            continue;
        }
        if property == "background-image" {
            value = background_image(value, &node["background"]["gradient"])?;
        }
        let Some(mut value) = scalar(&value).filter(|v| !v.is_empty()) else {
            continue;
        };
        if property == "filter" {
            continue;
        } // A root node has no duotone selector.
        if property == "font-size" {
            value = typography::font_size(
                &serde_json::json!({"size":value}),
                &data["settings"],
                &data["settings"],
            )
            .unwrap_or(value);
        }
        if property == "aspect-ratio" {
            declarations.push(("min-height".into(), "unset".into()));
        }
        declarations.push((property.clone(), value));
    }
    Ok(declarations)
}

/// Body declarations for the canvas, including root padding custom properties.
pub fn body(data: &Value) -> Result<String, ThemeError> {
    let declarations = declarations(data, &data["styles"], true)?;
    let mut css = String::new();
    if declarations
        .iter()
        .any(|(name, _)| matches!(name.as_str(), "background" | "background-image"))
    {
        css.push_str(&ruleset(
            "html",
            &[(
                "min-height",
                "calc(100% - var(--wp-admin--admin-bar--height, 0px))".into(),
            )],
        ));
    }
    let borrowed: Vec<(&str, String)> = declarations
        .iter()
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    css.push_str(&ruleset("body", &borrowed));
    Ok(css)
}

// ---------------------------------------------------------------------------
// WP_Theme_JSON::get_block_classes for the style nodes of the merged tree.

/// WP_Theme_JSON::split_selector_list.
pub(crate) fn split_selector_list(selector: &str) -> Vec<String> {
    let trim = |s: &str| s.trim_matches([' ', '\t', '\n']).to_owned();
    if !selector.contains(',') {
        return vec![trim(selector)];
    }
    let bytes = selector.as_bytes();
    let len = bytes.len();
    let mut selectors = Vec::new();
    let (mut depth, mut at, mut was_at) = (0i64, 0usize, 0usize);
    let stops = b"/,'\"()<-\\";
    while at < len {
        let next_at = at
            + bytes[at..]
                .iter()
                .position(|c| stops.contains(c))
                .unwrap_or(len - at);
        if next_at >= len {
            break;
        }
        let cp = bytes[next_at];
        if cp == b'\\' {
            at = (next_at + 2).min(len);
            continue;
        }
        if cp == b'(' || cp == b')' {
            depth += if cp == b'(' { 1 } else { -1 };
            at = next_at + 1;
            continue;
        }
        if cp == b'\'' || cp == b'"' {
            let mut end = next_at + 1;
            while end < len {
                end += bytes[end..]
                    .iter()
                    .position(|c| *c == cp || *c == b'\\')
                    .unwrap_or(len - end);
                if end >= len {
                    break;
                }
                if bytes[end] == b'\\' {
                    end += 2;
                    continue;
                }
                end += 1;
                break;
            }
            at = end;
            continue;
        }
        if cp == b'/' && next_at + 1 < len && bytes[next_at + 1] == b'*' {
            at = selector[next_at + 1..]
                .find("*/")
                .map_or(len, |i| next_at + 1 + i + 2);
            continue;
        }
        if (cp == b'<' && selector[next_at..].starts_with("<!--"))
            || (cp == b'-' && selector[next_at..].starts_with("-->"))
        {
            at = next_at + if cp == b'<' { 4 } else { 3 };
            continue;
        }
        if cp == b',' && depth == 0 {
            selectors.push(trim(&selector[was_at..next_at]));
            at = next_at + 1;
            was_at = at;
            continue;
        }
        at = next_at + 1;
    }
    if was_at < len {
        selectors.push(trim(&selector[was_at..]));
    }
    selectors
}

fn simple_selector_list(selector: &str) -> bool {
    !selector.bytes().any(|c| b"/'\"(<\\".contains(&c))
}

fn comma_normalized(selector: &str, replacement: &str) -> String {
    // preg_replace('~[ \t\n]*,[ \t\n]*~', $replacement, trim($selector)).
    let trimmed = selector.trim_matches([' ', '\t', '\n']);
    trimmed
        .split(',')
        .map(|part| part.trim_matches([' ', '\t', '\n']))
        .collect::<Vec<_>>()
        .join(replacement)
}

/// WP_Theme_JSON::is_pseudo_element (WordPress 7.2).
pub(crate) fn is_pseudo_element(pseudo_selector: &str) -> bool {
    pseudo_selector.starts_with("::")
}

/// WP_Theme_JSON::get_pseudo_rule_selector (WordPress 7.2).
///
/// Pseudo-classes are appended inside `:root :where(...)`, while pseudo-elements
/// (e.g. `::placeholder`) are invalid inside `:where()` and are appended after it.
pub(crate) fn pseudo_rule_selector(base_selector: &str, pseudo_selector: &str) -> String {
    if is_pseudo_element(pseudo_selector) {
        format!(":root :where({base_selector}){pseudo_selector}")
    } else {
        format!(
            ":root :where({})",
            append_to_selector(base_selector, pseudo_selector)
        )
    }
}

/// WP_Theme_JSON::append_to_selector.
pub(crate) fn append_to_selector(selector: &str, to_append: &str) -> String {
    if !selector.contains(',') {
        return format!("{}{to_append}", selector.trim_matches([' ', '\t', '\n']));
    }
    if simple_selector_list(selector) {
        return format!(
            "{}{to_append}",
            comma_normalized(selector, &format!("{to_append}, "))
        );
    }
    split_selector_list(selector)
        .iter()
        .map(|s| format!("{s}{to_append}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// WP_Theme_JSON::prepend_to_selector.
pub(crate) fn prepend_to_selector(selector: &str, to_prepend: &str) -> String {
    if !selector.contains(',') {
        return format!("{to_prepend}{}", selector.trim_matches([' ', '\t', '\n']));
    }
    if simple_selector_list(selector) {
        return format!(
            "{to_prepend}{}",
            comma_normalized(selector, &format!(", {to_prepend}"))
        );
    }
    split_selector_list(selector)
        .iter()
        .map(|s| format!("{to_prepend}{s}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// WP_Theme_JSON::scope_selector.
pub(crate) fn scope_selector(scope: &str, selector: &str) -> String {
    if scope.is_empty() || selector.is_empty() {
        return selector.to_owned();
    }
    let mut scoped = Vec::new();
    for outer in split_selector_list(scope) {
        for inner in split_selector_list(selector) {
            let empty = |s: &str| s.is_empty() || s == "0";
            if !empty(&outer) && !empty(&inner) {
                scoped.push(format!("{outer} {inner}"));
            } else if empty(&outer) {
                scoped.push(inner);
            } else {
                scoped.push(outer.clone());
            }
        }
    }
    scoped.join(", ")
}

/// Block metadata WP_Theme_JSON::get_blocks_metadata derives for one block.
struct BlockMeta {
    selector: String,
    selectors: Value,
    elements: serde_json::Map<String, Value>,
}

fn block_meta(name: &str) -> BlockMeta {
    let c = theme_json::constants();
    let metadata = registry::metadata(name).unwrap_or(&Value::Null);
    let root = selector(name);
    let has_selectors = metadata["selectors"]
        .as_object()
        .is_some_and(|m| !m.is_empty());
    let selectors = if has_selectors {
        metadata["selectors"].clone()
    } else {
        let mut map = serde_json::Map::new();
        map.insert("root".into(), Value::String(root.clone()));
        for (key, feature) in c["BLOCK_SUPPORT_FEATURE_LEVEL_SELECTORS"]
            .as_object()
            .unwrap()
        {
            if let Some(relative) = metadata["supports"][key]["__experimentalSelector"].as_str() {
                map.insert(
                    feature.as_str().unwrap().into(),
                    serde_json::json!({"root": scope_selector(&root, relative)}),
                );
            }
        }
        Value::Object(map)
    };
    let mut elements = serde_json::Map::new();
    let block_selectors: Vec<&str> = root.split(',').collect();
    for (name, element) in c["ELEMENTS"].as_object().unwrap() {
        let element = element.as_str().unwrap();
        let mut parts = Vec::new();
        for selector in &block_selectors {
            if *selector == element {
                parts = vec![element.to_owned()];
                break;
            }
            parts.push(prepend_to_selector(element, &format!("{selector} ")));
        }
        elements.insert(name.clone(), Value::String(parts.join(",")));
    }
    BlockMeta {
        selector: root,
        selectors,
        elements,
    }
}

fn path_get<'a>(tree: &'a Value, path: &[String]) -> &'a Value {
    path.iter().fold(tree, |value, key| match value {
        Value::Array(items) => key
            .parse::<usize>()
            .ok()
            .and_then(|i| items.get(i))
            .unwrap_or(&Value::Null),
        _ => &value[key.as_str()],
    })
}

/// PHP empty() of a decoded JSON value.
pub(crate) fn json_empty(value: &Value) -> bool {
    php_empty(value)
}

fn php_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::String(s) => s.is_empty() || s == "0",
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
    }
}

/// The background-image branch of WP_Theme_JSON::compute_style_properties:
/// wp_style_engine_get_styles over the image and `background.gradient`,
/// which joins them as `gradient, url('...')`.
fn background_image(value: Value, gradient: &Value) -> Result<Value, ThemeError> {
    let mut input = serde_json::Map::new();
    if !php_empty(&value) {
        input.insert("backgroundImage".into(), value.clone());
    }
    if !php_empty(gradient) {
        input.insert("gradient".into(), gradient.clone());
    }
    if input.is_empty() {
        return Ok(value);
    }
    let styles = wprs_php::Value::from_json(serde_json::json!({ "background": input }));
    let parsed = crate::style_engine::parse_block_styles(&styles, false)?;
    let declaration = parsed
        .declarations
        .0
        .iter()
        .find(|(property, _)| property == b"background-image");
    Ok(match declaration {
        Some((_, value)) => Value::String(
            String::from_utf8_lossy(&crate::style_engine::php_string(value)?).into_owned(),
        ),
        None => Value::Null,
    })
}

/// WP_Theme_JSON::compute_style_properties for a non-root node.
/// Where a WP_Theme_JSON built for a block style variation instance keeps
/// wp_get_global_settings() (the merged settings), which PHP functions such
/// as wp_get_typography_font_size_value fall back to. The merged tree is
/// its own global settings, so it never carries the key.
const GLOBAL_SETTINGS_KEY: &str = "\u{0}wprs-global-settings";

fn compute_style_properties(
    styles: &Value,
    data: &Value,
) -> Result<Vec<(String, String)>, ThemeError> {
    if php_empty(styles) {
        return Ok(Vec::new());
    }
    let c = theme_json::constants();
    let mut declarations = Vec::new();
    for (property, path) in c["PROPERTIES_METADATA"].as_object().unwrap() {
        let Some(path) = path.as_array() else {
            continue;
        };
        if property.starts_with("--wp--style--root--") {
            continue;
        }
        let path: Vec<String> = path
            .iter()
            .map(|k| k.as_str().unwrap().to_owned())
            .collect();
        let mut value = path_get(styles, &path).clone();
        if let Some(reference) = value.get("ref").and_then(Value::as_str) {
            let referenced = path_get(
                data,
                &reference.split('.').map(str::to_owned).collect::<Vec<_>>(),
            );
            if !php_empty(referenced) && (referenced.is_string() || referenced["url"].is_string()) {
                value = referenced.clone();
            }
        }
        if property == "background-image" {
            value = background_image(value, &styles["background"]["gradient"])?;
        }
        // Uploaded images (with a database ID) get the block-supports size and
        // position defaults.
        if php_empty(&value) && !php_empty(&styles["background"]["backgroundImage"]["id"]) {
            if property == "background-size" {
                value = Value::String("cover".into());
            }
            if property == "background-position" {
                value = if styles["background"]["backgroundSize"] == "contain" {
                    Value::String("50% 50%".into())
                } else {
                    Value::Null
                };
            }
        }
        if value.is_array() || value.is_object() {
            continue;
        }
        let numeric = matches!(&value, Value::Number(_))
            || value.as_str().is_some_and(|s| {
                s.trim_start().parse::<f64>().is_ok() && !s.ends_with([' ', '\t', '\n'])
            });
        if php_empty(&value) && !numeric {
            continue;
        }
        let Some(mut value) = scalar(&value).or_else(|| match &value {
            Value::Bool(true) => Some("1".into()),
            _ => None,
        }) else {
            continue;
        };
        if property == "font-size" {
            // wp_get_typography_font_size_value( $size, $this settings ),
            // which falls back to wp_get_global_settings().
            let global = data.get(GLOBAL_SETTINGS_KEY).unwrap_or(&data["settings"]);
            value = typography::font_size(
                &serde_json::json!({"size": value}),
                &data["settings"],
                global,
            )
            .unwrap_or(value);
        }
        if property == "aspect-ratio" {
            declarations.push(("min-height".to_owned(), "unset".to_owned()));
        }
        let clip_value = if property == "background-clip" {
            Some(value.clone())
        } else {
            None
        };
        declarations.push((property.clone(), value));
        if let Some(clip) = clip_value {
            if clip == "text" {
                declarations.push(("-webkit-background-clip".to_owned(), "text".to_owned()));
                declarations.push((
                    "-webkit-text-fill-color".to_owned(),
                    "transparent".to_owned(),
                ));
            } else if matches!(clip.as_str(), "border-box" | "padding-box" | "content-box") {
                declarations.push((
                    "-webkit-text-fill-color".to_owned(),
                    "currentColor".to_owned(),
                ));
            }
        }
    }
    Ok(declarations)
}

type Declarations = Vec<(String, String)>;
type FeatureDeclarations = Vec<(String, Declarations)>;
/// Layout spacing rules: (selector suffix, [(property, fixed value or the gap)]).
type SpacingRules<'a> = Vec<(&'a str, Vec<(&'a str, Option<&'a str>)>)>;

/// WP_Theme_JSON::get_feature_declarations_for_node; removes the handled
/// features from `node`.
fn feature_declarations(
    selectors: &Value,
    node: &mut Value,
    data: &Value,
) -> Result<FeatureDeclarations, ThemeError> {
    let mut declarations: FeatureDeclarations = Vec::new();
    let mut add = |selector: String, new: Vec<(String, String)>| match declarations
        .iter_mut()
        .find(|(s, _)| *s == selector)
    {
        Some((_, existing)) => existing.extend(new),
        None => declarations.push((selector, new)),
    };
    let Some(features) = selectors.as_object() else {
        return Ok(declarations);
    };
    for (feature, feature_selectors) in features {
        if feature == "root" || feature == "css" || php_empty(&node[feature.as_str()]) {
            continue;
        }
        if let Some(subfeatures) = feature_selectors.as_object() {
            for (subfeature, subselector) in subfeatures {
                if subfeature == "root" || php_empty(&node[feature.as_str()][subfeature.as_str()]) {
                    continue;
                }
                let sub_node = serde_json::json!({ feature.clone(): { subfeature.clone(): node[feature.as_str()][subfeature.as_str()].clone() } });
                let new = compute_style_properties(&sub_node, data)?;
                add(subselector.as_str().unwrap_or_default().to_owned(), new);
                if let Some(map) = node[feature.as_str()].as_object_mut() {
                    map.shift_remove(subfeature);
                }
            }
        }
        let root = feature_selectors.as_str().map(str::to_owned).or_else(|| {
            feature_selectors["root"]
                .as_str()
                .filter(|s| !s.is_empty() && *s != "0")
                .map(str::to_owned)
        });
        if let Some(feature_selector) = root {
            let feature_node =
                serde_json::json!({ feature.clone(): node[feature.as_str()].clone() });
            let new = compute_style_properties(&feature_node, data)?;
            add(feature_selector, new);
            if let Some(map) = node.as_object_mut() {
                map.shift_remove(feature);
            }
        }
    }
    Ok(declarations)
}

fn owned_ruleset(selector: &str, declarations: &[(String, String)]) -> String {
    let borrowed: Vec<(&str, String)> = declarations
        .iter()
        .map(|(n, v)| (n.as_str(), v.clone()))
        .collect();
    ruleset(selector, &borrowed)
}

/// WP_Theme_JSON::process_blocks_custom_css.
pub(crate) fn blocks_custom_css(css: &str, selector: &str) -> Result<String, ThemeError> {
    let mut out = String::new();
    for part in css.split('&') {
        if part.is_empty() || part == "0" {
            continue;
        }
        if !part.contains('{') {
            out.push_str(&format!(
                ":root :where({}){{{}}}",
                selector.trim(),
                part.trim()
            ));
            continue;
        }
        let cleaned = part.replace('}', "");
        let pieces: Vec<&str> = cleaned.split('{').collect();
        if pieces.len() != 2 {
            continue;
        }
        // Pseudo elements (`::before`), with any leading combinator or
        // spaces, are lifted out of the :where() and re-appended after it.
        // PCRE `\s` without /u is ASCII space, \t, \n, \v, \f and \r.
        static PSEUDO: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"([>+~ \t\n\x0B\x0C\r]*::[a-zA-Z-]+)").unwrap()
        });
        let pseudo_part = PSEUDO
            .captures(pieces[0])
            .map_or("", |m| m.get(1).map_or("", |g| g.as_str()));
        let nested_selector = if pseudo_part.is_empty() {
            pieces[0].to_owned()
        } else {
            pieces[0].replace(pseudo_part, "")
        };
        let part_selector = if nested_selector.starts_with(' ') {
            scope_selector(selector, &nested_selector)
        } else {
            append_to_selector(selector, &nested_selector)
        };
        out.push_str(&format!(
            ":root :where({part_selector}){pseudo_part}{{{}}}",
            pieces[1].trim()
        ));
    }
    Ok(out)
}

/// WP_Theme_JSON::is_safe_css_declaration: validates `$property_name . ': ' . $property_value`
/// through `safecss_filter_attr` (default hooks/protocols) and `esc_html` (valid UTF-8 preserves
/// emptiness), returning true iff the trimmed filtered result is non-empty.
#[derive(Default)]
struct CssFilterContext {
    hooks: wprs_hooks::Hooks<Self>,
    protocols: wprs_formatting::protocols::ProtocolState,
    utf8: Option<bool>,
    tables: wprs_formatting::entities::EntityTables,
}
impl wprs_hooks::HookContext for CssFilterContext {
    fn hooks(&mut self) -> &mut wprs_hooks::Hooks<Self> {
        &mut self.hooks
    }
}
impl wprs_formatting::protocols::ProtocolContext for CssFilterContext {
    fn protocol_state(&mut self) -> &mut wprs_formatting::protocols::ProtocolState {
        &mut self.protocols
    }
}
impl wprs_formatting::utf8::Utf8Context for CssFilterContext {
    type Error = std::convert::Infallible;
    fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
        &mut self.utf8
    }
    fn blog_charset(&mut self) -> Result<wprs_php::Value, Self::Error> {
        Ok(wprs_php::Value::String(b"UTF-8".to_vec()))
    }
}
impl wprs_formatting::escaping::EscapeContext for CssFilterContext {
    fn entity_tables(&self) -> &wprs_formatting::entities::EntityTables {
        &self.tables
    }
}

pub(crate) fn is_safe_css_declaration(property: &str, value: &str) -> Result<bool, ThemeError> {
    // Reject declaration/block/HTML breakout delimiters up front: `safecss_filter_attr`
    // splits on `;` and returns any valid prefix, while callers emit the original value.
    if value
        .bytes()
        .any(|b| matches!(b, b';' | b'{' | b'}' | b'<' | b'>' | 0))
    {
        return Ok(false);
    }
    let mut ctx = CssFilterContext::default();
    let style = format!("{property}: {value}");
    let filtered = wprs_formatting::css::safecss_filter_attr(&mut ctx, style.as_bytes())
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?;
    let wprs_php::Value::String(escaped) = wprs_formatting::escaping::esc_html(&mut ctx, &filtered)
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?
    else {
        return Ok(false);
    };
    let trimmed = wprs_formatting::protocols::trim(&escaped);
    Ok(!trimmed.is_empty() && trimmed != b"0")
}

/// `esc_attr( esc_html( $value ) ) === $value` for default UTF-8 hooks.
fn esc_attr_html_unchanged(value: &str) -> Result<bool, ThemeError> {
    let mut ctx = CssFilterContext::default();
    let wprs_php::Value::String(html) =
        wprs_formatting::escaping::esc_html(&mut ctx, value.as_bytes())
            .map_err(|e| ThemeError::Unsupported(e.to_string()))?
    else {
        return Ok(false);
    };
    let wprs_php::Value::String(attr) = wprs_formatting::escaping::esc_attr(&mut ctx, &html)
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?
    else {
        return Ok(false);
    };
    Ok(attr == value.as_bytes())
}

fn path_get_opt<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    let mut current = value;
    for segment in path {
        current = current.as_object()?.get(segment)?;
    }
    Some(current)
}

fn path_set(root: &mut Value, path: &[String], value: Value) {
    if path.is_empty() {
        *root = value;
        return;
    }
    if !root.is_object() {
        *root = Value::Object(serde_json::Map::new());
    }
    let mut current = root;
    for segment in &path[..path.len() - 1] {
        let map = current.as_object_mut().unwrap();
        let entry = map
            .entry(segment.clone())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(serde_json::Map::new());
        }
        current = entry;
    }
    if let Some(map) = current.as_object_mut() {
        map.insert(path[path.len() - 1].clone(), value);
    }
}

fn set_obj_key(target: &mut Value, key: &str, value: Value) {
    if !target.is_object() {
        *target = Value::Object(serde_json::Map::new());
    }
    target
        .as_object_mut()
        .unwrap()
        .insert(key.to_owned(), value);
}

/// WP_Theme_JSON::get_block_name_from_metadata_path.
fn get_block_name_from_metadata_path(path: &[String]) -> Option<&str> {
    path.get(2).map(String::as_str)
}

/// WP_Theme_JSON::remove_indirect_properties.
fn remove_indirect_properties(input: &Value, output: &mut Value) -> Result<(), ThemeError> {
    let c = theme_json::constants();
    for (property, paths) in c["INDIRECT_PROPERTIES_METADATA"].as_object().unwrap() {
        for path in paths.as_array().unwrap() {
            let path: Vec<String> = path
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().unwrap().to_owned())
                .collect();
            if let Some(Value::String(value)) = path_get_opt(input, &path)
                && is_safe_css_declaration(property, value)?
            {
                path_set(output, &path, Value::String(value.clone()));
            }
        }
    }
    Ok(())
}

/// WP_Theme_JSON::remove_insecure_styles.
fn remove_insecure_styles(input: &Value, global_settings: &Value) -> Result<Value, ThemeError> {
    let c = theme_json::constants();
    let mut output = Value::Object(serde_json::Map::new());
    let mut data = Value::Object(serde_json::Map::new());
    if !global_settings.is_null() {
        data[GLOBAL_SETTINGS_KEY] = global_settings.clone();
    }
    let declarations = compute_style_properties(input, &data)?;
    for (name, value) in declarations {
        if is_safe_css_declaration(&name, &value)? {
            let Some(path) = c["PROPERTIES_METADATA"][&name].as_array() else {
                continue;
            };
            let path: Vec<String> = path
                .iter()
                .map(|s| s.as_str().unwrap().to_owned())
                .collect();
            if let Some(val) = path_get_opt(input, &path)
                && !val.is_array()
                && !val.is_object()
            {
                path_set(&mut output, &path, val.clone());
            }
        }
    }
    remove_indirect_properties(input, &mut output)?;
    Ok(output)
}

/// WP_Theme_JSON::remove_insecure_element_styles.
fn remove_insecure_element_styles(
    elements: &Value,
    responsive_media_queries: Option<&[(&'static str, String)]>,
    global_settings: &Value,
) -> Result<Value, ThemeError> {
    let c = theme_json::constants();
    let mut sanitized = Value::Object(serde_json::Map::new());
    for element_name in c["ELEMENTS"].as_object().unwrap().keys() {
        let Some(element_input) = elements.get(element_name).filter(|v| !php_empty(v)) else {
            continue;
        };
        let mut element_output = remove_insecure_styles(element_input, global_settings)?;
        if let Some(pseudos) = c["VALID_ELEMENT_PSEUDO_SELECTORS"][element_name].as_array() {
            for pseudo in pseudos.iter().filter_map(Value::as_str) {
                if let Some(p_in) = element_input.get(pseudo).filter(|v| !v.is_null()) {
                    set_obj_key(
                        &mut element_output,
                        pseudo,
                        remove_insecure_styles(p_in, global_settings)?,
                    );
                }
            }
        }
        if let Some(queries) = responsive_media_queries {
            for (breakpoint, _) in queries {
                if let Some(bp_in) = element_input.get(*breakpoint).filter(|v| !v.is_null()) {
                    let mut bp_out = remove_insecure_styles(bp_in, global_settings)?;
                    if let Some(pseudos) =
                        c["VALID_ELEMENT_PSEUDO_SELECTORS"][element_name].as_array()
                    {
                        for pseudo in pseudos.iter().filter_map(Value::as_str) {
                            if let Some(p_in) = bp_in.get(pseudo).filter(|v| !v.is_null()) {
                                set_obj_key(
                                    &mut bp_out,
                                    pseudo,
                                    remove_insecure_styles(p_in, global_settings)?,
                                );
                            }
                        }
                    }
                    set_obj_key(&mut element_output, breakpoint, bp_out);
                }
            }
        }
        set_obj_key(&mut sanitized, element_name, element_output);
    }
    Ok(sanitized)
}

/// WP_Theme_JSON::remove_insecure_inner_block_styles.
fn remove_insecure_inner_block_styles(
    blocks: &Value,
    responsive_media_queries: Option<&[(&'static str, String)]>,
    global_settings: &Value,
) -> Result<Value, ThemeError> {
    let c = theme_json::constants();
    let mut sanitized = Value::Object(serde_json::Map::new());
    let Some(blocks_map) = blocks.as_object() else {
        return Ok(sanitized);
    };
    for (block_type, block_input) in blocks_map {
        let mut block_output = remove_insecure_styles(block_input, global_settings)?;
        if let Some(els) = block_input.get("elements").filter(|v| !v.is_null()) {
            set_obj_key(
                &mut block_output,
                "elements",
                remove_insecure_element_styles(els, responsive_media_queries, global_settings)?,
            );
        }
        if let Some(queries) = responsive_media_queries {
            for (breakpoint, _) in queries {
                if let Some(bp_in) = block_input.get(*breakpoint).filter(|v| !v.is_null()) {
                    let mut bp_out = remove_insecure_styles(bp_in, global_settings)?;
                    if let Some(pseudos) = c["VALID_BLOCK_PSEUDO_SELECTORS"][block_type].as_array()
                    {
                        for pseudo in pseudos.iter().filter_map(Value::as_str) {
                            if let Some(p_in) = bp_in.get(pseudo).filter(|v| !v.is_null()) {
                                set_obj_key(
                                    &mut bp_out,
                                    pseudo,
                                    remove_insecure_styles(p_in, global_settings)?,
                                );
                            }
                        }
                    }
                    set_obj_key(&mut block_output, breakpoint, bp_out);
                }
            }
        }
        set_obj_key(&mut sanitized, block_type, block_output);
    }
    Ok(sanitized)
}

/// WP_Theme_JSON::preserve_valid_typed_settings.
fn preserve_valid_typed_settings(
    input: &Value,
    output: &mut Value,
    schema: &Value,
    path: &mut Vec<String>,
) {
    let Some(map) = schema.as_object() else {
        return;
    };
    for (key, schema_value) in map {
        path.push(key.clone());
        if schema_value.is_boolean() {
            if let Some(val @ Value::Bool(_)) = path_get_opt(input, path) {
                path_set(output, path, val.clone());
            }
        } else if schema_value.is_object() {
            preserve_valid_typed_settings(input, output, schema_value, path);
        }
        path.pop();
    }
}

/// WP_Theme_JSON::remove_insecure_settings.
fn remove_insecure_settings(
    input: &Value,
    is_root: bool,
    global_settings: &Value,
) -> Result<Value, ThemeError> {
    let c = theme_json::constants();
    let mut output = Value::Object(serde_json::Map::new());
    for preset_meta in c["PRESETS_METADATA"].as_array().unwrap() {
        let base_path: Vec<String> = preset_meta["path"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_owned())
            .collect();
        for origin in c["VALID_ORIGINS"].as_array().unwrap() {
            let mut path_with_origin = base_path.clone();
            path_with_origin.push(origin.as_str().unwrap().to_owned());
            let Some(presets) = path_get_opt(input, &path_with_origin) else {
                continue;
            };
            let items: Vec<&Value> = match presets {
                Value::Array(arr) => arr.iter().collect(),
                Value::Object(map) => map.values().collect(),
                _ => continue,
            };
            let mut escaped_preset = Vec::new();
            for preset in items {
                let Some(name) = preset.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let Some(slug) = preset.get("slug").and_then(Value::as_str) else {
                    continue;
                };
                if !esc_attr_html_unchanged(name)?
                    || crate::page::sanitize_html_class_plain(slug.as_bytes()) != slug.as_bytes()
                {
                    continue;
                }
                let value = if let Some(vk) = preset_meta.get("value_key").and_then(Value::as_str)
                    && let Some(raw) = preset.get(vk).filter(|v| !v.is_null())
                {
                    scalar(raw).or_else(|| match raw {
                        Value::Bool(true) => Some("1".into()),
                        Value::Bool(false) => Some(String::new()),
                        _ => None,
                    })
                } else if preset_meta.get("value_func").and_then(Value::as_str)
                    == Some("wp_get_typography_font_size_value")
                {
                    typography::font_size(preset, &Value::Null, global_settings)
                } else {
                    None
                };
                let val_str = value.as_deref().unwrap_or("");
                let mut valid = true;
                for property in preset_meta["properties"].as_array().unwrap() {
                    if !is_safe_css_declaration(property.as_str().unwrap(), val_str)? {
                        valid = false;
                        break;
                    }
                }
                if valid {
                    escaped_preset.push(preset.clone());
                }
            }
            if !escaped_preset.is_empty() {
                path_set(&mut output, &path_with_origin, Value::Array(escaped_preset));
            }
        }
    }
    remove_indirect_properties(input, &mut output)?;
    preserve_valid_typed_settings(input, &mut output, &c["VALID_SETTINGS"], &mut Vec::new());
    if is_root
        && input
            .as_object()
            .is_some_and(|m| m.contains_key("viewport"))
    {
        set_obj_key(
            &mut output,
            "viewport",
            theme_json::sanitize_viewport_settings(&input["viewport"]),
        );
    }
    Ok(output)
}

/// WP_Theme_JSON::remove_insecure_properties( $theme_json, $origin = 'theme' ).
pub fn remove_insecure_properties(
    theme_json_input: Value,
    origin: &str,
    partials: &[Value],
    global_settings: &Value,
    can_edit_css: bool,
) -> Result<Value, ThemeError> {
    let c = theme_json::constants();
    let origin = if c["VALID_ORIGINS"]
        .as_array()
        .unwrap()
        .iter()
        .any(|o| o == origin)
    {
        origin
    } else {
        "theme"
    };
    let mut theme_json = theme_json::migrate(theme_json_input, origin)?;
    theme_json::sanitize(&mut theme_json, c, partials);

    let responsive_media_queries =
        theme_json::viewport_media_queries(&theme_json["settings"]["viewport"], false);

    let mut style_nodes = Vec::new();
    if theme_json.get("styles").is_some_and(|v| !v.is_null()) {
        style_nodes.push(StyleNode {
            path: vec!["styles".into()],
            selector: c["ROOT_BLOCK_SELECTOR"].as_str().unwrap().to_owned(),
            name: None,
            selectors: Value::Null,
            media_query: None,
            variations: Vec::new(),
            css: c["ROOT_BLOCK_SELECTOR"].as_str().unwrap().to_owned(),
            duotone: None,
        });
        style_nodes.extend(style_nodes_with(&theme_json, true)?);
    }

    let mut sanitized = Value::Object(serde_json::Map::new());
    for metadata in &style_nodes {
        let input = path_get(&theme_json, &metadata.path);
        if php_empty(input) {
            continue;
        }
        let block_name = if metadata.path.iter().any(|p| p == "blocks") {
            get_block_name_from_metadata_path(&metadata.path)
        } else {
            None
        };

        let mut output = if input.get("css").is_some_and(|v| !v.is_null()) && can_edit_css {
            input.clone()
        } else {
            remove_insecure_styles(input, global_settings)?
        };

        if let Some(current_element) = metadata.path.last().map(String::as_str)
            && let Some(pseudos) = c["VALID_ELEMENT_PSEUDO_SELECTORS"][current_element].as_array()
        {
            for pseudo in pseudos.iter().filter_map(Value::as_str) {
                if let Some(p_in) = input.get(pseudo).filter(|v| !v.is_null()) {
                    set_obj_key(
                        &mut output,
                        pseudo,
                        remove_insecure_styles(p_in, global_settings)?,
                    );
                }
            }
        }

        for (breakpoint, _) in &responsive_media_queries {
            if let Some(bp_in) = input.get(*breakpoint).filter(|v| !v.is_null()) {
                let mut bp_out = remove_insecure_styles(bp_in, global_settings)?;
                if let Some(els) = bp_in.get("elements").filter(|v| !v.is_null()) {
                    set_obj_key(
                        &mut bp_out,
                        "elements",
                        remove_insecure_element_styles(
                            els,
                            Some(&responsive_media_queries),
                            global_settings,
                        )?,
                    );
                }
                if let Some(blks) = bp_in.get("blocks").filter(|v| !v.is_null()) {
                    set_obj_key(
                        &mut bp_out,
                        "blocks",
                        remove_insecure_inner_block_styles(
                            blks,
                            Some(&responsive_media_queries),
                            global_settings,
                        )?,
                    );
                }
                if let Some(bn) = block_name
                    && let Some(pseudos) = c["VALID_BLOCK_PSEUDO_SELECTORS"][bn].as_array()
                {
                    for pseudo in pseudos.iter().filter_map(Value::as_str) {
                        if let Some(p_in) = bp_in.get(pseudo).filter(|v| !v.is_null()) {
                            set_obj_key(
                                &mut bp_out,
                                pseudo,
                                remove_insecure_styles(p_in, global_settings)?,
                            );
                        }
                    }
                }
                if let Some(css) = bp_in.get("css").filter(|v| !v.is_null())
                    && can_edit_css
                {
                    set_obj_key(&mut bp_out, "css", css.clone());
                }
                set_obj_key(&mut output, breakpoint, bp_out);
            }
        }

        if !php_empty(&output) {
            path_set(&mut sanitized, &metadata.path, output);
        }

        for variation in &metadata.variations {
            let var_in = path_get(&theme_json, &variation.path);
            if php_empty(var_in) {
                continue;
            }
            let mut var_out = remove_insecure_styles(var_in, global_settings)?;
            if let Some(blks) = var_in.get("blocks").filter(|v| !v.is_null()) {
                set_obj_key(
                    &mut var_out,
                    "blocks",
                    remove_insecure_inner_block_styles(
                        blks,
                        Some(&responsive_media_queries),
                        global_settings,
                    )?,
                );
            }
            if let Some(els) = var_in.get("elements").filter(|v| !v.is_null()) {
                set_obj_key(
                    &mut var_out,
                    "elements",
                    remove_insecure_element_styles(
                        els,
                        Some(&responsive_media_queries),
                        global_settings,
                    )?,
                );
            }
            for (breakpoint, _) in &responsive_media_queries {
                if let Some(bp_in) = var_in.get(*breakpoint).filter(|v| !v.is_null()) {
                    let mut bp_out = remove_insecure_styles(bp_in, global_settings)?;
                    if let Some(els) = bp_in.get("elements").filter(|v| !v.is_null()) {
                        set_obj_key(
                            &mut bp_out,
                            "elements",
                            remove_insecure_element_styles(
                                els,
                                Some(&responsive_media_queries),
                                global_settings,
                            )?,
                        );
                    }
                    if let Some(blks) = bp_in.get("blocks").filter(|v| !v.is_null()) {
                        set_obj_key(
                            &mut bp_out,
                            "blocks",
                            remove_insecure_inner_block_styles(
                                blks,
                                Some(&responsive_media_queries),
                                global_settings,
                            )?,
                        );
                    }
                    if let Some(bn) = block_name
                        && let Some(pseudos) = c["VALID_BLOCK_PSEUDO_SELECTORS"][bn].as_array()
                    {
                        for pseudo in pseudos.iter().filter_map(Value::as_str) {
                            if let Some(p_in) = bp_in.get(pseudo).filter(|v| !v.is_null()) {
                                set_obj_key(
                                    &mut bp_out,
                                    pseudo,
                                    remove_insecure_styles(p_in, global_settings)?,
                                );
                            }
                        }
                    }
                    if let Some(css) = bp_in.get("css").filter(|v| !v.is_null())
                        && can_edit_css
                    {
                        set_obj_key(&mut bp_out, "css", css.clone());
                    }
                    set_obj_key(&mut var_out, breakpoint, bp_out);
                }
            }
            if !php_empty(&var_out) {
                path_set(&mut sanitized, &variation.path, var_out);
            }
        }
    }

    for path in theme_json::setting_nodes(&theme_json) {
        let input = path_get(&theme_json, &path);
        if php_empty(input) {
            continue;
        }
        let is_root = path.len() == 1 && path[0] == "settings";
        let output = remove_insecure_settings(input, is_root, global_settings)?;
        if !php_empty(&output) {
            path_set(&mut sanitized, &path, output);
        }
    }

    if let Some(map) = theme_json.as_object_mut() {
        if php_empty(&sanitized["styles"]) {
            map.shift_remove("styles");
        } else {
            map.insert("styles".into(), sanitized["styles"].clone());
        }
        if php_empty(&sanitized["settings"]) {
            map.shift_remove("settings");
        } else {
            map.insert("settings".into(), sanitized["settings"].clone());
        }
    }

    Ok(theme_json)
}

/// WP_Theme_JSON::get_layout_styles for a non-root block node.
fn block_layout_styles(
    name: &str,
    selector: &str,
    node: &Value,
    data: &Value,
) -> Result<String, ThemeError> {
    let metadata = registry::metadata(name).unwrap_or(&Value::Null);
    let supports = &metadata["supports"];
    let has_layout = |key: &str| !matches!(&supports[key], Value::Null | Value::Bool(false));
    if !has_layout("layout") && !has_layout("__experimentalLayout") {
        return Ok(String::new());
    }
    let gap_support = !data["settings"]["spacing"]["blockGap"].is_null();
    let mut gap = if gap_support {
        node["spacing"]["blockGap"].clone()
    } else {
        supports["spacing"]["blockGap"]["__experimentalDefault"].clone()
    };
    if gap.is_object() || gap.is_array() {
        gap = match (gap.get("top"), gap.get("left")) {
            (Some(row), Some(column)) => {
                let (row, column) = (
                    scalar(row).unwrap_or_default(),
                    scalar(column).unwrap_or_default(),
                );
                Value::String(if row == column {
                    row
                } else {
                    format!("{row} {column}")
                })
            }
            _ => Value::Null,
        };
    }
    let Some(gap) = scalar(&gap)
        .filter(|g| !g.is_empty())
        .or_else(|| matches!(gap, Value::Bool(true)).then(|| "1".into()))
    else {
        return Ok(String::new());
    };
    let mut css = String::new();
    let definitions: [(&str, &str, SpacingRules); 4] = [
        (
            "default",
            "is-layout-flow",
            vec![
                (" > :first-child", vec![("margin-block-start", Some("0"))]),
                (" > :last-child", vec![("margin-block-end", Some("0"))]),
                (
                    " > *",
                    vec![
                        ("margin-block-start", None),
                        ("margin-block-end", Some("0")),
                    ],
                ),
            ],
        ),
        (
            "constrained",
            "is-layout-constrained",
            vec![
                (" > :first-child", vec![("margin-block-start", Some("0"))]),
                (" > :last-child", vec![("margin-block-end", Some("0"))]),
                (
                    " > *",
                    vec![
                        ("margin-block-start", None),
                        ("margin-block-end", Some("0")),
                    ],
                ),
            ],
        ),
        ("flex", "is-layout-flex", vec![("", vec![("gap", None)])]),
        ("grid", "is-layout-grid", vec![("", vec![("gap", None)])]),
    ];
    for (key, class, rules) in definitions {
        if !gap_support && key != "flex" && key != "grid" {
            continue;
        }
        for (suffix, properties) in rules {
            let mut declarations: Vec<(&str, String)> = Vec::new();
            for (property, value) in properties {
                let val = value.map_or_else(|| gap.clone(), str::to_owned);
                if is_safe_css_declaration(property, &val)? {
                    declarations.push((property, val));
                }
            }
            let layout_selector = if gap_support {
                format!(":root :where({selector}-{class}){suffix}")
            } else {
                format!(":where({selector}.{class}{suffix})")
            };
            css.push_str(&ruleset(&layout_selector, &declarations));
        }
    }
    Ok(css)
}

/// Style nodes in WP_Theme_JSON::get_style_nodes order, excluding the root.
struct StyleNode {
    path: Vec<String>,
    selector: String,
    name: Option<String>,
    selectors: Value,
    media_query: Option<String>,
    /// Block style variation nodes (include_block_style_variations).
    variations: Vec<VariationNode>,
    /// The unscoped block selector (`css` in the PHP node metadata).
    css: String,
    /// The block's duotone selector (`duotone` in the PHP node metadata):
    /// set on block, pseudo and custom-state nodes, not on responsive ones.
    duotone: Option<String>,
}

/// A get_block_nodes `variations` entry.
#[derive(Clone)]
struct VariationNode {
    name: String,
    path: Vec<String>,
    selector: String,
}

fn style_nodes(data: &Value) -> Result<Vec<StyleNode>, ThemeError> {
    style_nodes_with(data, false)
}

/// get_style_nodes; `include_variations` mirrors
/// `options['include_block_style_variations']`.
fn style_nodes_with(data: &Value, include_variations: bool) -> Result<Vec<StyleNode>, ThemeError> {
    let c = theme_json::constants();
    let mut nodes = Vec::new();
    let styles = &data["styles"];
    let element_pseudo = &c["VALID_ELEMENT_PSEUDO_SELECTORS"];
    let queries = theme_json::viewport_media_queries(&data["settings"]["viewport"], false);
    let node = |path: Vec<&str>, selector: String| StyleNode {
        path: path.into_iter().map(str::to_owned).collect(),
        css: selector.clone(),
        selector,
        name: None,
        selectors: Value::Null,
        media_query: None,
        variations: Vec::new(),
        duotone: None,
    };
    if styles["elements"].is_object() {
        for (element, selector) in c["ELEMENTS"].as_object().unwrap() {
            if styles["elements"].get(element).is_none() {
                continue;
            }
            let selector = selector.as_str().unwrap();
            nodes.push(node(
                vec!["styles", "elements", element],
                selector.to_owned(),
            ));
            for pseudo in element_pseudo[element.as_str()]
                .as_array()
                .into_iter()
                .flatten()
            {
                let pseudo = pseudo.as_str().unwrap();
                if styles["elements"][element.as_str()].get(pseudo).is_some() {
                    nodes.push(node(
                        vec!["styles", "elements", element],
                        append_to_selector(selector, pseudo),
                    ));
                }
            }
        }
    }
    let Some(blocks) = styles["blocks"].as_object() else {
        return Ok(nodes);
    };
    for (name, block) in blocks {
        let pseudos: Vec<&str> = c["VALID_BLOCK_PSEUDO_SELECTORS"][name.as_str()]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let custom_states: Vec<&str> = c["VALID_BLOCK_CUSTOM_STATES"][name.as_str()]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let meta = block_meta(name);
        let duotone = duotone_selector(name, &meta.selector)
            .as_str()
            .map(str::to_owned);
        let mut variations = Vec::new();
        if include_variations && let Some(names) = block["variations"].as_object() {
            for variation in names.keys() {
                variations.push(VariationNode {
                    name: variation.clone(),
                    path: [
                        "styles",
                        "blocks",
                        name.as_str(),
                        "variations",
                        variation.as_str(),
                    ]
                    .map(str::to_owned)
                    .to_vec(),
                    selector: block_style_variation_selector(variation, &meta.selector),
                });
            }
        }
        nodes.push(StyleNode {
            path: vec!["styles".into(), "blocks".into(), name.clone()],
            selector: meta.selector.clone(),
            name: Some(name.clone()),
            selectors: meta.selectors.clone(),
            media_query: None,
            variations: variations.clone(),
            css: meta.selector.clone(),
            duotone: duotone.clone(),
        });
        // Responsive block nodes: one per breakpoint that has styles, right
        // after the base node (.block{} then @media{.block{}}).
        for (breakpoint, query) in &queries {
            if block.get(*breakpoint).is_none() {
                continue;
            }
            nodes.push(StyleNode {
                path: vec![
                    "styles".into(),
                    "blocks".into(),
                    name.clone(),
                    (*breakpoint).into(),
                ],
                selector: meta.selector.clone(),
                name: Some(name.clone()),
                selectors: meta.selectors.clone(),
                media_query: Some(query.clone()),
                variations: variations.clone(),
                css: meta.selector.clone(),
                duotone: None,
            });
        }
        // Pseudo selector nodes (.block:hover{} then @media{.block:hover{}}),
        // with the pseudo appended to every feature selector.
        for pseudo in &pseudos {
            let has_pseudo = block.get(*pseudo).is_some();
            let has_responsive = queries
                .iter()
                .any(|(breakpoint, _)| block[*breakpoint].get(*pseudo).is_some());
            if !has_pseudo && !has_responsive {
                continue;
            }
            let selectors = pseudo_feature_selectors(&meta.selectors, pseudo);
            let selector = append_to_selector(&meta.selector, pseudo);
            let pseudo_node = |path: Vec<String>, media_query: Option<String>| StyleNode {
                path,
                selector: selector.clone(),
                name: Some(name.clone()),
                selectors: selectors.clone(),
                // Only the default pseudo node carries the duotone selector.
                duotone: media_query.is_none().then(|| duotone.clone()).flatten(),
                media_query,
                variations: variations.clone(),
                css: selector.clone(),
            };
            let block_path = |rest: &[&str]| {
                ["styles", "blocks", name.as_str()]
                    .iter()
                    .chain(rest)
                    .map(|p| (*p).to_owned())
                    .collect::<Vec<_>>()
            };
            if has_pseudo {
                nodes.push(pseudo_node(block_path(&[pseudo]), None));
            }
            for (breakpoint, query) in &queries {
                if block[*breakpoint].get(*pseudo).is_some() {
                    nodes.push(pseudo_node(
                        block_path(&[breakpoint, pseudo]),
                        Some(query.clone()),
                    ));
                }
            }
        }
        // Custom states (navigation-link -current) map to the block.json
        // `selectors.states` class selector, then their own pseudo states.
        for state in &custom_states {
            let Some(state_selector) = block
                .get(*state)
                .and(meta.selectors["states"][*state].as_str())
            else {
                continue;
            };
            let state_node = |path: Vec<&str>, selector: String| StyleNode {
                path: path.into_iter().map(str::to_owned).collect(),
                css: selector.clone(),
                selector,
                name: Some(name.clone()),
                selectors: meta.selectors.clone(),
                media_query: None,
                variations: variations.clone(),
                duotone: duotone.clone(),
            };
            nodes.push(state_node(
                vec!["styles", "blocks", name, state],
                state_selector.to_owned(),
            ));
            for pseudo in &pseudos {
                if block[*state].get(*pseudo).is_some() {
                    nodes.push(state_node(
                        vec!["styles", "blocks", name, state, pseudo],
                        append_to_selector(state_selector, pseudo),
                    ));
                }
            }
        }
        // Elements styled outside any breakpoint, inside one, or both.
        let mut element_names: Vec<&String> = Vec::new();
        for elements in std::iter::once(&block["elements"])
            .chain(queries.iter().map(|(b, _)| &block[*b]["elements"]))
            .filter_map(Value::as_object)
        {
            for element in elements.keys() {
                if !element_names.contains(&element) {
                    element_names.push(element);
                }
            }
        }
        for element in element_names {
            let Some(element_selector) = meta.elements.get(element).and_then(Value::as_str) else {
                continue;
            };
            let responsive = |path: Vec<&str>, selector: String, query: &str| StyleNode {
                media_query: Some(query.to_owned()),
                ..node(path, selector)
            };
            if block["elements"].get(element).is_some() {
                nodes.push(node(
                    vec!["styles", "blocks", name, "elements", element],
                    element_selector.to_owned(),
                ));
            }
            for (breakpoint, query) in &queries {
                if block[*breakpoint]["elements"].get(element).is_some() {
                    nodes.push(responsive(
                        vec!["styles", "blocks", name, breakpoint, "elements", element],
                        element_selector.to_owned(),
                        query,
                    ));
                }
            }
            for pseudo in element_pseudo[element.as_str()]
                .as_array()
                .into_iter()
                .flatten()
            {
                let pseudo = pseudo.as_str().unwrap();
                if block["elements"][element.as_str()].get(pseudo).is_some() {
                    nodes.push(node(
                        vec!["styles", "blocks", name, "elements", element],
                        append_to_selector(element_selector, pseudo),
                    ));
                }
                for (breakpoint, query) in &queries {
                    if block[*breakpoint]["elements"][element.as_str()]
                        .get(pseudo)
                        .is_some()
                    {
                        nodes.push(responsive(
                            vec!["styles", "blocks", name, breakpoint, "elements", element],
                            append_to_selector(element_selector, pseudo),
                            query,
                        ));
                    }
                }
            }
        }
    }
    Ok(nodes)
}

/// get_block_nodes: a block's feature selectors with a pseudo selector
/// appended to each (sub)feature selector.
fn pseudo_feature_selectors(selectors: &Value, pseudo: &str) -> Value {
    let Some(features) = selectors.as_object() else {
        return Value::Array(Vec::new());
    };
    let append = |v: &Value| match v {
        Value::String(s) => Value::String(append_to_selector(s, pseudo)),
        other => other.clone(),
    };
    let mut out = serde_json::Map::new();
    for (feature, selector) in features {
        let value = match selector {
            Value::Object(subs) => Value::Object(
                subs.iter()
                    .map(|(sub, s)| (sub.clone(), append(s)))
                    .collect(),
            ),
            other => append(other),
        };
        out.insert(feature.clone(), value);
    }
    if out.is_empty() {
        Value::Array(Vec::new())
    } else {
        Value::Object(out)
    }
}

/// WP_Theme_JSON::get_styles_for_block for a non-root node.
fn styles_for_node(meta: &StyleNode, data: &Value) -> Result<String, ThemeError> {
    let c = theme_json::constants();
    let mut node = path_get(data, &meta.path).clone();
    let selector = meta.selector.as_str();
    let mut features = feature_declarations(&meta.selectors, &mut node, data)?;
    update_paragraph_text_indent_selector(&mut features, data, meta.name.as_deref());
    update_button_width_declarations(&mut features, data)?;
    let is_element = meta.path.iter().any(|p| p == "elements");
    let current_element = is_element.then(|| meta.path.last().cloned()).flatten();
    let allowed: Vec<String> = current_element
        .as_ref()
        .and_then(|e| c["VALID_ELEMENT_PSEUDO_SELECTORS"][e.as_str()].as_array())
        .map(|a| a.iter().map(|v| v.as_str().unwrap().to_owned()).collect())
        .unwrap_or_default();
    let pseudo = allowed.iter().find(|p| {
        let mut from = 0;
        while let Some(i) = selector[from..].find(p.as_str()) {
            let end = from + i + p.len();
            if !selector[end..].starts_with('-') {
                return true;
            }
            from = from + i + 1;
        }
        false
    });
    let mut declarations = match pseudo {
        Some(pseudo) if node.get(pseudo.as_str()).is_some() => {
            compute_style_properties(&node[pseudo.as_str()], data)?
        }
        _ => compute_style_properties(&node, data)?,
    };
    // 'filter' declarations use the duotone selector; an 'unset' filter
    // (the site editor clearing a theme filter) renders nothing.
    let mut declarations_duotone = Vec::new();
    declarations.retain(|(name, value)| {
        if name != "filter" {
            return true;
        }
        if value != "unset" {
            declarations_duotone.push((name.clone(), value.clone()));
        }
        false
    });
    if selector == ".wp-block-separator" {
        let background = declarations
            .iter()
            .find(|(n, _)| n == "background-color")
            .map(|(_, v)| v.clone());
        let border = declarations.iter().any(|(n, _)| n == "border-color");
        let color = declarations.iter().any(|(n, _)| n == "color");
        if let Some(background) = background.filter(|b| !b.is_empty())
            && !border
            && !color
        {
            declarations.push(("color".into(), background));
        }
    }
    let element_only = current_element.as_ref().is_some_and(|e| {
        c["ELEMENTS"][e.as_str()].as_str() == Some(selector)
            && c["__EXPERIMENTAL_ELEMENT_CLASS_NAMES"]
                .get(e.as_str())
                .is_none()
    });
    let general = if let Some(pseudo_sel) = pseudo.filter(|p| is_pseudo_element(p)) {
        // Pseudo-elements are invalid inside `:where()`, so strip the pseudo-element
        // from each part and append it after `:root :where(...)`.
        pseudo_rule_selector(&selector.replace(pseudo_sel.as_str(), ""), pseudo_sel)
    } else if element_only {
        selector.to_owned()
    } else {
        format!(":root :where({selector})")
    };
    let mut rules = owned_ruleset(&general, &declarations);
    if let Some(duotone) = &meta.duotone
        && !declarations_duotone.is_empty()
    {
        rules.push_str(&owned_ruleset(duotone, &declarations_duotone));
    }
    if let Some(name) = &meta.name {
        rules.push_str(&block_layout_styles(name, selector, &node, data)?);
    }
    for (feature_selector, feature) in &features {
        rules.push_str(&owned_ruleset(
            &format!(":root :where({feature_selector})"),
            feature,
        ));
    }
    if meta.media_query.is_none() {
        rules.push_str(&variation_rules(meta, data)?);
    }
    if let Some(css) = node["css"].as_str() {
        let css_selector = meta.selectors["css"]
            .as_str()
            .or(meta.selectors["css"]["root"].as_str())
            .unwrap_or(selector);
        rules.push_str(&blocks_custom_css(css, css_selector)?);
    }
    if let Some(query) = &meta.media_query
        && !rules.is_empty()
    {
        rules = format!("{query}{{{rules}}}");
    }
    Ok(rules)
}

/// The styles portion of WP_Theme_JSON::get_stylesheet: root layout rules
/// followed by every style node's rules.
pub fn styles(data: &Value) -> Result<String, ThemeError> {
    if data.get("styles").is_none() {
        return Ok(String::new());
    }
    let mut css = root_layout(data)?;
    css.push_str(&body(data)?);
    for node in style_nodes(data)? {
        css.push_str(&styles_for_node(&node, data)?);
    }
    Ok(css)
}

/// wp_get_global_stylesheet() with wp_filter_out_block_nodes active (as
/// wp_enqueue_global_styles runs it), followed by the `custom-css` type.
pub fn global_base(data: &Value) -> Result<String, ThemeError> {
    let mut css = variables(data)?;
    if data.get("styles").is_some() {
        css.push_str(&root_layout(data)?);
        css.push_str(&body(data)?);
        for node in style_nodes(data)? {
            if node.path.iter().any(|p| p == "blocks") {
                continue;
            }
            css.push_str(&styles_for_node(&node, data)?);
        }
    }
    css.push_str(&presets(data)?);
    if let Some(custom) = data["styles"]["css"].as_str() {
        css.push_str(custom);
    }
    Ok(css)
}

/// wp_get_global_stylesheet() for a classic theme without theme.json, with
/// wp_filter_out_block_nodes active: variables, then the styles (with the
/// `base_layout_styles` option) and presets of the default, theme and custom
/// origins.
pub fn classic_global(data: &Value) -> Result<String, ThemeError> {
    let mut css = variables(data)?;
    if data.get("styles").is_some() {
        css.push_str(&root_layout_with(data, true)?);
        css.push_str(&body(data)?);
        for node in style_nodes(data)? {
            if node.path.iter().any(|p| p == "blocks") {
                continue;
            }
            css.push_str(&styles_for_node(&node, data)?);
        }
    }
    css.push_str(&presets(data)?);
    Ok(css)
}

/// WP_Theme_JSON::get_styles_block_nodes with each node's block name
/// (wp_get_block_name_from_theme_json_path) and get_styles_for_block CSS.
pub fn block_node_styles(data: &Value) -> Result<Vec<(String, String)>, ThemeError> {
    let mut out = Vec::new();
    for node in style_nodes(data)? {
        if node.path.len() < 3 || node.path[1] != "blocks" {
            continue;
        }
        let name = node.path[2].clone();
        out.push((name, styles_for_node(&node, data)?));
    }
    Ok(out)
}

/// WP_Theme_JSON::get_block_style_variation_selector.
fn block_style_variation_selector(variation: &str, block_selector: &str) -> String {
    let class = format!(".is-style-{variation}");
    if block_selector.is_empty() {
        return class;
    }
    split_selector_list(block_selector)
        .into_iter()
        .map(|part| {
            // preg_replace_callback('/[^\s:]+/', ..., $part, 1)
            match part.find(|c: char| !c.is_whitespace() && c != ':') {
                Some(start) => {
                    let end = part[start..]
                        .find(|c: char| c.is_whitespace() || c == ':')
                        .map_or(part.len(), |i| start + i);
                    format!(
                        "{}{}{}{}",
                        &part[..start],
                        &part[start..end],
                        class,
                        &part[end..]
                    )
                }
                None => part,
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// WP_Theme_JSON::get_block_style_variation_feature_selector.
fn variation_feature_selector(variation: &VariationNode, feature_selector: &str) -> String {
    let prefix = format!(".is-style-{} ", variation.name);
    let parts: Vec<String> = split_selector_list(feature_selector)
        .into_iter()
        .map(|part| {
            part.strip_prefix(&prefix)
                .map_or(part.clone(), str::to_owned)
        })
        .collect();
    block_style_variation_selector(&variation.name, &parts.join(", "))
}

/// Feature declarations for a variation (or one of its states), after the
/// paragraph text-indent and button width updates of get_styles_for_block.
fn variation_features(
    meta: &StyleNode,
    node: &mut Value,
    data: &Value,
) -> Result<FeatureDeclarations, ThemeError> {
    let mut features = feature_declarations(&meta.selectors, node, data)?;
    update_paragraph_text_indent_selector(&mut features, data, meta.name.as_deref());
    update_button_width_declarations(&mut features, data)?;
    Ok(features)
}

/// WP_Theme_JSON::update_paragraph_text_indent_selector: with textIndent
/// "all", the subsequent-paragraph selector becomes `.wp-block-paragraph`
/// (unset and re-set, so it moves to the end unless that key exists).
fn update_paragraph_text_indent_selector(
    features: &mut FeatureDeclarations,
    data: &Value,
    block_name: Option<&str>,
) {
    if block_name != Some("core/paragraph") {
        return;
    }
    let settings = &data["settings"];
    let block_indent = &settings["blocks"]["core/paragraph"]["typography"]["textIndent"];
    let indent = if block_indent.is_null() {
        &settings["typography"]["textIndent"]
    } else {
        block_indent
    };
    if indent.as_str() != Some("all") {
        return;
    }
    let old_selector = ".wp-block-paragraph + .wp-block-paragraph";
    let new_selector = ".wp-block-paragraph";
    let Some(at) = features.iter().position(|(s, _)| s == old_selector) else {
        return;
    };
    let (_, declarations) = features.remove(at);
    if let Some(slot) = features.iter_mut().find(|(s, _)| s == new_selector) {
        slot.1 = declarations;
    } else {
        features.push((new_selector.into(), declarations));
    }
}

/// WP_Theme_JSON::update_button_width_declarations: a percentage width on
/// `.wp-block-button` (direct, or a percentage dimension preset) becomes the
/// block-gap aware calc() of the button block stylesheet.
fn update_button_width_declarations(
    features: &mut FeatureDeclarations,
    data: &Value,
) -> Result<(), ThemeError> {
    let Some((_, declarations)) = features.iter_mut().find(|(s, _)| s == ".wp-block-button") else {
        return Ok(());
    };
    let settings = &data["settings"];
    for (name, value) in declarations.iter_mut() {
        if name != "width" {
            continue;
        }
        let mut percentage = None;
        if value.ends_with('%') {
            percentage = Some(crate::layout::php_floatval(Some(&Value::String(
                value.clone(),
            )))?);
        }
        let prefix = "var(--wp--preset--dimension--";
        if percentage.is_none() && value.starts_with(prefix) {
            // substr( $value, strlen( $prefix ), -1 ).
            let rest = &value[prefix.len()..];
            let slug = rest
                .char_indices()
                .last()
                .map_or("", |(i, _)| &rest[..i])
                .to_owned();
            // Block-level origins first, then top-level origins not already
            // present (PHP array union).
            let mut origins: Vec<(String, &Value)> = Vec::new();
            for sizes in [
                &settings["blocks"]["core/button"]["dimensions"]["dimensionSizes"],
                &settings["dimensions"]["dimensionSizes"],
            ] {
                let entries: Vec<(String, &Value)> = match sizes {
                    Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v)).collect(),
                    Value::Array(list) => list
                        .iter()
                        .enumerate()
                        .map(|(i, v)| (i.to_string(), v))
                        .collect(),
                    _ => Vec::new(),
                };
                for (key, sizes) in entries {
                    if !origins.iter().any(|(k, _)| *k == key) {
                        origins.push((key, sizes));
                    }
                }
            }
            'origins: for (_, origin_sizes) in origins {
                let presets: Vec<&Value> = match origin_sizes {
                    Value::Object(map) => map.values().collect(),
                    Value::Array(list) => list.iter().collect(),
                    _ => continue,
                };
                for preset in presets {
                    if preset["slug"].as_str() == Some(slug.as_str()) && !preset["size"].is_null() {
                        if let Some(size) = preset["size"].as_str().filter(|s| s.ends_with('%')) {
                            percentage = Some(crate::layout::php_floatval(Some(&Value::String(
                                size.to_owned(),
                            )))?);
                        }
                        break 'origins;
                    }
                }
            }
        }
        let Some(percentage) = percentage else {
            continue;
        };
        let number = wprs_php::storage::php_float_string(percentage);
        *value = format!(
            "calc({number} * 1% - (var(--wp--style--block-gap, 0.5em) * (1 - {number} / 100)))"
        );
    }
    Ok(())
}

/// WP_Theme_JSON::process_pseudo_selectors for a block style variation node.
fn variation_pseudo_declarations(
    meta: &StyleNode,
    node: &Value,
    variation: &VariationNode,
    data: &Value,
) -> Result<FeatureDeclarations, ThemeError> {
    let mut out: FeatureDeclarations = Vec::new();
    let Some(pseudos) = meta
        .name
        .as_deref()
        .and_then(|name| theme_json::constants()["VALID_BLOCK_PSEUDO_SELECTORS"][name].as_array())
    else {
        return Ok(out);
    };
    // compute_style_properties( $pseudo_node, $settings, null, null ): refs
    // stay unresolved, settings still apply.
    let unresolved = serde_json::json!({ "settings": data["settings"].clone() });
    let mut add = |selector: String, declarations: Declarations| {
        if declarations.is_empty() {
            return;
        }
        match out.iter_mut().find(|(s, _)| *s == selector) {
            Some(slot) => slot.1.extend(declarations),
            None => out.push((selector, declarations)),
        }
    };
    for pseudo in pseudos.iter().filter_map(Value::as_str) {
        let Some(pseudo_node) = node.get(pseudo).filter(|v| !v.is_null()) else {
            continue;
        };
        let mut pseudo_node = pseudo_node.clone();
        for (feature_selector, declarations) in variation_features(meta, &mut pseudo_node, data)? {
            add(
                append_to_selector(
                    &variation_feature_selector(variation, &feature_selector),
                    pseudo,
                ),
                declarations,
            );
        }
        add(
            append_to_selector(&variation.selector, pseudo),
            compute_style_properties(&pseudo_node, &unresolved)?,
        );
    }
    Ok(out)
}

/// The responsive part of a variation in WP_Theme_JSON::get_styles_for_block:
/// (breakpoint CSS, breakpoint pseudo-state CSS).
fn variation_responsive_css(
    meta: &StyleNode,
    node: &Value,
    variation: &VariationNode,
    data: &Value,
) -> Result<(String, String), ThemeError> {
    let c = theme_json::constants();
    let queries = theme_json::viewport_media_queries(&data["settings"]["viewport"], false);
    let block_elements = meta
        .name
        .as_deref()
        .map(|name| block_meta(name).elements)
        .unwrap_or_default();
    let wrap = |query: &str, css: &str| format!("{query}{{{css}}}");
    let ruleset = |selector: &str, declarations: &Declarations| {
        owned_ruleset(&format!(":root :where({selector})"), declarations)
    };
    let mut css = String::new();
    let mut pseudo_css = String::new();
    for (breakpoint, query) in &queries {
        let Some(breakpoint_node) = node.get(*breakpoint).filter(|v| !v.is_null()) else {
            continue;
        };
        let mut breakpoint_node = breakpoint_node.clone();
        for (feature_selector, declarations) in
            variation_features(meta, &mut breakpoint_node, data)?
        {
            let selector = variation_feature_selector(variation, &feature_selector);
            css.push_str(&wrap(query, &ruleset(&selector, &declarations)));
        }
        let declarations = compute_style_properties(&breakpoint_node, data)?;
        if !declarations.is_empty() {
            css.push_str(&wrap(query, &ruleset(&variation.selector, &declarations)));
        }
        for (selector, declarations) in
            variation_pseudo_declarations(meta, &breakpoint_node, variation, data)?
        {
            pseudo_css.push_str(&wrap(query, &ruleset(&selector, &declarations)));
        }
        if let Some(custom) = breakpoint_node["css"].as_str() {
            css.push_str(&wrap(
                query,
                &blocks_custom_css(custom, &variation.selector)?,
            ));
        }
        if !breakpoint_node["spacing"]["blockGap"].is_null()
            && let Some(name) = &meta.name
        {
            let selector = format!("{}{}", variation.selector, meta.css);
            let layout = block_layout_styles(name, &selector, &breakpoint_node, data)?;
            if !layout.is_empty() {
                css.push_str(&wrap(query, &layout));
            }
        }
        let Some(elements) = breakpoint_node["elements"].as_object() else {
            continue;
        };
        for (element, element_node) in elements {
            let Some(element_selector) = block_elements.get(element).and_then(Value::as_str) else {
                continue;
            };
            let selector = variation_feature_selector(variation, element_selector);
            let declarations = compute_style_properties(element_node, data)?;
            if !declarations.is_empty() {
                css.push_str(&wrap(query, &ruleset(&selector, &declarations)));
            }
            if let Some(custom) = element_node["css"].as_str() {
                css.push_str(&wrap(query, &blocks_custom_css(custom, &selector)?));
            }
            for pseudo in c["VALID_ELEMENT_PSEUDO_SELECTORS"][element.as_str()]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let Some(pseudo_node) = element_node.get(pseudo).filter(|v| !v.is_null()) else {
                    continue;
                };
                let declarations = compute_style_properties(pseudo_node, data)?;
                if !declarations.is_empty() {
                    let rule_sel = pseudo_rule_selector(&selector, pseudo);
                    pseudo_css.push_str(&wrap(query, &owned_ruleset(&rule_sel, &declarations)));
                }
            }
        }
    }
    Ok((css, pseudo_css))
}

/// The style-variation portion of WP_Theme_JSON::get_styles_for_block.
fn variation_rules(meta: &StyleNode, data: &Value) -> Result<String, ThemeError> {
    let mut declarations: FeatureDeclarations = Vec::new();
    let mut set = |selector: String, value: Declarations| match declarations
        .iter_mut()
        .find(|(s, _)| *s == selector)
    {
        Some(slot) => slot.1 = value,
        None => declarations.push((selector, value)),
    };
    let mut layouts: Vec<(String, String)> = Vec::new();
    let mut custom: Vec<(String, String)> = Vec::new();
    let mut responsive: Vec<(String, String)> = Vec::new();
    let mut responsive_pseudo: Vec<(String, String)> = Vec::new();
    for variation in &meta.variations {
        let mut node = path_get(data, &variation.path).clone();
        for (feature_selector, value) in variation_features(meta, &mut node, data)? {
            set(
                variation_feature_selector(variation, &feature_selector),
                value,
            );
        }
        set(
            variation.selector.clone(),
            compute_style_properties(&node, data)?,
        );
        for (selector, value) in variation_pseudo_declarations(meta, &node, variation, data)? {
            set(selector, value);
        }
        if let Some(css) = node["css"].as_str() {
            custom.push((
                variation.selector.clone(),
                blocks_custom_css(css, &variation.selector)?,
            ));
        }
        if !node["spacing"]["blockGap"].is_null()
            && let Some(name) = &meta.name
        {
            let selector = format!("{}{}", variation.selector, meta.css);
            layouts.push((
                variation.selector.clone(),
                block_layout_styles(name, &selector, &node, data)?,
            ));
        }
        let (css, pseudo_css) = variation_responsive_css(meta, &node, variation, data)?;
        if !css.is_empty() {
            responsive.push((variation.selector.clone(), css));
        }
        if !pseudo_css.is_empty() {
            match responsive_pseudo
                .iter_mut()
                .find(|(s, _)| *s == variation.selector)
            {
                Some(slot) => slot.1 = pseudo_css,
                None => responsive_pseudo.push((variation.selector.clone(), pseudo_css)),
            }
        }
    }
    let mut rules = String::new();
    for (selector, value) in &declarations {
        rules.push_str(&owned_ruleset(&format!(":root :where({selector})"), value));
        for extra in [&layouts, &custom, &responsive] {
            if let Some((_, css)) = extra.iter().find(|(s, _)| s == selector) {
                rules.push_str(css);
            }
        }
    }
    // Responsive pseudo styles follow every default pseudo style.
    for (_, css) in &responsive_pseudo {
        rules.push_str(css);
    }
    Ok(rules)
}

/// wp_resolve_block_style_variation_ref_values.
fn resolve_variation_refs(value: &mut Value, theme_json: &Value) {
    let Some(map) = value.as_object_mut() else {
        return;
    };
    let keys: Vec<String> = map.keys().cloned().collect();
    for key in keys {
        let Some(child) = map.get_mut(&key) else {
            continue;
        };
        if !(child.is_object() || child.is_array()) {
            continue;
        }
        if let Some(reference) = child.get("ref").filter(|_| child.is_object()) {
            let resolved = reference
                .as_str()
                .filter(|r| !r.is_empty() && *r != "0")
                .and_then(|r| {
                    let path: Vec<String> = r.split('.').map(str::to_owned).collect();
                    let found = path_get(theme_json, &path);
                    (!found.is_null()).then(|| found.clone())
                });
            match resolved {
                Some(found) => *child = found,
                None => {
                    map.shift_remove(&key);
                }
            }
        } else {
            resolve_variation_refs(child, theme_json);
        }
    }
}

/// The scoped stylesheet wp_render_block_style_variation_support_styles
/// builds for one variation instance: a WP_Theme_JSON of the variation's
/// elements, inner block styles and the instance variation itself, through
/// get_stylesheet( ['styles'], ['custom'], include_block_style_variations,
/// skip_root_layout_styles, scope ).
pub fn variation_instance_styles(
    variation: &Value,
    block_name: &str,
    instance: &str,
    theme_json: &Value,
) -> Result<String, ThemeError> {
    let mut variation = variation.clone();
    resolve_variation_refs(&mut variation, theme_json);
    let Some(map) = variation.as_object_mut() else {
        return Ok(String::new());
    };
    let elements = map
        .shift_remove("elements")
        .filter(|v| v.is_object())
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let mut blocks = map
        .shift_remove("blocks")
        .filter(|v| v.is_object())
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let rest = Value::Object(map.clone());
    let entry = blocks
        .as_object_mut()
        .unwrap()
        .entry(block_name.to_owned())
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(serde_json::Map::new());
    }
    let variations = entry
        .as_object_mut()
        .unwrap()
        .entry("variations")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    if !variations.is_object() {
        *variations = Value::Object(serde_json::Map::new());
    }
    variations
        .as_object_mut()
        .unwrap()
        .insert(instance.to_owned(), rest);
    // Inner block names were sanitized against the block registry; a
    // registered block without block.json (core/post-comments) takes the
    // default selectors, as WP_Theme_JSON::get_blocks_metadata gives it.
    let mut data = serde_json::json!({
        "settings": {"spacing": {"blockGap": true}},
        "styles": {"elements": elements, "blocks": blocks},
    });
    // Variation state styles know about any custom viewport breakpoints.
    if !theme_json["settings"]["viewport"].is_null() {
        data["settings"]["viewport"] = theme_json["settings"]["viewport"].clone();
    }
    data[GLOBAL_SETTINGS_KEY] = theme_json["settings"].clone();
    // The config's root styles hold only elements and blocks, so the root
    // node has no declarations (and skip_root_layout_styles drops the root
    // layout rules).
    let scope = format!(".is-style-{instance}");
    let mut css = String::new();
    for mut node in style_nodes_with(&data, true)? {
        node.selector = scope_selector(&scope, &node.selector);
        if let Some(features) = node.selectors.as_object_mut() {
            for value in features.values_mut() {
                match value {
                    Value::String(selector) => *selector = scope_selector(&scope, selector),
                    Value::Object(subfeatures) => {
                        for sub in subfeatures.values_mut() {
                            if let Value::String(selector) = sub {
                                *selector = scope_selector(&scope, selector);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        css.push_str(&styles_for_node(&node, &data)?);
    }
    Ok(css)
}

/// The block's duotone selector as WP_Theme_JSON::get_blocks_metadata
/// derives it (wp_get_block_css_selector( 'filter.duotone' ), then
/// supports.color.__experimentalDuotone).
fn duotone_selector(name: &str, root: &str) -> Value {
    let metadata = registry::metadata(name).unwrap_or(&Value::Null);
    let has_selectors = metadata["selectors"]
        .as_object()
        .is_some_and(|m| !m.is_empty());
    // wp_get_block_css_selector( 'filter.duotone' ): only the selectors API
    // answers a two-part target.
    if has_selectors && let Some(selector) = metadata["selectors"]["filter"]["duotone"].as_str() {
        return Value::String(selector.to_owned());
    }
    match &metadata["supports"]["color"]["__experimentalDuotone"] {
        Value::String(support) if !support.is_empty() && support != "0" => {
            Value::String(scope_selector(root, support))
        }
        _ => Value::Null,
    }
}

/// get_styles_block_nodes() entries with a duotone selector, as
/// (block name, node path).
pub(crate) fn duotone_block_nodes(data: &Value) -> Result<Vec<(String, Vec<String>)>, ThemeError> {
    Ok(style_nodes(data)?
        .into_iter()
        .filter(|node| {
            node.duotone
                .as_deref()
                .is_some_and(|d| !d.is_empty() && d != "0")
        })
        .filter_map(|node| node.name.map(|name| (name, node.path)))
        .collect())
}

/// wp_add_global_styles_for_blocks' transient cache entries: for each
/// get_styles_block_nodes() node, md5( wp_json_encode( $metadata ) ) and
/// get_styles_for_block( $metadata ). None when a metadata value has no
/// exact PHP JSON form.
pub fn block_style_cache_entries(
    data: &Value,
) -> Result<Option<Vec<(String, String)>>, ThemeError> {
    let mut out = Vec::new();
    for node in style_nodes(data)? {
        if node.path.len() < 3 || node.path[1] != "blocks" {
            continue;
        }
        let path: Vec<Value> = node.path.iter().map(|p| Value::String(p.clone())).collect();
        let metadata = match &node.name {
            Some(name) => {
                let meta = block_meta(name);
                let elements = if meta.elements.is_empty() {
                    Value::Array(Vec::new())
                } else {
                    Value::Object(meta.elements.clone())
                };
                // get_styles_block_nodes() leaves include_block_style_variations
                // off, so every block node's variations list is empty.
                debug_assert!(node.variations.is_empty());
                if let Some(query) = &node.media_query {
                    // Responsive nodes carry no duotone entry.
                    serde_json::json!({
                        "name": name,
                        "path": path,
                        "media_query": query,
                        "selector": node.selector,
                        "selectors": node.selectors,
                        "elements": elements,
                        "variations": [],
                        "css": node.css,
                    })
                } else {
                    serde_json::json!({
                        "name": name,
                        "path": path,
                        "selector": node.selector,
                        "selectors": node.selectors,
                        "elements": elements,
                        "duotone": duotone_selector(name, &meta.selector),
                        "variations": [],
                        "css": node.css,
                    })
                }
            }
            None => match &node.media_query {
                Some(query) => serde_json::json!({
                    "path": path,
                    "selector": node.selector,
                    "media_query": query,
                }),
                None => serde_json::json!({"path": path, "selector": node.selector}),
            },
        };
        let Some(encoded) = wprs_php::functions::json_encode_decoded(&metadata) else {
            return Ok(None);
        };
        let css = styles_for_node(&node, data)?;
        out.push((wprs_php::functions::md5_hex(encoded.as_bytes()), css));
    }
    Ok(Some(out))
}

/// WP_Theme_JSON::get_element_class_name( $element ).
pub fn get_element_class_name(element: &str) -> String {
    theme_json::constants()["__EXPERIMENTAL_ELEMENT_CLASS_NAMES"]
        .get(element)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

/// WP_Theme_JSON::get_custom_css() (deprecated in 6.7, still part of public API).
pub fn get_custom_css(tree: &Value) -> Result<String, ThemeError> {
    let mut stylesheet = tree
        .pointer("/styles/css")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if let Some(blocks) = tree.pointer("/styles/blocks").and_then(Value::as_object) {
        for (name, node) in blocks {
            if let Some(custom_block_css) = node.get("css").and_then(Value::as_str)
                && !custom_block_css.is_empty()
            {
                let sel = selector(name);
                stylesheet.push_str(&blocks_custom_css(custom_block_css, &sel)?);
            }
        }
    }
    Ok(stylesheet)
}

/// Compute preset CSS variables `(var_name, value)` for a settings node,
/// matching `WP_Theme_JSON::compute_preset_vars( $settings, $origins )`.
pub(crate) fn compute_preset_vars(
    settings: &Value,
    root_settings: &Value,
    origins: &[&str],
) -> Result<Vec<(String, String)>, ThemeError> {
    let c = theme_json::constants();
    let mut declarations = Vec::new();
    for preset in c["PRESETS_METADATA"].as_array().unwrap() {
        let Some(template) = preset["css_vars"].as_str() else {
            continue;
        };
        let path = preset["path"].as_array().unwrap();
        let presets = path
            .iter()
            .fold(settings, |value, key| &value[key.as_str().unwrap()]);
        let mut values: Vec<(String, String)> = Vec::new();
        for origin in origins {
            if let Some(items) = presets[*origin].as_array() {
                for item in items {
                    let Some(slug) = scalar(&item["slug"]) else {
                        continue;
                    };
                    let slug = kebab(&slug)?;
                    let value = if let Some(key) = preset["value_key"].as_str() {
                        scalar(&item[key])
                    } else if preset["value_func"] == "wp_get_typography_font_size_value" {
                        typography::font_size(item, settings, root_settings)
                    } else {
                        None
                    };
                    if let Some(value) = value {
                        if let Some((_, previous)) =
                            values.iter_mut().find(|(name, _)| *name == slug)
                        {
                            *previous = value;
                        } else {
                            values.push((slug, value));
                        }
                    }
                }
            }
        }
        declarations.extend(
            values
                .into_iter()
                .map(|(slug, value)| (template.replace("$slug", &slug), value)),
        );
    }
    Ok(declarations)
}

/// WP_Theme_JSON::convert_variables_to_value( $styles, $values ).
fn convert_variables_to_value(
    styles: &Value,
    values: &std::collections::HashMap<String, String>,
) -> Value {
    static VAR_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let var_re = VAR_RE.get_or_init(|| {
        regex::Regex::new(r"var\(([^),]+)?,?\s?(\S+)?\)").expect("valid var() regex")
    });

    match styles {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (key, style) in map {
                if json_empty(style) {
                    out.insert(key.clone(), style.clone());
                } else {
                    out.insert(key.clone(), convert_variables_to_value(style, values));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for style in items {
                if json_empty(style) {
                    out.push(style.clone());
                } else {
                    out.push(convert_variables_to_value(style, values));
                }
            }
            Value::Array(out)
        }
        Value::String(s) => {
            if !s.contains("var(") {
                return Value::String(s.clone());
            }
            let mut resolved = s.clone();
            for cap in var_re.captures_iter(s) {
                let rule_to_replace = cap.get(0).map(|m| m.as_str()).unwrap_or("");
                let var_part = cap.get(1).map(|m| m.as_str()).unwrap_or("");
                let fallback = cap.get(2).map(|m| m.as_str()).unwrap_or("");
                let key_in_values = format!("var({var_part})");
                let replacement = values
                    .get(&key_in_values)
                    .map(String::as_str)
                    .unwrap_or(rule_to_replace);
                resolved = resolved.replace(rule_to_replace, replacement);
                if !fallback.is_empty() {
                    let fb_replacement =
                        values.get(fallback).map(String::as_str).unwrap_or(fallback);
                    resolved = resolved.replace(fallback, fb_replacement);
                }
            }
            Value::String(resolved)
        }
        other => other.clone(),
    }
}

/// WP_Theme_JSON::resolve_variables( $theme_json ).
pub fn resolve_variables(tree: &Value) -> Result<Value, ThemeError> {
    let c = theme_json::constants();
    let origins: Vec<&str> = c["VALID_ORIGINS"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let settings = tree.get("settings").unwrap_or(&Value::Null);
    let preset_vars = compute_preset_vars(settings, settings, &origins)?;
    let mut theme_vars = Vec::new();
    custom_properties(&settings["custom"], "--wp--custom--", &mut theme_vars)?;
    let mut vars = std::collections::HashMap::with_capacity(preset_vars.len() + theme_vars.len());
    for (name, value) in preset_vars.into_iter().chain(theme_vars) {
        vars.insert(format!("var({name})"), value);
    }
    let mut out = tree.clone();
    if let Some(styles) = out.get("styles").cloned() {
        out["styles"] = convert_variables_to_value(&styles, &vars);
    }
    Ok(out)
}

fn wp_array_get<'a>(arr: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = arr;
    for key in path {
        match current {
            Value::Object(map) => current = map.get(*key)?,
            Value::Array(items) => {
                let idx: usize = key.parse().ok()?;
                current = items.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(current)
}

/// wp_get_block_css_selector( $block_type, $target = 'root', $fallback = false ).
///
/// `block_type` is an object with `name`, optional `selectors`, and optional
/// `supports` (matching a `WP_Block_Type`'s properties).
pub fn get_block_css_selector(
    block_type: &Value,
    target: &Value,
    fallback: bool,
) -> Option<String> {
    if json_empty(target) {
        return None;
    }

    let selectors = block_type.get("selectors").unwrap_or(&Value::Null);
    let supports = block_type.get("supports").unwrap_or(&Value::Null);
    let has_selectors = !json_empty(selectors);

    let root_selector = if has_selectors && selectors.get("root").is_some_and(|v| !v.is_null()) {
        selectors["root"].as_str().map(str::to_owned)?
    } else if let Some(exp) = supports
        .get("__experimentalSelector")
        .and_then(Value::as_str)
    {
        exp.to_owned()
    } else {
        let name = block_type.get("name").and_then(Value::as_str).unwrap_or("");
        let block_name = name.replace("core/", "").replace('/', "-");
        format!(".wp-block-{block_name}")
    };

    if target.as_str() == Some("root") {
        return Some(root_selector);
    }

    let parts: Vec<String> = match target {
        Value::String(s) => s.split('.').map(str::to_owned).collect(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        _ => return None,
    };

    if parts.len() == 1 {
        let fallback_selector = fallback.then_some(root_selector.clone());
        let first = parts[0].as_str();
        if has_selectors {
            if let Some(sel) = wp_array_get(selectors, &[first, "root"])
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Some(sel.to_owned());
            }
            return match wp_array_get(selectors, &[first]).and_then(Value::as_str) {
                Some(sel) => Some(sel.to_owned()),
                None => fallback_selector,
            };
        }
        let Some(feature_sel) =
            wp_array_get(supports, &[first, "__experimentalSelector"]).and_then(Value::as_str)
        else {
            return fallback_selector;
        };
        return Some(scope_selector(&root_selector, feature_sel));
    }

    let path_refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    if has_selectors
        && let Some(sub) = wp_array_get(selectors, &path_refs)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    {
        return Some(sub.to_owned());
    }

    if fallback && !parts.is_empty() {
        return get_block_css_selector(block_type, &Value::String(parts[0].clone()), fallback);
    }

    None
}

/// `WP_Theme_JSON::replace_slug_in_string( $input, $slug )`.
pub fn replace_slug_in_string(input: &str, slug: &str) -> String {
    input.replace("$slug", slug)
}

/// `WP_Theme_JSON::flatten_tree( $tree, $prefix = '', $token = '--' )`.
pub fn flatten_tree(tree: &Value, prefix: &str, token: &str) -> Result<Value, ThemeError> {
    fn walk(
        tree: &Value,
        prefix: &str,
        token: &str,
        out: &mut serde_json::Map<String, Value>,
    ) -> Result<(), ThemeError> {
        let children: Vec<(String, &Value)> = match tree {
            Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v)).collect(),
            Value::Array(items) => items
                .iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v))
                .collect(),
            _ => return Ok(()),
        };
        for (property, value) in children {
            let new_key = format!(
                "{prefix}{}",
                kebab(&property)?.to_ascii_lowercase().replace('/', "-")
            );
            if value.is_object() || value.is_array() {
                let new_prefix = format!("{new_key}{token}");
                walk(value, &new_prefix, token, out)?;
            } else {
                out.insert(new_key, value.clone());
            }
        }
        Ok(())
    }
    let mut out = serde_json::Map::new();
    walk(tree, prefix, token, &mut out)?;
    if out.is_empty() {
        Ok(serde_json::json!([]))
    } else {
        Ok(Value::Object(out))
    }
}

/// `WP_Theme_JSON::get_settings_values_by_slug( $settings, $preset_metadata, $origins )`.
pub fn get_settings_values_by_slug(
    settings: &Value,
    preset_metadata: &Value,
    origins: &[&str],
) -> Result<Value, ThemeError> {
    let path: Vec<&str> = preset_metadata["path"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let preset_per_origin = wp_array_get(settings, &path).unwrap_or(&Value::Null);
    let value_key = preset_metadata.get("value_key").and_then(Value::as_str);
    let value_func = preset_metadata.get("value_func").and_then(Value::as_str);

    let mut result = serde_json::Map::new();
    for origin in origins {
        let Some(items) = preset_per_origin.get(*origin).and_then(Value::as_array) else {
            continue;
        };
        for preset in items {
            let Some(raw_slug) = preset.get("slug").and_then(Value::as_str) else {
                continue;
            };
            let slug = kebab(raw_slug)?;
            let value = if let Some(vk) = value_key
                && let Some(v) = preset.get(vk)
                && !v.is_null()
            {
                v.clone()
            } else if value_func == Some("wp_get_typography_font_size_value") {
                match crate::typography::font_size(preset, settings, settings) {
                    Some(val) => Value::String(val),
                    None => continue,
                }
            } else {
                continue;
            };
            result.insert(slug, value);
        }
    }
    if result.is_empty() {
        Ok(serde_json::json!([]))
    } else {
        Ok(Value::Object(result))
    }
}

/// `WP_Theme_JSON::get_settings_slugs( $settings, $preset_metadata, $origins = null )`.
pub fn get_settings_slugs(
    settings: &Value,
    preset_metadata: &Value,
    origins: Option<&[&str]>,
) -> Result<Value, ThemeError> {
    let c = theme_json::constants();
    let default_origins: Vec<&str> = c["VALID_ORIGINS"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let origins = origins.unwrap_or(&default_origins);
    let path: Vec<&str> = preset_metadata["path"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let preset_per_origin = wp_array_get(settings, &path).unwrap_or(&Value::Null);
    let mut result = serde_json::Map::new();
    for origin in origins {
        let Some(items) = preset_per_origin.get(*origin).and_then(Value::as_array) else {
            continue;
        };
        for preset in items {
            let Some(raw_slug) = preset.get("slug").and_then(Value::as_str) else {
                continue;
            };
            let slug = kebab(raw_slug)?;
            result.insert(slug.clone(), Value::String(slug));
        }
    }
    if result.is_empty() {
        Ok(serde_json::json!([]))
    } else {
        Ok(Value::Object(result))
    }
}

/// `WP_Theme_JSON::compute_preset_vars( $settings, $origins )` returning the
/// PHP list of `['name' => ..., 'value' => ...]` declarations.
pub fn compute_preset_vars_list(settings: &Value, origins: &[&str]) -> Result<Value, ThemeError> {
    let c = theme_json::constants();
    let mut declarations = Vec::new();
    for preset_metadata in c["PRESETS_METADATA"].as_array().unwrap() {
        let Some(css_vars) = preset_metadata
            .get("css_vars")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let values_by_slug = get_settings_values_by_slug(settings, preset_metadata, origins)?;
        if let Some(map) = values_by_slug.as_object() {
            for (slug, value) in map {
                declarations.push(serde_json::json!({
                    "name": replace_slug_in_string(css_vars, slug),
                    "value": value,
                }));
            }
        }
    }
    Ok(Value::Array(declarations))
}

/// `WP_Theme_JSON::compute_theme_vars( $settings )`.
pub fn compute_theme_vars(settings: &Value) -> Result<Value, ThemeError> {
    let custom_values = settings.get("custom").unwrap_or(&Value::Null);
    let css_vars = flatten_tree(custom_values, "", "--")?;
    let mut declarations = Vec::new();
    if let Some(map) = css_vars.as_object() {
        for (key, value) in map {
            declarations.push(serde_json::json!({
                "name": format!("--wp--custom--{key}"),
                "value": value,
            }));
        }
    }
    Ok(Value::Array(declarations))
}

/// `WP_Theme_JSON::get_setting_nodes( $theme_json, $selectors = array() )`.
pub fn get_setting_nodes(theme_json: &Value, selectors: &Value) -> Value {
    let Some(settings) = theme_json.get("settings") else {
        return serde_json::json!([]);
    };
    if settings.is_null() {
        return serde_json::json!([]);
    }
    let c = theme_json::constants();
    let root_sel = c["ROOT_CSS_PROPERTIES_SELECTOR"]
        .as_str()
        .unwrap_or(":root");
    let mut nodes = vec![serde_json::json!({
        "path": ["settings"],
        "selector": root_sel,
    })];
    if let Some(blocks) = settings.get("blocks").and_then(Value::as_object) {
        for name in blocks.keys() {
            let sel = selectors
                .get(name)
                .and_then(|b| b.get("selector"))
                .cloned()
                .unwrap_or(Value::Null);
            let feature_sels = selectors
                .get(name)
                .and_then(|b| b.get("selectors"))
                .cloned()
                .unwrap_or_else(|| serde_json::json!([]));
            nodes.push(serde_json::json!({
                "path": ["settings", "blocks", name],
                "selector": sel,
                "selectors": feature_sels,
            }));
        }
    }
    Value::Array(nodes)
}

/// `WP_Theme_JSON::get_blocks_metadata()` for all registered core blocks plus
/// theme block style variation partials.
pub fn get_blocks_metadata(partials: &[Value]) -> Value {
    let mut out = serde_json::Map::new();
    for block in registry::registration_order() {
        let name = block.name;
        let meta = block_meta(name);
        let raw_meta = registry::metadata(name).unwrap_or(&Value::Null);
        let mut entry = serde_json::Map::new();
        entry.insert("selector".into(), Value::String(meta.selector.clone()));
        entry.insert("selectors".into(), meta.selectors);
        if !meta.elements.is_empty() {
            entry.insert("elements".into(), Value::Object(meta.elements));
        }
        let duotone = duotone_selector(name, &meta.selector);
        if !duotone.is_null() {
            entry.insert("duotone".into(), duotone);
        }
        let mut style_selectors = serde_json::Map::new();
        if let Some(styles) = raw_meta.get("styles").and_then(Value::as_array) {
            for st in styles {
                if let Some(sname) = st.get("name").and_then(Value::as_str) {
                    style_selectors.insert(
                        sname.to_owned(),
                        Value::String(block_style_variation_selector(sname, &meta.selector)),
                    );
                }
            }
        }
        for partial in partials {
            let applies = partial
                .get("blockTypes")
                .and_then(Value::as_array)
                .is_some_and(|bt| bt.iter().any(|v| v.as_str() == Some(name)));
            if applies && let Some(slug) = partial.get("slug").and_then(Value::as_str) {
                style_selectors.insert(
                    slug.to_owned(),
                    Value::String(block_style_variation_selector(slug, &meta.selector)),
                );
            }
        }
        if !style_selectors.is_empty() {
            entry.insert("styleVariations".into(), Value::Object(style_selectors));
        }
        if let Some(states) = raw_meta
            .pointer("/selectors/states")
            .and_then(Value::as_object)
            .filter(|m| !m.is_empty())
        {
            entry.insert("states".into(), Value::Object(states.clone()));
        }
        out.insert(name.to_owned(), Value::Object(entry));
    }
    Value::Object(out)
}

/// `WP_Theme_JSON::get_valid_block_style_variations( $blocks_metadata = array() )`.
pub fn get_valid_block_style_variations(blocks_metadata: &Value, partials: &[Value]) -> Value {
    let owned;
    let meta = if json_empty(blocks_metadata) {
        owned = get_blocks_metadata(partials);
        &owned
    } else {
        blocks_metadata
    };
    let mut valid = serde_json::Map::new();
    if let Some(map) = meta.as_object() {
        for (block_name, block_meta) in map {
            if let Some(vars) = block_meta.get("styleVariations").and_then(Value::as_object) {
                let keys: Vec<Value> = vars.keys().cloned().map(Value::String).collect();
                valid.insert(block_name.clone(), Value::Array(keys));
            }
        }
    }
    if valid.is_empty() {
        serde_json::json!([])
    } else {
        Value::Object(valid)
    }
}

/// `WP_Theme_JSON::get_block_nodes( $theme_json, $selectors = array(), $options = array() )`.
pub fn get_block_nodes(
    theme_json: &Value,
    selectors: &Value,
    include_variations: bool,
    include_node_paths_only: bool,
    partials: &[Value],
) -> Value {
    let Some(blocks) = theme_json
        .get("styles")
        .and_then(|s| s.get("blocks"))
        .and_then(Value::as_object)
    else {
        return serde_json::json!([]);
    };
    let responsive_media_queries = theme_json::viewport_media_queries(
        theme_json
            .get("settings")
            .and_then(|s| s.get("viewport"))
            .unwrap_or(&Value::Null),
        true,
    );
    let owned_selectors;
    let selectors = if !include_node_paths_only && json_empty(selectors) {
        owned_selectors = get_blocks_metadata(partials);
        &owned_selectors
    } else {
        selectors
    };
    let c = theme_json::constants();
    let mut nodes = Vec::new();
    for (name, node) in blocks {
        let node_path = serde_json::json!(["styles", "blocks", name]);
        if include_node_paths_only {
            let mut var_paths = Vec::new();
            if include_variations
                && let Some(vars) = node.get("variations").and_then(Value::as_object)
            {
                for variation in vars.keys() {
                    var_paths.push(serde_json::json!({
                        "path": ["styles", "blocks", name, "variations", variation],
                    }));
                }
            }
            let mut out = serde_json::json!({ "path": node_path });
            if !var_paths.is_empty() {
                out["variations"] = Value::Array(var_paths);
            }
            nodes.push(out);
            continue;
        }
        let sel = selectors
            .get(name)
            .and_then(|b| b.get("selector"))
            .cloned()
            .unwrap_or(Value::Null);
        let duotone_sel = selectors
            .get(name)
            .and_then(|b| b.get("duotone"))
            .cloned()
            .unwrap_or(Value::Null);
        let feature_sels = selectors
            .get(name)
            .and_then(|b| b.get("selectors"))
            .cloned()
            .unwrap_or(Value::Null);
        let elements = selectors
            .get(name)
            .and_then(|b| b.get("elements"))
            .cloned()
            .unwrap_or_else(|| serde_json::json!([]));
        let mut variation_selectors = Vec::new();
        if include_variations && let Some(vars) = node.get("variations").and_then(Value::as_object)
        {
            for variation in vars.keys() {
                let var_sel = selectors
                    .get(name)
                    .and_then(|b| b.get("styleVariations"))
                    .and_then(|sv| sv.get(variation))
                    .cloned()
                    .unwrap_or(Value::Null);
                variation_selectors.push(serde_json::json!({
                    "name": variation,
                    "path": ["styles", "blocks", name, "variations", variation],
                    "selector": var_sel,
                }));
            }
        }
        nodes.push(serde_json::json!({
            "name": name,
            "path": node_path,
            "selector": sel,
            "selectors": feature_sels,
            "elements": elements,
            "duotone": duotone_sel,
            "variations": variation_selectors,
            "css": sel,
        }));
        for (breakpoint, mq) in &responsive_media_queries {
            if node.get(*breakpoint).is_some() {
                nodes.push(serde_json::json!({
                    "name": name,
                    "path": ["styles", "blocks", name, breakpoint],
                    "media_query": mq,
                    "selector": sel,
                    "selectors": feature_sels,
                    "elements": elements,
                    "variations": variation_selectors,
                    "css": sel,
                }));
            }
        }
        if let Some(pseudos) = c["VALID_BLOCK_PSEUDO_SELECTORS"]
            .get(name)
            .and_then(Value::as_array)
        {
            for pseudo_val in pseudos {
                let Some(pseudo) = pseudo_val.as_str() else {
                    continue;
                };
                let has_pseudo = node.get(pseudo).is_some();
                let has_resp_pseudo = responsive_media_queries
                    .iter()
                    .any(|(bp, _)| node.get(*bp).and_then(|b| b.get(pseudo)).is_some());
                if !has_pseudo && !has_resp_pseudo {
                    continue;
                }
                let pseudo_sel = sel
                    .as_str()
                    .map(|s| Value::String(append_to_selector(s, pseudo)))
                    .unwrap_or(Value::Null);
                let pseudo_features = if feature_sels.is_object() {
                    pseudo_feature_selectors(&feature_sels, pseudo)
                } else {
                    feature_sels.clone()
                };
                if has_pseudo {
                    nodes.push(serde_json::json!({
                        "name": name,
                        "path": ["styles", "blocks", name, pseudo],
                        "selector": pseudo_sel,
                        "selectors": pseudo_features,
                        "elements": elements,
                        "duotone": Value::Null,
                        "variations": variation_selectors,
                        "css": pseudo_sel,
                    }));
                }
                for (breakpoint, mq) in &responsive_media_queries {
                    if node.get(*breakpoint).and_then(|b| b.get(pseudo)).is_some() {
                        nodes.push(serde_json::json!({
                            "name": name,
                            "path": ["styles", "blocks", name, breakpoint, pseudo],
                            "media_query": mq,
                            "selector": pseudo_sel,
                            "selectors": pseudo_features,
                            "elements": elements,
                            "duotone": Value::Null,
                            "variations": variation_selectors,
                            "css": pseudo_sel,
                        }));
                    }
                }
            }
        }
    }
    Value::Array(nodes)
}

/// `WP_Theme_JSON::get_svg_filters( $origins )`.
pub fn get_svg_filters(theme_json: &Value, origins: &[&str]) -> Result<String, ThemeError> {
    let mut filters = String::new();
    for path in theme_json::setting_nodes(theme_json) {
        let node = path_get(theme_json, &path);
        let Some(duotone_presets) = node
            .get("color")
            .and_then(|c| c.get("duotone"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        for origin in origins {
            let Some(presets) = duotone_presets.get(*origin).and_then(Value::as_array) else {
                continue;
            };
            for preset in presets {
                filters.push_str(&crate::duotone::get_filter_svg_from_preset(preset)?);
            }
        }
    }
    Ok(filters)
}

fn wp_unslash_str(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'\\' | b'\'' | b'"' => {
                    out.push(bytes[i + 1]);
                    i += 2;
                    continue;
                }
                b'0' => {
                    out.push(0);
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn wp_slash_str(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' | '\'' | '"' => {
                out.push('\\');
                out.push(ch);
            }
            '\0' => out.push_str("\\0"),
            _ => out.push(ch),
        }
    }
    out
}

/// `wp_filter_global_styles_post( $data )` (`wp-includes/kses.php`).
pub fn filter_global_styles_post(
    data: &str,
    partials: &[Value],
    global_settings: &Value,
    edit_css: bool,
) -> Result<String, ThemeError> {
    let unslashed = wp_unslash_str(data);
    let Ok(mut decoded) = serde_json::from_str::<Value>(&unslashed) else {
        return Ok(data.to_owned());
    };
    let is_user_gs = decoded
        .as_object()
        .and_then(|m| m.get("isGlobalStylesUserThemeJSON"))
        .is_some_and(|v| match v {
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
            Value::String(s) => !s.is_empty() && s != "0",
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
            Value::Null => false,
        });
    if !is_user_gs {
        return Ok(data.to_owned());
    }
    if let Some(map) = decoded.as_object_mut() {
        map.shift_remove("isGlobalStylesUserThemeJSON");
    }
    let mut sanitized =
        remove_insecure_properties(decoded, "custom", partials, global_settings, edit_css)?;
    if let Some(map) = sanitized.as_object_mut() {
        map.insert("isGlobalStylesUserThemeJSON".into(), Value::Bool(true));
    }
    let encoded = serde_json::to_string(&sanitized)
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?
        .replace('<', "\\u003C")
        .replace('>', "\\u003E")
        .replace('&', "\\u0026");
    Ok(wp_slash_str(&encoded))
}

#[cfg(test)]
mod kebab_tests {
    /// Expected values from the pinned `_wp_to_kebab_case` under PHP 8.3.
    #[test]
    fn matches_pinned_kebab_case() {
        for (input, expected) in [
            ("fooBar", "foo-bar"),
            ("item1st", "item-1st"),
            ("fooBar2nd", "foo-bar-2nd"),
            ("x 3RDy", "x-3rd-y"),
            ("Grün Äpfel", "grün-Äpfel"),
            ("ÄpfelBaum", "Äpfel-baum"),
            ("x×y", "x×y"),
            ("中文 Größe", "中文-größe"),
            ("naïveCafé", "naïve-café"),
            ("ÉCOLE", "École"),
            ("it's", "its"),
            ("h1Title", "h-1-title"),
            ("XMLHttpRequest", "xml-http-request"),
            ("11th-hour", "11-th-hour"),
            ("a😀b", "a😀b"),
            ("déjà—vu", "déjà-vu"),
            ("Ünter", "Ünter"),
            ("2xl", "2-xl"),
            ("wide_size", "wide-size"),
            ("ΣίσυφοςΑ", "ΣίσυφοςΑ"),
            ("1ST2ND", "1-st-2nd"),
        ] {
            assert_eq!(super::kebab(input).unwrap(), expected, "{input}");
        }
    }

    #[test]
    fn safe_css_declaration_and_layout_sanitization() {
        assert!(super::is_safe_css_declaration("max-width", "645px").unwrap());
        assert!(super::is_safe_css_declaration("gap", "var(--wp--preset--spacing--40)").unwrap());
        assert!(!super::is_safe_css_declaration("max-width", "expression(alert(1))").unwrap());
        assert!(!super::is_safe_css_declaration("gap", "1rem } body { color: red").unwrap());
        assert!(!super::is_safe_css_declaration("gap", "1rem; } body { color: red").unwrap());
        assert!(
            !super::is_safe_css_declaration("gap", "1rem; }</style ><script>alert(1)</script>")
                .unwrap()
        );
        assert!(
            !super::is_safe_css_declaration("margin-block-start", "url(javascript:alert(1))")
                .unwrap()
        );

        let data = serde_json::json!({
            "settings": {
                "layout": {
                    "contentSize": "expression(alert(1))",
                    "wideSize": "1200px"
                },
                "spacing": { "blockGap": true }
            },
            "styles": {
                "spacing": { "blockGap": "expression(alert(1))" },
                "blocks": {
                    "core/group": {
                        "spacing": { "blockGap": "expression(alert(1))" },
                        ":bogus": { "color": { "text": "#111" } },
                        "-bogus": { "color": { "text": "#222" } },
                        "@mobile": {
                            ":bogus": { "color": { "text": "#333" } }
                        }
                    }
                }
            }
        });
        let root = super::root_layout(&data).unwrap();
        assert!(root.contains(
            "--wp--style--global--content-size: initial;--wp--style--global--wide-size: 1200px;"
        ));
        assert!(root.contains(":root :where(.is-layout-flow) > *{margin-block-end: 0;}"));
        assert!(!root.contains(":root :where(.is-layout-flex){gap:"));
        assert!(!root.contains(":root :where(.is-layout-grid){gap:"));

        let blocks = super::block_node_styles(&data).unwrap();
        assert_eq!(blocks.len(), 2);
        assert!(
            blocks[0]
                .1
                .contains(":root :where(.wp-block-group-is-layout-flow) > *{margin-block-end: 0;}")
        );
        assert!(!blocks[0].1.contains("gap: expression"));
    }

    #[test]
    fn remove_insecure_properties_strips_unsafe_styles_and_settings() {
        let doc = serde_json::json!({
            "version": 3,
            "styles": {
                "color": { "text": "#112233", "background": "expression(alert(1))" },
                "css": "body { color: red; }",
                "background": {
                    "backgroundImage": { "url": "javascript:alert(1)" },
                    "gradient": "linear-gradient(red, blue)"
                },
                "elements": {
                    "link": {
                        "color": { "text": "#0055aa" },
                        ":hover": { "color": { "text": "expression(1)" } }
                    }
                }
            },
            "settings": {
                "color": {
                    "custom": true,
                    "palette": {
                        "custom": [
                            { "slug": "brand", "name": "Brand", "color": "#123456" },
                            { "slug": "bad<slug", "name": "Bad", "color": "#123456" },
                            { "slug": "bad-name", "name": "<b>Evil</b>", "color": "#123456" },
                            { "slug": "bad-css", "name": "Bad CSS", "color": "expression(1)" }
                        ]
                    }
                },
                "layout": { "contentSize": "645px", "wideSize": "expression(1)" },
                "lightbox": { "enabled": true, "allowEditing": false }
            }
        });
        let out = super::remove_insecure_properties(
            doc.clone(),
            "custom",
            &[],
            &serde_json::Value::Null,
            false,
        )
        .unwrap();
        assert_eq!(out["styles"]["color"]["text"], "#112233");
        assert!(out["styles"]["color"].get("background").is_none());
        assert!(out["styles"].get("css").is_none());
        assert!(out["styles"]["background"].get("backgroundImage").is_none());
        assert_eq!(
            out["styles"]["background"]["gradient"],
            "linear-gradient(red, blue)"
        );
        assert!(out["settings"]["color"].get("custom").is_none());
        assert_eq!(out["settings"]["lightbox"]["enabled"], true);
        assert_eq!(out["settings"]["lightbox"]["allowEditing"], false);
        assert_eq!(
            out["settings"]["color"]["palette"]["custom"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(out["settings"]["layout"]["contentSize"], "645px");
        assert!(out["settings"]["layout"].get("wideSize").is_none());

        let with_css =
            super::remove_insecure_properties(doc, "custom", &[], &serde_json::Value::Null, true)
                .unwrap();
        assert_eq!(with_css["styles"]["css"], "body { color: red; }");
    }

    #[test]
    fn wp72_text_shadow_presets_and_kebab_custom_properties() {
        // Default WordPress 7.2 theme.json presets include Light and Strong textShadow presets.
        let resolved_data =
            crate::theme_json::resolve_classic_data(serde_json::json!({}), serde_json::json!({}))
                .unwrap();
        let resolved = resolved_data.data();
        let vars = super::variables(resolved).unwrap();
        assert!(
            vars.contains(
                "--wp--preset--text-shadow--light: 0.05em 0.05em 0.1em rgba(0, 0, 0, 0.3)"
            ),
            "expected --wp--preset--text-shadow--light in: {vars}"
        );
        assert!(
            vars.contains(
                "--wp--preset--text-shadow--strong: 0.1em 0.1em 0.25em rgba(0, 0, 0, 0.5)"
            ),
            "expected --wp--preset--text-shadow--strong in: {vars}"
        );
        let presets_css = super::presets(resolved).unwrap();
        assert!(
            presets_css
                .contains(".has-light-text-shadow{text-shadow: var(--wp--preset--text-shadow--light) !important;}"),
            "expected .has-light-text-shadow class in: {presets_css}"
        );
        assert!(
            presets_css
                .contains(".has-strong-text-shadow{text-shadow: var(--wp--preset--text-shadow--strong) !important;}"),
            "expected .has-strong-text-shadow class in: {presets_css}"
        );
        // WordPress 7.2: convert_custom_properties kebab-cases preset slugs.
        assert_eq!(
            crate::theme_json::convert_custom_properties("var:preset|text-shadow|softGlow"),
            "var(--wp--preset--text-shadow--soft-glow)"
        );
        assert_eq!(
            crate::theme_json::convert_custom_properties("var:preset|font-family|n27"),
            "var(--wp--preset--font-family--n-27)"
        );
    }

    #[test]
    fn wp72_global_form_elements_and_placeholder_pseudo_element() {
        let doc = serde_json::json!({
            "version": 3,
            "styles": {
                "elements": {
                    "textInput": {
                        "color": { "text": "#111111", "background": "#ffffff" },
                        ":focus": { "color": { "text": "#000000" } },
                        ":required": { "border": { "color": "#cc0000" } },
                        ":user-invalid": { "border": { "color": "#ff0000" } },
                        "::placeholder": { "color": { "text": "#888888" } }
                    },
                    "select": {
                        "color": { "text": "#222222" },
                        ":hover": { "color": { "text": "#333333" } }
                    },
                    "label": {
                        "typography": { "fontWeight": "600" }
                    }
                }
            }
        });
        let normalized =
            crate::theme_json::normalize(doc, "theme", crate::theme_json::constants(), &[])
                .unwrap();
        let css = super::styles(&normalized).unwrap();
        let text_input_sel = "textarea, input:where([type=email],[type=number],[type=password],[type=search],[type=text],[type=tel],[type=url])";
        assert!(
            css.contains(&format!("{text_input_sel}{{")),
            "expected textInput selector in: {css}"
        );
        assert!(
            css.contains(&format!(
                ":root :where({text_input_sel})::placeholder{{color: #888888;}}"
            )),
            "expected ::placeholder outside :where() in: {css}"
        );
        assert!(
            css.contains(":focus"),
            "expected :focus pseudo-selector for textInput in: {css}"
        );
        assert!(
            css.contains(":required"),
            "expected :required pseudo-selector for textInput in: {css}"
        );
        assert!(
            css.contains(":user-invalid"),
            "expected :user-invalid pseudo-selector for textInput in: {css}"
        );
        assert!(
            css.contains("select{color: #222222;}"),
            "expected select element rule in: {css}"
        );
        assert!(
            css.contains(":root :where(select:hover){color: #333333;}"),
            "expected select:hover rule in: {css}"
        );
        assert!(
            css.contains("label{font-weight: 600;}"),
            "expected label element rule in: {css}"
        );
    }

    #[test]
    fn wp72_background_clip_emits_vendor_prefixes() {
        let doc = serde_json::json!({
            "version": 3,
            "styles": {
                "blocks": {
                    "core/heading": {
                        "background": { "backgroundClip": "text" }
                    },
                    "core/paragraph": {
                        "background": { "backgroundClip": "padding-box" }
                    }
                }
            }
        });
        let normalized =
            crate::theme_json::normalize(doc, "theme", crate::theme_json::constants(), &[])
                .unwrap();
        let css = super::styles(&normalized).unwrap();
        assert!(
            css.contains("background-clip: text;-webkit-background-clip: text;-webkit-text-fill-color: transparent;"),
            "expected background-clip:text vendor prefixes in: {css}"
        );
        assert!(
            css.contains("background-clip: padding-box;-webkit-text-fill-color: currentColor;"),
            "expected background-clip:padding-box fill reset in: {css}"
        );
    }
}
