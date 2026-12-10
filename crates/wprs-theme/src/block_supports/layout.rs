//! block-supports/layout.php container layout and request-owned CSS rules.
use crate::{ThemeContext, ThemeError, global_styles};
use md5::{Digest, Md5};
use serde_json::{Map, Value as Json};
use wprs_blocks::registry;
use wprs_html::tag_processor::{Attribute, Query, TagProcessor};
use wprs_php::{Key, Value};

/// WP_Style_Engine_CSS_Rules_Store entries in insertion order: the store
/// key (`"$rules_group $selector"` or the selector), the rules group, the
/// selector and the declarations.
/// WP_Theme_JSON::get_viewport_media_queries( $global_settings['viewport'] ):
/// the `@mobile`/`@tablet` media queries for the site's breakpoints.
pub(crate) fn viewport_media_queries<C: ThemeContext>(
    ctx: &mut C,
) -> Result<Vec<(&'static str, String)>, ThemeError> {
    let data = global_styles::data(ctx)?;
    Ok(crate::theme_json::viewport_media_queries(
        &data["settings"]["viewport"],
        false,
    ))
}

#[derive(Debug, Default)]
pub struct StyleStore(Vec<StoredRule>);

#[derive(Debug)]
struct StoredRule {
    key: String,
    group: String,
    selector: String,
    declarations: Vec<(String, String)>,
}

impl StyleStore {
    pub(crate) fn add(&mut self, selector: String, declarations: Vec<(String, String)>) {
        self.add_grouped(selector, String::new(), declarations);
    }

    /// add_rule( $selector, $rules_group )->add_declarations(): selector and
    /// group are trimmed, and a grouped rule is keyed by both.
    pub(crate) fn add_grouped(
        &mut self,
        selector: String,
        group: String,
        declarations: Vec<(String, String)>,
    ) {
        if declarations.is_empty() {
            return;
        }
        let selector = selector.trim().to_string();
        let group = group.trim().to_string();
        let key = if group.is_empty() {
            selector.clone()
        } else {
            format!("{group} {selector}")
        };
        if let Some(rule) = self.0.iter_mut().find(|rule| rule.key == key) {
            for (property, value) in declarations {
                if let Some((_, previous)) = rule
                    .declarations
                    .iter_mut()
                    .find(|(existing, _)| existing == &property)
                {
                    *previous = value;
                } else {
                    rule.declarations.push((property, value));
                }
            }
        } else {
            self.0.push(StoredRule {
                key,
                group,
                selector,
                declarations,
            });
        }
    }

    /// WP_Style_Engine_CSS_Rule::get_css without prettifying.
    pub fn css(&self) -> String {
        self.0
            .iter()
            .map(|rule| {
                let declarations: String = rule
                    .declarations
                    .iter()
                    .map(|(property, value)| format!("{property}:{value};"))
                    .collect();
                if rule.group.is_empty() {
                    format!("{}{{{declarations}}}", rule.selector)
                } else {
                    format!("{}{{{}{{{declarations}}}}}", rule.group, rule.selector)
                }
            })
            .collect()
    }
}

fn json(value: &Value) -> Result<Json, ThemeError> {
    Ok(match value {
        Value::Null => Json::Null,
        Value::Bool(value) => Json::Bool(*value),
        Value::Int(value) => Json::from(*value),
        Value::String(value) if value.is_ascii() => {
            Json::String(String::from_utf8_lossy(value).into_owned())
        }
        Value::Array(values)
            if values
                .iter()
                .enumerate()
                .all(|(index, (key, _))| key == &Key::Int(index as i64)) =>
        {
            Json::Array(
                values
                    .iter()
                    .map(|(_, value)| json(value))
                    .collect::<Result<_, _>>()?,
            )
        }
        Value::Array(values) => {
            let mut result = Map::new();
            for (key, value) in values.iter() {
                let key = match key {
                    Key::String(value) if value.is_ascii() => {
                        String::from_utf8_lossy(value).into_owned()
                    }
                    Key::Int(value) => value.to_string(),
                    _ => return Err(ThemeError::Unsupported("non-ASCII layout key".into())),
                };
                result.insert(key, json(value)?);
            }
            Json::Object(result)
        }
        _ => return Err(ThemeError::Unsupported("layout value JSON encoding".into())),
    })
}

fn attr(value: &Value, path: &[&str]) -> Result<Json, ThemeError> {
    let Some(attrs) = wprs_blocks::render::shallow_block_attrs(value) else {
        return Ok(Json::Null);
    };
    registry::array_get(attrs, path).map_or(Ok(Json::Null), json)
}

fn string<'a>(value: &'a Json, key: &str, default: &'a str) -> &'a str {
    value.get(key).and_then(Json::as_str).unwrap_or(default)
}

pub(crate) fn css_value(value: &Json) -> Result<String, ThemeError> {
    let Some(value) = value.as_str() else {
        return Err(ThemeError::Unsupported(
            "non-string layout CSS value".into(),
        ));
    };
    if let Some(slug) = value
        .strip_prefix("var(--wp--preset--spacing--")
        .and_then(|value| value.strip_suffix(')'))
        && !slug.is_empty()
        && slug
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Ok(value.into());
    }
    if let Some(slug) = value.strip_prefix("var:preset|spacing|") {
        if !slug.is_empty()
            && slug
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Ok(format!(
                "var(--wp--preset--spacing--{})",
                slug.to_ascii_lowercase()
            ));
        }
    } else if !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b" .%+-".contains(&byte))
    {
        return Ok(value.into());
    }
    Err(ThemeError::Unsupported(
        "layout CSS value sanitization".into(),
    ))
}

fn sanitize_gap(value: Json) -> Json {
    match value {
        Json::String(ref text)
            if text.bytes().any(|byte| b"\\(&=}".contains(&byte)) || text.contains("/*") =>
        {
            Json::Null
        }
        Json::Object(values) => Json::Object(
            values
                .into_iter()
                .map(|(key, value)| {
                    let value = if value.is_array() || value.is_object() {
                        Json::Null
                    } else {
                        sanitize_gap(value)
                    };
                    (key, value)
                })
                .collect(),
        ),
        value => value,
    }
}

fn inner_wrapper(value: &Value) -> Option<Vec<u8>> {
    let Value::Array(fields) = value else {
        return None;
    };
    let Some(Value::Array(inner_content)) = fields.get_bytes(b"innerContent") else {
        return None;
    };
    if inner_content.len() <= 1 {
        return None;
    }
    let Some((_, Value::String(first))) = inner_content.iter().next() else {
        return None;
    };
    let mut tags = TagProcessor::new(first.as_slice());
    let mut stack = Vec::new();
    while tags.next_tag(Some(&Query {
        visit_closers: true,
        ..Default::default()
    })) {
        let name = tags.get_tag().unwrap_or_default();
        if tags.is_tag_closer() {
            stack.pop();
        } else if !matches!(
            name.as_slice(),
            b"AREA"
                | b"BASE"
                | b"BR"
                | b"COL"
                | b"EMBED"
                | b"HR"
                | b"IMG"
                | b"INPUT"
                | b"LINK"
                | b"META"
                | b"PARAM"
                | b"SOURCE"
                | b"TRACK"
                | b"WBR"
        ) {
            stack.push(tags.get_attribute(b"class"));
        }
    }
    stack.into_iter().rev().find_map(|value| match value {
        Some(Attribute::Value(value)) if !value.is_empty() => Some(value),
        _ => None,
    })
}

fn add_gap(store: &mut StyleStore, selector: &str, gap: &Json) -> Result<(), ThemeError> {
    let gap = if gap.is_object() { &gap["top"] } else { gap };
    if gap.is_null() {
        return Ok(());
    }
    let gap = css_value(gap)?;
    store.add(
        format!("{selector} > *"),
        vec![
            ("margin-block-start".into(), "0".into()),
            ("margin-block-end".into(), "0".into()),
        ],
    );
    store.add(
        format!("{selector} > * + *"),
        vec![
            ("margin-block-start".into(), gap),
            ("margin-block-end".into(), "0".into()),
        ],
    );
    Ok(())
}

/// navigation.php::block_core_navigation_get_layout_custom_property_declarations.
fn navigation_layout_declarations(layout: &Map<String, Json>) -> Vec<(Vec<u8>, Value)> {
    let justify_content = match layout.get("justifyContent") {
        None | Some(Json::Null) => "left",
        Some(Json::String(value))
            if ["left", "center", "right", "space-between"].contains(&value.as_str()) =>
        {
            value.as_str()
        }
        Some(_) => "left",
    };
    let justification = match justify_content {
        "center" => "center",
        "right" => "flex-end",
        "space-between" => "space-between",
        _ => "flex-start",
    };
    let is_vertical = layout.get("orientation").and_then(Json::as_str) == Some("vertical");
    let (mut align, mut justify) = ("center", justification);
    if is_vertical {
        align = if matches!(justify_content, "center" | "right") {
            justification
        } else {
            "flex-start"
        };
        justify = if justify_content == "left" {
            "initial"
        } else {
            justification
        };
    }
    let wrap = if layout.get("flexWrap").and_then(Json::as_str) == Some("nowrap") {
        "nowrap"
    } else {
        "wrap"
    };
    [
        ("--navigation-layout-justification-setting", justification),
        (
            "--navigation-layout-direction",
            if is_vertical { "column" } else { "row" },
        ),
        ("--navigation-layout-wrap", wrap),
        ("--navigation-layout-justify", justify),
        ("--navigation-layout-align", align),
    ]
    .into_iter()
    .map(|(property, value)| (property.as_bytes().to_vec(), Value::String(value.into())))
    .collect()
}

/// preg_match( '/\bwp-states-[a-f0-9]{8}\b/', $class ): the first match.
fn state_class_in(class: &[u8]) -> Option<Vec<u8>> {
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    const PREFIX: &[u8] = b"wp-states-";
    (0..class.len()).find_map(|start| {
        let end = start + PREFIX.len() + 8;
        let candidate = class.get(start..end)?;
        let ok = candidate.starts_with(PREFIX)
            && candidate[PREFIX.len()..]
                .iter()
                .all(|c| matches!(c, b'a'..=b'f' | b'0'..=b'9'))
            && (start == 0 || !word(class[start - 1]))
            && class.get(end).is_none_or(|c| !word(*c));
        ok.then(|| candidate.to_vec())
    })
}

fn class_attribute(tags: &mut TagProcessor) -> Option<Vec<u8>> {
    match tags.get_attribute(b"class") {
        Some(Attribute::Value(class)) => Some(class),
        _ => None,
    }
}

/// navigation.php::block_core_navigation_add_support_classes_to_container
/// (render_block, priority 11) for a non-empty core/navigation block: the
/// wrapper's `wp-states-*` class and a per-instance class scoping the
/// viewport layout custom properties are copied onto the inner
/// `wp-block-navigation__container` lists.
pub fn navigation_container<C: ThemeContext>(
    ctx: &mut C,
    value: &Value,
    content: &[u8],
) -> Result<Option<Vec<u8>>, ThemeError> {
    let _ = wprs_blocks::render::shallow_block_name(value)
        .map_err(|error| ThemeError::Unsupported(error.to_string()))?;
    let has_viewport_layout = wprs_blocks::render::shallow_block_attrs(value)
        .and_then(|attrs| match attrs.get_bytes(b"style") {
            Some(Value::Array(style)) => Some(style),
            _ => None,
        })
        .is_some_and(|style| {
            style.iter().any(|(k, v)| {
                matches!(k, Key::String(bytes) if bytes.starts_with(b"@"))
                    && matches!(v, Value::Array(vp) if matches!(vp.get_bytes(b"layout"), Some(Value::Array(l)) if !l.is_empty()))
            })
        });
    let mut viewport_layouts: Vec<(String, Map<String, Json>)> = Vec::new();
    if has_viewport_layout {
        let style = attr(value, &["style"])?;
        let queries = viewport_media_queries(ctx)?;
        for (breakpoint, media_query) in queries {
            match &style[breakpoint]["layout"] {
                Json::Object(layout) if !layout.is_empty() => {
                    viewport_layouts.push((media_query, layout.clone()))
                }
                // array_replace() with list keys leaves the declarations alone.
                Json::Array(layout) if !layout.is_empty() => {
                    viewport_layouts.push((media_query, Map::new()))
                }
                _ => {}
            }
        }
    }
    let mut tags = TagProcessor::new(content);
    if !tags.next_tag(None) {
        return Ok(None);
    }
    let state_class = class_attribute(&mut tags).and_then(|class| state_class_in(&class));
    let mut layout_class = None;
    if !viewport_layouts.is_empty() {
        let base = match attr(value, &["layout"])? {
            Json::Object(layout) => layout,
            _ => Map::new(),
        };
        let class = String::from_utf8_lossy(&crate::wp_unique_id(ctx, b"wp-block-navigation-"))
            .into_owned();
        let selector = format!(
            ".wp-block-navigation.{class},.wp-block-navigation.wp-block-navigation__container.{class}"
        );
        tags.add_class(class.as_bytes());
        for (media_query, viewport) in viewport_layouts {
            let mut layout = base.clone();
            layout.extend(viewport);
            let declarations = crate::style_engine::declarations_object(
                ctx,
                &crate::style_engine::Declarations(navigation_layout_declarations(&layout)),
            )?;
            crate::style_engine::store_grouped_rule(ctx, &selector, &media_query, &declarations)?;
        }
        layout_class = Some(class);
    }
    if state_class.is_none() && layout_class.is_none() {
        return Ok(None);
    }
    while tags.next_tag(None) {
        if tags.has_class(b"wp-block-navigation") == Some(true)
            && tags.has_class(b"wp-block-navigation__container") != Some(true)
        {
            break;
        }
        if tags.has_class(b"wp-block-navigation__container") != Some(true) {
            continue;
        }
        if let Some(class) = &layout_class {
            tags.add_class(class.as_bytes());
        }
        let Some(state_class) = &state_class else {
            continue;
        };
        if class_attribute(&mut tags).is_some_and(|class| state_class_in(&class).is_some()) {
            continue;
        }
        tags.add_class(state_class);
    }
    Ok(Some(tags.get_updated_html()))
}

/// wp_render_block_states_support (block-supports/states.php).
pub fn states<C: ThemeContext>(
    ctx: &mut C,
    value: &Value,
    content: &[u8],
) -> Result<Option<Vec<u8>>, ThemeError> {
    crate::states::render(ctx, value, content)
}

/// Find the inclusive end byte index (`>` position) of a simple leading HTML
/// opening tag (after optional ASCII whitespace), so `TagProcessor` only scans
/// and rewrites that tag prefix instead of copying tens of KiB of inner markup.
/// Returns `None` if there is any comment/doctype/closer/unclosed tag before it.
fn leading_open_tag_end(content: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i < content.len() && content[i].is_ascii_whitespace() {
        i += 1;
    }
    if content.get(i) != Some(&b'<') {
        return None;
    }
    let next = *content.get(i + 1)?;
    if !next.is_ascii_alphabetic() {
        return None;
    }
    i += 2;
    let mut quote: Option<u8> = None;
    while i < content.len() {
        let b = content[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Some(i),
                b'<' => return None,
                _ => {}
            },
        }
        i += 1;
    }
    None
}

/// Add `classes` to the very first tag in `content`, avoiding copying the entire
/// HTML tail when `content` starts with a standard opening tag.
fn add_classes_to_first_tag(content: &[u8], classes: &[&[u8]]) -> Vec<u8> {
    if let Some(gt) = leading_open_tag_end(content) {
        let mut tags = TagProcessor::new(&content[..=gt]);
        if tags.next_tag(None) {
            for class in classes {
                tags.add_class(class);
            }
            let updated_prefix = tags.get_updated_html();
            let tail = &content[gt + 1..];
            let mut out = Vec::with_capacity(updated_prefix.len() + tail.len());
            out.extend_from_slice(&updated_prefix);
            out.extend_from_slice(tail);
            return out;
        }
        return content.to_vec();
    }
    let mut tags = TagProcessor::new(content);
    if !tags.next_tag(None) {
        return content.to_vec();
    }
    for class in classes {
        tags.add_class(class);
    }
    tags.get_updated_html()
}

pub fn render<C: ThemeContext>(
    ctx: &mut C,
    value: &Value,
    content: &[u8],
) -> Result<Option<Vec<u8>>, ThemeError> {
    let block_name = wprs_blocks::render::shallow_block_name(value)
        .map_err(|error| ThemeError::Unsupported(error.to_string()))?;
    let block_type = block_name.and_then(registry::get_registered);
    let supports = registry::block_has_support(block_type, &["layout"], false)
        || registry::block_has_support(block_type, &["__experimentalLayout"], false);
    let attrs_opt = wprs_blocks::render::shallow_block_attrs(value);
    let has_style = attrs_opt
        .and_then(|a| a.get_bytes(b"style"))
        .is_some_and(|v| !matches!(v, Value::Null));
    if !supports && !has_style {
        return Ok(None);
    }
    let resolved = global_styles::resolved(ctx)?;
    let data = resolved.data();
    let queries = resolved.viewport_queries();
    if has_style {
        for breakpoint in ["@mobile", "@tablet"] {
            let style = attr(value, &["style", breakpoint])?;
            if !(style["spacing"].is_null()
                || style["spacing"].is_object()
                || style["spacing"].as_array().is_some_and(Vec::is_empty))
            {
                return Err(ThemeError::Unsupported("layout block support".into()));
            }
        }
    }
    // Child layout: the block's own flex/grid child sizing, with the
    // viewport (`@mobile`/`@tablet`) child layout overrides.
    let mut outer: Vec<String> = Vec::new();
    if has_style {
        let child = attr(value, &["style", "layout"])?;
        let mut viewport_children = Vec::new();
        for (breakpoint, media_query) in queries.iter().map(|(b, q)| (*b, q.as_str())) {
            let viewport = child_values(&attr(value, &["style", breakpoint, "layout"])?);
            if !viewport.is_empty() {
                viewport_children.push((breakpoint, media_query, viewport));
            }
        }
        if !is_empty(Some(&child)) || !viewport_children.is_empty() {
            let base = child_values(&child);
            let parent = match value {
                Value::Array(fields) => fields
                    .get_bytes(b"parentLayout")
                    .map_or(Ok(Json::Null), json)?,
                _ => Json::Null,
            };
            let parent = match parent {
                Json::Null => Map::new(),
                Json::Array(values) if values.is_empty() => Map::new(),
                Json::Object(values) => values,
                _ => return Err(ThemeError::Unsupported("layout block support".into())),
            };
            // wp_unique_id_from_values() over the child layout, the parent's
            // grid sizing and each viewport's child layout.
            let as_php = |values: &Map<String, Json>| {
                if values.is_empty() {
                    Json::Array(Vec::new())
                } else {
                    Json::Object(values.clone())
                }
            };
            let parent_sizing: Map<String, Json> = parent
                .iter()
                .filter(|(key, _)| matches!(key.as_str(), "minimumColumnWidth" | "columnCount"))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let mut input = Map::new();
            input.insert("layout".into(), as_php(&base));
            input.insert("parentLayout".into(), as_php(&parent_sizing));
            for (breakpoint, _, viewport) in &viewport_children {
                input.insert((*breakpoint).into(), Json::Object(viewport.clone()));
            }
            let input = serde_json::to_string(&Json::Object(input))
                .expect("layout JSON")
                .replace('/', "\\/");
            if !input.is_ascii() {
                return Err(ThemeError::Unsupported("layout block support".into()));
            }
            let hash = format!("{:x}", Md5::digest(input.as_bytes()));
            let class = format!("wp-container-content-{}", &hash[..8]);
            let mut rules = child_layout_rules(&base, &parent, None)?;
            for (_, media_query, viewport) in &viewport_children {
                for (_, declarations) in child_layout_rules(&base, &parent, Some(viewport))? {
                    rules.push(((*media_query).to_string(), declarations));
                }
            }
            if !rules.is_empty() {
                for (group, declarations) in rules {
                    let declarations: Vec<crate::style_engine::Declaration> = declarations
                        .into_iter()
                        .map(|(property, value)| (property.into_bytes(), value.into_bytes()))
                        .collect();
                    crate::style_engine::store_grouped_rule(
                        ctx,
                        &format!(".{class}"),
                        &group,
                        &declarations,
                    )?;
                }
                outer.push(class);
            }
        }
    }
    if !supports && outer.is_empty() {
        return Ok(None);
    }
    if !supports {
        let refs: Vec<&[u8]> = outer.iter().map(String::as_bytes).collect();
        return Ok(Some(add_classes_to_first_tag(content, &refs)));
    }
    // Check that `content` actually has a tag before emitting layout styles.
    let fast_prefix_end = leading_open_tag_end(content);
    let has_tag = fast_prefix_end.is_some() || TagProcessor::new(content).next_tag(None);
    if !has_tag {
        return Ok(None);
    }
    let explicit = attr(value, &["layout"])?;
    let mut used = if explicit.is_null() {
        block_type
            .and_then(|block_type| {
                registry::array_get(&block_type.supports, &["layout", "default"]).or_else(|| {
                    registry::array_get(&block_type.supports, &["__experimentalLayout", "default"])
                })
            })
            .map_or(Ok(Json::Array(Vec::new())), json)?
    } else {
        explicit.clone()
    };
    // Keys the layout support does not read (such as the legacy
    // setCascadingProperties) only enter the container class hash.
    if used.as_object().is_none() && !used.as_array().is_some_and(Vec::is_empty) {
        return Err(ThemeError::Unsupported("layout block support".into()));
    }
    if used["inherit"] == Json::Bool(true)
        || used["contentSize"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    {
        used["type"] = Json::String("constrained".into());
    }
    let kind = string(&used, "type", "default");
    let class = match kind {
        "default" => "is-layout-flow",
        "constrained" => "is-layout-constrained",
        "flex" => "is-layout-flex",
        "grid" => "is-layout-grid",
        _ => return Err(ThemeError::Unsupported("layout block support".into())),
    };
    let mut classes = Vec::new();
    if kind == "constrained" && resolved.root_padding_aware() {
        classes.push("has-global-padding".to_string());
    }
    for (property, prefix) in [
        ("orientation", "is-"),
        ("justifyContent", "is-content-justification-"),
    ] {
        if let Some(value) = explicit
            .get(property)
            .and_then(Json::as_str)
            .filter(|value| !value.is_empty())
        {
            if !value
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
            {
                return Err(ThemeError::Unsupported("layout block support".into()));
            }
            classes.push(format!("{prefix}{value}"));
        }
    }
    if explicit["flexWrap"] == "nowrap" {
        classes.push("is-nowrap".into());
    }
    classes.push(class.into());
    let (gap, spacing) = if has_style {
        (
            sanitize_gap(attr(value, &["style", "spacing", "blockGap"])?),
            attr(value, &["style", "spacing"])?,
        )
    } else {
        (Json::Null, Json::Null)
    };
    let skip_gap = registry::should_skip_serialization(block_type, "spacing", Some("blockGap"));
    let has_gap = resolved.has_gap();
    let name = String::from_utf8_lossy(block_name.unwrap_or_default());
    // `??` treats a null block-level blockGap as unset.
    let mut fallback = data["styles"]["blocks"][name.as_ref()]["spacing"]
        .get("blockGap")
        .filter(|value| !value.is_null())
        .or_else(|| {
            data["styles"]["spacing"]
                .get("blockGap")
                .filter(|value| !value.is_null())
        })
        .cloned()
        .unwrap_or(Json::String("0.5em".into()));
    if fallback
        .as_str()
        .is_some_and(|value| value.starts_with("var:preset|spacing|"))
    {
        fallback = Json::String(css_value(&fallback)?);
    } else if let Some(values) = fallback.as_object_mut() {
        for value in values.values_mut() {
            if value
                .as_str()
                .is_some_and(|value| value.starts_with("var:preset|spacing|"))
            {
                *value = Json::String(css_value(value)?);
            }
        }
    }
    let mut input = vec![
        used.clone(),
        Json::Bool(has_gap),
        gap.clone(),
        Json::Bool(skip_gap),
        fallback.clone(),
        spacing.clone(),
    ];
    // Viewport (`@mobile`/`@tablet`) container layout and blockGap
    // overrides under the site's breakpoints.
    let mut viewports = Vec::new();
    if has_style {
        for (breakpoint, media_query) in queries.iter().map(|(b, q)| (*b, q.as_str())) {
            let style = attr(value, &["style", breakpoint])?;
            if !(style.is_object() || style.is_array()) {
                continue;
            }
            let container = viewport_container(&style)?;
            if !container.is_empty() {
                input.push(serde_json::json!({"breakpoint": breakpoint, "layout": container}));
            }
            let viewport_gap = Some(&style["spacing"]["blockGap"])
                .filter(|value| !value.is_null())
                .map(|value| sanitize_gap(value.clone()));
            if let Some(value) = &viewport_gap {
                input.push(serde_json::json!({"breakpoint": breakpoint, "blockGap": value}));
            }
            if !container.is_empty() || viewport_gap.is_some() {
                viewports.push((media_query, container, viewport_gap));
            }
        }
    }
    let input = Json::Array(input);
    let input = serde_json::to_string(&input)
        .expect("layout JSON")
        .replace('/', "\\/");
    let hash = format!("{:x}", Md5::digest(input.as_bytes()));
    let container = format!(
        "wp-container-{}-is-layout-{}",
        name.replace('/', "-"),
        &hash[..8]
    );
    let selector = format!(".{container}");
    let mut styles = StyleStore::default();
    layout_style(
        &mut styles,
        &selector,
        kind,
        &used,
        None,
        has_gap,
        &gap,
        skip_gap,
        &fallback,
        &spacing,
        false,
    )?;
    // The responsive container styles share the base selector, each in its
    // breakpoint's media query.
    for (media_query, container, viewport_gap) in viewports {
        let mut viewport = StyleStore::default();
        layout_style(
            &mut viewport,
            &selector,
            kind,
            &used,
            Some(&container),
            has_gap,
            viewport_gap.as_ref().unwrap_or(&gap),
            skip_gap,
            &fallback,
            &spacing,
            viewport_gap.is_some(),
        )?;
        for rule in viewport.0 {
            styles.add_grouped(rule.selector, media_query.to_string(), rule.declarations);
        }
    }
    if !styles.0.is_empty() {
        classes.push(container);
        for rule in styles.0 {
            ctx.theme_state().layout_styles.add_grouped(
                rule.selector,
                rule.group,
                rule.declarations,
            );
        }
    }
    classes.push(format!(
        "wp-block-{}-{class}",
        name.strip_prefix("core/")
            .unwrap_or(&name)
            .replace('/', "-")
    ));
    if let Some(wrapper) = inner_wrapper(value) {
        if let Some(gt) = fast_prefix_end {
            let mut prefix_tags = TagProcessor::new(&content[..=gt]);
            if prefix_tags.next_tag(None)
                && matches!(prefix_tags.get_attribute(b"class"), Some(Attribute::Value(val)) if wprs_php::contains_bytes(&val, &wrapper))
            {
                for class in &outer {
                    prefix_tags.add_class(class.as_bytes());
                }
                for class in &classes {
                    prefix_tags.add_class(class.as_bytes());
                }
                let updated_prefix = prefix_tags.get_updated_html();
                let tail = &content[gt + 1..];
                let mut out = Vec::with_capacity(updated_prefix.len() + tail.len());
                out.extend_from_slice(&updated_prefix);
                out.extend_from_slice(tail);
                return Ok(Some(out));
            }
        }
        let mut tags = TagProcessor::new(content);
        if !tags.next_tag(None) {
            return Ok(None);
        }
        for class in &outer {
            tags.add_class(class.as_bytes());
        }
        loop {
            if matches!(tags.get_attribute(b"class"), Some(Attribute::Value(val)) if wprs_php::contains_bytes(&val, &wrapper))
            {
                break;
            }
            if !tags.next_tag(None) {
                break;
            }
        }
        for class in classes {
            tags.add_class(class.as_bytes());
        }
        Ok(Some(tags.get_updated_html()))
    } else {
        let mut all_classes: Vec<&[u8]> = Vec::with_capacity(outer.len() + classes.len());
        for class in &outer {
            all_classes.push(class.as_bytes());
        }
        for class in &classes {
            all_classes.push(class.as_bytes());
        }
        Ok(Some(add_classes_to_first_tag(content, &all_classes)))
    }
}

/// layout.php::wp_get_layout_child_values, in the layout's own key order.
fn child_values(layout: &Json) -> Map<String, Json> {
    layout.as_object().map_or_else(Map::new, |layout| {
        layout
            .iter()
            .filter(|(key, _)| CHILD_LAYOUT_KEYS.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    })
}
/// An insertion-ordered PHP associative array of CSS declarations: a
/// repeated key keeps its first position.
fn set_declaration(declarations: &mut Vec<(String, String)>, property: &str, value: String) {
    if let Some((_, previous)) = declarations
        .iter_mut()
        .find(|(existing, _)| existing == property)
    {
        *previous = value;
    } else {
        declarations.push((property.into(), value));
    }
}

/// PHP floatval() of a layout value (ints and leading-numeric strings).
pub(crate) fn php_floatval(value: Option<&Json>) -> Result<f64, ThemeError> {
    let text = match value {
        None | Some(Json::Null) | Some(Json::Bool(false)) => return Ok(0.0),
        Some(Json::Bool(true)) => return Ok(1.0),
        Some(Json::Number(number)) if number.is_i64() || number.is_u64() => {
            return Ok(number.as_f64().unwrap_or_default());
        }
        Some(Json::String(text)) => text,
        _ => {
            return Err(ThemeError::Unsupported(
                "non-scalar grid child layout value".into(),
            ));
        }
    };
    let text = text.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let bytes = text.as_bytes();
    let mut end = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let (mut digit, mut point) = (false, false);
    while end < bytes.len() {
        match bytes[end] {
            b'0'..=b'9' => digit = true,
            b'.' if !point => point = true,
            _ => break,
        }
        end += 1;
    }
    if !digit {
        return Ok(0.0);
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        return Err(ThemeError::Unsupported(
            "exponent in grid child layout value".into(),
        ));
    }
    Ok(text[..end].parse().unwrap_or_default())
}

/// `$value > 1` for a grid span.
fn greater_than_one(value: &Json) -> Result<bool, ThemeError> {
    match value {
        Json::Number(number) if number.is_i64() || number.is_u64() => {
            Ok(number.as_f64().unwrap_or_default() > 1.0)
        }
        Json::String(text) if text.trim().parse::<f64>().is_ok() && !text.contains(['e', 'E']) => {
            Ok(text.trim().parse::<f64>().unwrap_or_default() > 1.0)
        }
        _ => Err(ThemeError::Unsupported(
            "non-numeric grid column span comparison".into(),
        )),
    }
}

/// A rules group and its declarations, as wp_get_child_layout_style_rules
/// returns them for one selector.
type ChildRules = Vec<(String, Vec<(String, String)>)>;

/// layout.php::wp_get_child_layout_style_rules. `overrides` is the
/// viewport child layout (`$viewport_overrides`), `None` for the base rules.
fn child_layout_rules(
    base: &Map<String, Json>,
    parent: &Map<String, Json>,
    overrides: Option<&Map<String, Json>>,
) -> Result<ChildRules, ThemeError> {
    let mut layout = base.clone();
    if let Some(overrides) = overrides {
        for (key, value) in overrides {
            layout.insert(key.clone(), value.clone());
        }
    }
    let has = |key: &str| overrides.is_none_or(|overrides| overrides.contains_key(key));
    let mut declarations: Vec<(String, String)> = Vec::new();
    let stretch = layout.get("selfStretch").and_then(Json::as_str);
    let base_stretch = base.get("selfStretch").and_then(Json::as_str);
    let sized = |value: Option<&str>| matches!(value, Some("fixed" | "fixedNoShrink"));
    if has("selfStretch") || has("flexSize") {
        if overrides.is_some()
            && matches!(stretch, Some("fit" | "fill"))
            && sized(base_stretch)
            && base.get("flexSize").is_some_and(|value| !value.is_null())
        {
            set_declaration(&mut declarations, "flex-basis", "unset".into());
            if base_stretch == Some("fixedNoShrink") {
                set_declaration(&mut declarations, "flex-shrink", "unset".into());
            }
        }
        let flex_size = layout.get("flexSize").filter(|value| !value.is_null());
        if let (true, Some(size)) = (sized(stretch), flex_size) {
            set_declaration(&mut declarations, "flex-basis", css_scalar(size)?);
            if stretch == Some("fixedNoShrink") {
                set_declaration(&mut declarations, "flex-shrink", "0".into());
            } else if overrides.is_some() && base_stretch == Some("fixedNoShrink") {
                set_declaration(&mut declarations, "flex-shrink", "unset".into());
            }
            set_declaration(&mut declarations, "box-sizing", "border-box".into());
        } else if stretch == Some("fill") {
            set_declaration(&mut declarations, "flex-grow", "1".into());
        }
    }
    for (property, start_key, span_key) in [
        ("grid-column", "columnStart", "columnSpan"),
        ("grid-row", "rowStart", "rowSpan"),
    ] {
        if !(has(start_key) || has(span_key)) {
            continue;
        }
        let start = layout.get(start_key);
        let span = layout.get(span_key);
        let value = match (!is_empty(start), !is_empty(span)) {
            (true, true) => Some(format!(
                "{} / span {}",
                css_scalar(start.expect("start"))?,
                css_scalar(span.expect("span"))?
            )),
            (true, false) => Some(css_scalar(start.expect("start"))?),
            (false, true) => Some(format!("span {}", css_scalar(span.expect("span"))?)),
            (false, false) => None,
        };
        if let Some(value) = value {
            set_declaration(&mut declarations, property, value);
        }
    }
    let mut rules = Vec::new();
    if !declarations.is_empty() {
        rules.push((String::new(), declarations));
    }
    let column_start = layout.get("columnStart");
    let column_span = layout.get("columnSpan");
    let minimum = parent.get("minimumColumnWidth");
    if overrides.is_none()
        && (!is_empty(column_span) || !is_empty(column_start))
        && (!is_empty(minimum) || is_empty(parent.get("columnCount")))
    {
        let span_number = php_floatval(column_span)?;
        let start_number = php_floatval(column_start)?;
        let width = if is_empty(minimum) {
            "12rem".to_string()
        } else {
            css_scalar(minimum.expect("minimum"))?
        };
        let mut value = php_floatval(Some(&Json::String(width.clone())))?;
        let delimiter = wprs_php::storage::php_float_string(value);
        let parts: Vec<&str> = width.split(delimiter.as_str()).collect();
        let break_at = if span_number != 0.0 && start_number != 0.0 {
            start_number + span_number - 1.0
        } else if span_number != 0.0 {
            span_number
        } else {
            start_number
        };
        let unit = if parts.len() <= 1 {
            value = 12.0;
            "rem"
        } else if matches!(parts[1], "px" | "rem" | "em") {
            parts[1]
        } else {
            "rem"
        };
        let gap = if unit == "px" { 24.0 } else { 1.5 };
        let query = break_at * value + (break_at - 1.0) * gap;
        let minimum_query = value * 2.0 + gap - 1.0;
        let query = wprs_php::storage::php_float_string(query.max(minimum_query));
        let grid_column = match column_span {
            Some(span) if !is_empty(Some(span)) && greater_than_one(span)? => "1/-1",
            _ => "auto",
        };
        rules.push((
            format!("@container (max-width: {query}{unit} )"),
            vec![
                ("grid-column".into(), grid_column.into()),
                ("grid-row".into(), "auto".into()),
            ],
        ));
    }
    Ok(rules)
}

/// PHP string conversion of a scalar layout property.
fn php_string(value: &Json) -> Result<String, ThemeError> {
    match value {
        Json::String(text) => Ok(text.clone()),
        Json::Number(number) if number.is_i64() || number.is_u64() => Ok(number.to_string()),
        Json::Bool(true) => Ok("1".into()),
        Json::Bool(false) | Json::Null => Ok(String::new()),
        _ => Err(ThemeError::Unsupported(
            "non-scalar grid layout value".into(),
        )),
    }
}

/// A block's own layout value on its way into a declaration: a number, a
/// length such as `12rem` or `50%`, or a function such as `min(2.5rem, 3vw)`
/// with balanced parentheses, so it cannot end its declaration or swallow the
/// ones after it. Core drops anything else when the style engine runs
/// safecss_filter_attr over each declaration; here it is refused, as
/// `css_value` does for gap values.
fn css_scalar(value: &Json) -> Result<String, ThemeError> {
    let text = php_string(value)?;
    let mut depth = 0usize;
    let balanced = text.bytes().all(|byte| match byte {
        b'(' => {
            depth += 1;
            true
        }
        b')' => depth.checked_sub(1).map(|d| depth = d).is_some(),
        _ => byte.is_ascii_alphanumeric() || b" .%+-,*/".contains(&byte),
    });
    if balanced && depth == 0 {
        Ok(text)
    } else {
        Err(ThemeError::Unsupported(
            "layout CSS value sanitization".into(),
        ))
    }
}

/// PHP `empty()` for a layout property.
fn is_empty(value: Option<&Json>) -> bool {
    match value {
        None | Some(Json::Null) | Some(Json::Bool(false)) => true,
        Some(Json::String(text)) => text.is_empty() || text == "0",
        Some(Json::Number(number)) => number.as_f64() == Some(0.0),
        Some(Json::Array(values)) => values.is_empty(),
        Some(Json::Object(values)) => values.is_empty(),
        Some(Json::Bool(true)) => false,
    }
}

/// The flex layout `gap` declaration: top and left of an object gap
/// (falling back per side), or the single value.
fn flex_gap(gap: &Json, fallback: &Json) -> Result<String, ThemeError> {
    Ok(if gap.is_object() {
        ["top", "left"]
            .iter()
            .map(|side| {
                css_value(
                    gap.get(side)
                        .filter(|value| !value.is_null())
                        .unwrap_or_else(|| {
                            fallback
                                .get(side)
                                .or_else(|| {
                                    fallback
                                        .as_object()
                                        .and_then(|values| values.values().next())
                                })
                                .unwrap_or(fallback)
                        }),
                )
            })
            .collect::<Result<Vec<_>, _>>()?
            .join(" ")
    } else {
        css_value(gap)?
    })
}

/// The child-layout keys wp_get_layout_child_values() keeps and
/// wp_get_layout_container_values() drops.
const CHILD_LAYOUT_KEYS: [&str; 6] = [
    "selfStretch",
    "flexSize",
    "columnStart",
    "columnSpan",
    "rowStart",
    "rowSpan",
];

/// layout.php::wp_get_layout_style. `overrides` is the viewport container
/// layout (`$options['viewport_overrides']`), `None` for the base styles;
/// `gap_override` is `$options['has_block_gap_override']`.
#[allow(clippy::too_many_arguments)]
fn layout_style(
    styles: &mut StyleStore,
    selector: &str,
    kind: &str,
    base: &Json,
    overrides: Option<&Map<String, Json>>,
    has_gap: bool,
    gap: &Json,
    skip_gap: bool,
    fallback: &Json,
    spacing: &Json,
    gap_override: bool,
) -> Result<(), ThemeError> {
    // array_replace( $base_layout, $viewport_overrides ).
    let mut merged = base.as_object().cloned().unwrap_or_default();
    for (key, value) in overrides.into_iter().flatten() {
        merged.insert(key.clone(), value.clone());
    }
    let layout = Json::Object(merged);
    let output_gap = overrides.is_none() || gap_override;
    let has = |property: &str| overrides.is_some_and(|values| values.contains_key(property));
    let truthy = |property: &str| Some(&layout[property]).filter(|value| !is_empty(Some(value)));
    match kind {
        "default" => {
            if has_gap && output_gap && !skip_gap {
                add_gap(styles, selector, gap)?;
            }
        }
        "constrained" => {
            let content_size = truthy("contentSize");
            let wide_size = truthy("wideSize");
            let justify = string(&layout, "justifyContent", "center");
            let has_justify = has("justifyContent");
            let has_content = has("contentSize");
            let has_wide = has("wideSize");
            let output_sizes = overrides.is_none() || has_content || has_wide;
            let resetting = overrides.is_some()
                && ((has_content && content_size.is_none()) || (has_wide && wide_size.is_none()));
            let margin_left = if justify == "left" {
                "0 !important"
            } else {
                "auto !important"
            };
            let margin_right = if justify == "right" {
                "0 !important"
            } else {
                "auto !important"
            };
            let inner =
                format!("{selector} > :where(:not(.alignleft):not(.alignright):not(.alignfull))");
            if output_sizes && (content_size.is_some() || wide_size.is_some() || resetting) {
                // A cleared viewport size resets to the global layout variable.
                let all_max = match (content_size, wide_size) {
                    (Some(size), _) => css_value(size)?,
                    (None, Some(size)) if !has_content => css_value(size)?,
                    _ => "var(--wp--style--global--content-size, none)".into(),
                };
                let wide_max = match (wide_size, content_size) {
                    (Some(size), _) => css_value(size)?,
                    (None, Some(size)) if !has_wide => css_value(size)?,
                    _ => "var(--wp--style--global--wide-size, none)".into(),
                };
                let mut declarations = vec![("max-width".to_string(), all_max)];
                if overrides.is_none() || has_justify {
                    declarations.push(("margin-left".into(), margin_left.into()));
                    declarations.push(("margin-right".into(), margin_right.into()));
                }
                styles.add(inner.clone(), declarations);
                styles.add(
                    format!("{selector} > .alignwide"),
                    vec![("max-width".into(), wide_max)],
                );
                styles.add(
                    format!("{selector} .alignfull"),
                    vec![("max-width".into(), "none".into())],
                );
            }
            if overrides.is_none() {
                let padding = &spacing["padding"];
                for side in ["right", "left"] {
                    let value = if padding.is_object() {
                        padding.get(side)
                    } else if padding.is_null() {
                        None
                    } else {
                        Some(padding)
                    };
                    if let Some(value) = value {
                        let mut value = css_value(value)?;
                        if value == "0" {
                            value = "0px".into();
                        }
                        styles.add(
                            format!("{selector} > .alignfull"),
                            vec![(format!("margin-{side}"), format!("calc({value} * -1)"))],
                        );
                    }
                }
            }
            if has_justify && !output_sizes {
                styles.add(
                    inner,
                    vec![
                        ("margin-left".into(), margin_left.into()),
                        ("margin-right".into(), margin_right.into()),
                    ],
                );
            } else if overrides.is_none() && matches!(justify, "left" | "right") {
                styles.add(
                    inner,
                    vec![(format!("margin-{justify}"), "0 !important".into())],
                );
            }
            if has_gap && output_gap && !skip_gap {
                add_gap(styles, selector, gap)?;
            }
        }
        "flex" => {
            let vertical = string(&layout, "orientation", "horizontal") != "horizontal";
            let output_wrap = overrides.is_none() || has("flexWrap");
            let output_orientation = overrides.is_none() || has("orientation");
            let output_justify = overrides.is_none() || has("justifyContent") || has("orientation");
            let output_align =
                overrides.is_none() || has("verticalAlignment") || has("orientation");
            let mut declarations = Vec::new();
            if output_wrap && layout["flexWrap"] == "nowrap" {
                declarations.push(("flex-wrap".into(), "nowrap".into()));
            }
            if has_gap && output_gap && !gap.is_null() && !skip_gap {
                declarations.push(("gap".into(), flex_gap(gap, fallback)?));
            }
            let justify = string(&layout, "justifyContent", "");
            let align = string(&layout, "verticalAlignment", "");
            let justify_value = match justify {
                "left" => Some("flex-start"),
                "right" => Some("flex-end"),
                "center" => Some("center"),
                "space-between" if !vertical => Some("space-between"),
                "stretch" if vertical => Some("stretch"),
                _ => None,
            };
            let align_value = match align {
                "top" => Some("flex-start"),
                "bottom" => Some("flex-end"),
                "center" => Some("center"),
                "stretch" if !vertical => Some("stretch"),
                "space-between" if vertical => Some("space-between"),
                _ => None,
            };
            if vertical {
                if output_orientation {
                    declarations.push(("flex-direction".into(), "column".into()));
                }
                if output_justify {
                    declarations.push((
                        "align-items".into(),
                        justify_value.unwrap_or("flex-start").into(),
                    ));
                }
                if let (true, Some(value)) = (output_align, align_value) {
                    declarations.push(("justify-content".into(), value.into()));
                }
            } else {
                if let (true, Some(value)) = (output_justify, justify_value) {
                    declarations.push(("justify-content".into(), value.into()));
                }
                if let (true, Some(value)) = (output_align, align_value) {
                    declarations.push(("align-items".into(), value.into()));
                }
            }
            styles.add(selector.to_string(), declarations);
        }
        "grid" => grid_styles(
            styles,
            selector,
            base,
            &layout,
            overrides,
            has_gap,
            skip_gap,
            gap,
            fallback,
            gap_override,
        )?,
        _ => unreachable!(),
    }
    Ok(())
}

/// wp_get_layout_container_values() of a viewport style's layout.
fn viewport_container(style: &Json) -> Result<Map<String, Json>, ThemeError> {
    match &style["layout"] {
        Json::Object(layout) => Ok(layout
            .iter()
            .filter(|(key, _)| !CHILD_LAYOUT_KEYS.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()),
        Json::Array(values) if !values.is_empty() => {
            Err(ThemeError::Unsupported("list viewport layout".into()))
        }
        _ => Ok(Map::new()),
    }
}

/// The `grid` branch of layout.php::wp_get_layout_style; `layout` is the
/// base layout with the viewport overrides applied.
#[allow(clippy::too_many_arguments)]
fn grid_styles(
    styles: &mut StyleStore,
    selector: &str,
    base: &Json,
    layout: &Json,
    overrides: Option<&Map<String, Json>>,
    has_gap: bool,
    skip_gap: bool,
    gap: &Json,
    fallback: &Json,
    gap_override: bool,
) -> Result<(), ThemeError> {
    let fallback_side = |side: &str| -> Json {
        match fallback {
            Json::Object(values) => values
                .get(side)
                .filter(|value| !value.is_null())
                .or_else(|| values.values().next())
                .cloned()
                .unwrap_or(Json::Null),
            other => other.clone(),
        }
    };
    let mut responsive = php_string(&fallback_side("left"))?;
    let mut gap_value = None;
    if has_gap && !gap.is_null() {
        let combined = if gap.is_object() {
            ["top", "left"]
                .iter()
                .map(|side| {
                    let value = gap
                        .get(side)
                        .filter(|value| !value.is_null())
                        .cloned()
                        .unwrap_or_else(|| fallback_side(side));
                    if value.is_string() {
                        css_value(&value)
                    } else {
                        php_string(&value)
                    }
                })
                .collect::<Result<Vec<_>, _>>()?
                .join(" ")
        } else {
            css_value(gap)?
        };
        let combined = combined.trim().to_string();
        responsive = combined.clone();
        gap_value = Some(combined);
    }
    if responsive == "0" {
        responsive = "0px".into();
    }
    let column_count = layout.get("columnCount");
    let minimum = layout.get("minimumColumnWidth");
    let placement = if is_empty(layout.get("autoFit")) {
        "auto-fill"
    } else {
        "auto-fit"
    };
    let columns = if !is_empty(column_count) && !is_empty(minimum) {
        let count = css_scalar(column_count.expect("column count"))?;
        let minimum = css_scalar(minimum.expect("minimum width"))?;
        format!(
            "repeat({placement}, minmax(max(min({minimum}, 100%), (100% - ({responsive} * ({count} - 1))) /{count}), 1fr))"
        )
    } else if !is_empty(column_count) {
        let count = css_scalar(column_count.expect("column count"))?;
        format!("repeat({count}, minmax(0, 1fr))")
    } else {
        let minimum = if is_empty(minimum) {
            "12rem".to_string()
        } else {
            css_scalar(minimum.expect("minimum width"))?
        };
        format!("repeat({placement}, minmax(min({minimum}, 100%), 1fr))")
    };
    let has = |property: &str| overrides.is_some_and(|values| values.contains_key(property));
    let uses_gap = !is_empty(column_count) && !is_empty(minimum);
    let output_columns = overrides.is_none()
        || has("minimumColumnWidth")
        || has("columnCount")
        || has("autoFit")
        || (gap_override && uses_gap);
    let output_rows = (overrides.is_none() || has("rowCount"))
        && !is_empty(column_count)
        && !is_empty(layout.get("rowCount"));
    if output_columns {
        let mut declarations = vec![("grid-template-columns".to_string(), columns)];
        let base_count = base.get("columnCount");
        let base_has_container_type =
            is_empty(base_count) || !is_empty(base.get("minimumColumnWidth"));
        if (is_empty(column_count) || !is_empty(minimum))
            && (overrides.is_none() || !base_has_container_type)
        {
            declarations.push(("container-type".into(), "inline-size".into()));
        }
        styles.add(selector.to_string(), declarations);
    }
    if output_rows {
        let rows = css_scalar(&layout["rowCount"])?;
        styles.add(
            selector.to_string(),
            vec![(
                "grid-template-rows".into(),
                format!("repeat({rows}, minmax(1rem, auto))"),
            )],
        );
    }
    if has_gap
        && (overrides.is_none() || gap_override)
        && !skip_gap
        && let Some(gap) = gap_value
    {
        styles.add(selector.to_string(), vec![("gap".into(), gap)]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{css_scalar, state_class_in};
    use serde_json::json;

    #[test]
    fn layout_scalars_cannot_leave_their_declaration() {
        assert_eq!(css_scalar(&json!(3)).unwrap(), "3");
        assert_eq!(css_scalar(&json!("12rem")).unwrap(), "12rem");
        assert_eq!(css_scalar(&json!("33.5%")).unwrap(), "33.5%");
        assert_eq!(
            css_scalar(&json!("min(2.5rem, 3vw)")).unwrap(),
            "min(2.5rem, 3vw)"
        );
        assert!(css_scalar(&json!("min(1px")).is_err());
        assert!(css_scalar(&json!("1px)")).is_err());
        assert!(css_scalar(&json!("1px,1px),1fr);}body{display:none}.x{a:b((")).is_err());
        assert!(css_scalar(&json!("3; color: red")).is_err());
    }

    #[test]
    fn matches_state_class_on_word_boundaries() {
        let found =
            |class: &str| state_class_in(class.as_bytes()).map(|c| String::from_utf8(c).unwrap());
        assert_eq!(
            found("a wp-states-0123abcd b").as_deref(),
            Some("wp-states-0123abcd")
        );
        assert_eq!(
            found("x-wp-states-0123abcd").as_deref(),
            Some("wp-states-0123abcd")
        );
        assert_eq!(
            found("wp-states-0123abcd-y").as_deref(),
            Some("wp-states-0123abcd")
        );
        assert_eq!(found("wp-states-0123abcde"), None);
        assert_eq!(found("xwp-states-0123abcd"), None);
        assert_eq!(found("wp-states-0123ABCD"), None);
    }
}
