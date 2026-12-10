//! blocks/search.php::render_block_core_search, including the block's own
//! colour, border, typography and width styles (its supports skip
//! serialization in the wrapper).
use crate::blocks::{attribute, wrapper};
use crate::{ThemeContext, ThemeError};
use wprs_blocks::Block;
use wprs_feeds::content;
use wprs_hooks::apply_filters;
use wprs_html::tag_processor::{AttributeValue, TagProcessor};
use wprs_php::{Key, Value};

fn unsupported<T>(part: &str) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

/// The attribute with its block.json default, as prepare_attributes_for_render.
fn attr(block: &Block, name: &str) -> Option<Value> {
    attribute(block, &[name]).cloned().or_else(|| {
        wprs_blocks::registry::get_registered(b"core/search").and_then(|t| {
            t.attribute_defaults
                .get(&Key::from_bytes(name.as_bytes().to_vec()))
                .cloned()
        })
    })
}

fn text(value: Option<Value>) -> Vec<u8> {
    match value {
        Some(Value::String(s)) => s,
        _ => Vec::new(),
    }
}

fn empty(value: &Option<Value>) -> bool {
    value.as_ref().is_none_or(|v| !v.to_bool())
}

pub fn render<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    if matches!(attr(block, "query"), Some(Value::Array(q)) if !q.is_empty()) {
        return unsupported("search block query parameters");
    }
    // wp_parse_args defaults for label and buttonText (both have schema
    // `{"type": "string"}` without a default, so non-strings are unset before
    // wp_parse_args runs).
    let search_default = wprs_feeds::i18n::translate(ctx, "Search")?.into_bytes();
    let label_attr =
        crate::blocks::string(block, "label").unwrap_or_else(|| search_default.clone());
    let button_text =
        crate::blocks::string(block, "buttonText").unwrap_or_else(|| search_default.clone());
    let position = text(attr(block, "buttonPosition"));
    let is_expandable = position == b"button-only";
    if !matches!(
        position.as_slice(),
        b"button-outside" | b"button-inside" | b"button-only" | b"no-button" | b""
    ) {
        return unsupported("unknown search buttonPosition");
    }
    ctx.theme_state().unique_id += 1;
    let input_id = format!("wp-block-search__input-{}", ctx.theme_state().unique_id);
    let mut classnames: Vec<&str> = Vec::new();
    match position.as_slice() {
        b"button-inside" => classnames.push("wp-block-search__button-inside"),
        b"button-outside" => classnames.push("wp-block-search__button-outside"),
        b"button-only" => {
            classnames.push("wp-block-search__button-only");
            classnames.push("wp-block-search__searchfield-hidden");
        }
        b"no-button" => classnames.push("wp-block-search__no-button"),
        _ => {}
    }
    let use_icon = attr(block, "buttonUseIcon");
    if use_icon.is_some() && !position.is_empty() && position != b"no-button" {
        classnames.push(if use_icon.as_ref().is_some_and(Value::to_bool) {
            "wp-block-search__icon-button"
        } else {
            "wp-block-search__text-button"
        });
    }
    let show_label = !empty(&attr(block, "showLabel"));
    let show_button = position != b"no-button";
    let label_empty = label_attr.is_empty() || label_attr == b"0";
    let label_inner = if label_empty {
        search_default
    } else {
        crate::classic::general::wp_kses_post(ctx, &label_attr)?
    };
    let inline = styles(ctx, block)?;
    let color_classes = color_classes(block)?;
    let typography_classes = typography_classes(ctx, block)?;
    let is_button_inside = position == b"button-inside";
    let border_classes = border_color_classes(ctx, block)?;
    let mut label = TagProcessor::new(
        [
            b"<label ".as_slice(),
            &inline.label,
            b">",
            &label_inner,
            b"</label>",
        ]
        .concat(),
    );
    if label.next_tag(None) {
        label.set_attribute(b"for", AttributeValue::Text(input_id.clone().into_bytes()));
        label.add_class(b"wp-block-search__label");
        if show_label && !label_empty {
            if !typography_classes.is_empty() {
                label.add_class(&typography_classes);
            }
        } else {
            label.add_class(b"screen-reader-text");
        }
    }
    let label = label.get_updated_html();
    let search = match ctx
        .theme_state()
        .main
        .as_ref()
        .and_then(|m| m.vars.get(&Key::from_bytes(b"s".to_vec())).cloned())
    {
        Some(Value::String(s)) => s,
        Some(Value::Null) | None => Vec::new(),
        Some(_) => return unsupported("non-string search query var"),
    };
    let search = match apply_filters(ctx, "get_search_query", Value::String(search), &[]) {
        Value::String(s) => s,
        _ => return unsupported("non-string get_search_query result"),
    };
    let placeholder = text(attr(block, "placeholder"));
    let mut input = TagProcessor::new(
        [
            b"<input type=\"search\" name=\"s\" required ".as_slice(),
            &inline.input,
            b"/>",
        ]
        .concat(),
    );
    let mut input_classes: Vec<&[u8]> = vec![b"wp-block-search__input"];
    if !is_button_inside && !border_classes.is_empty() {
        input_classes.push(&border_classes);
    }
    if !typography_classes.is_empty() {
        input_classes.push(&typography_classes);
    }
    if !show_button && !color_classes.is_empty() {
        input_classes.push(&color_classes);
    }
    if input.next_tag(None) {
        input.add_class(&input_classes.join(&b' '));
        input.set_attribute(b"id", AttributeValue::Text(input_id.clone().into_bytes()));
        input.set_attribute(b"value", AttributeValue::Text(search));
        input.set_attribute(b"placeholder", AttributeValue::Text(placeholder));
        if is_expandable {
            input.set_attribute(
                b"data-wp-bind--aria-hidden",
                AttributeValue::Text(b"!context.isSearchInputVisible".to_vec()),
            );
            input.set_attribute(
                b"data-wp-bind--tabindex",
                AttributeValue::Text(b"state.tabindex".to_vec()),
            );
            input.set_attribute(b"aria-hidden", AttributeValue::Text(b"true".to_vec()));
            input.set_attribute(b"tabindex", AttributeValue::Text(b"-1".to_vec()));
        }
    }
    let input = input.get_updated_html();
    let mut button = Vec::new();
    if show_button {
        let mut classes: Vec<Vec<u8>> = vec![b"wp-block-search__button".to_vec()];
        if !color_classes.is_empty() {
            classes.push(color_classes.clone());
        }
        if !typography_classes.is_empty() {
            classes.push(typography_classes.clone());
        }
        if !is_button_inside && !border_classes.is_empty() {
            classes.push(border_classes.clone());
        }
        let inner = if use_icon.as_ref().is_some_and(Value::to_bool) {
            classes.push(b"has-icon".to_vec());
            b"<svg class=\"search-icon\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\">\n\t\t\t\t\t<path d=\"M13 5c-3.3 0-6 2.7-6 6 0 1.4.5 2.7 1.3 3.7l-3.8 3.8 1.1 1.1 3.8-3.8c1 .8 2.3 1.3 3.7 1.3 3.3 0 6-2.7 6-6S16.3 5 13 5zm0 10.5c-2.5 0-4.5-2-4.5-4.5s2-4.5 4.5-4.5 4.5 2 4.5 4.5-2 4.5-4.5 4.5z\"></path>\n\t\t\t\t</svg>".to_vec()
        } else if button_text.is_empty() || button_text == b"0" {
            Vec::new()
        } else {
            crate::classic::general::wp_kses_post(ctx, &button_text)?
        };
        classes.push(b"wp-element-button".to_vec());
        let aria = wprs_formatting::text::strip_all_tags::<()>(&Value::String(button_text), false)
            .map_err(|e| ThemeError::Unsupported(format!("wp_strip_all_tags: {e:?}")))?;
        let mut processor = TagProcessor::new(
            [
                b"<button type=\"submit\" ".as_slice(),
                &inline.button,
                b">",
                &inner,
                b"</button>",
            ]
            .concat(),
        );
        if processor.next_tag(None) {
            processor.add_class(&classes.join(&b' '));
            if is_expandable {
                let expand_label =
                    wprs_feeds::i18n::translate(ctx, "Expand search field")?.into_bytes();
                processor.set_attribute(
                    b"data-wp-bind--aria-label",
                    AttributeValue::Text(b"state.ariaLabel".to_vec()),
                );
                processor.set_attribute(
                    b"data-wp-bind--aria-controls",
                    AttributeValue::Text(b"state.ariaControls".to_vec()),
                );
                processor.set_attribute(
                    b"data-wp-bind--aria-expanded",
                    AttributeValue::Text(b"context.isSearchInputVisible".to_vec()),
                );
                processor.set_attribute(
                    b"data-wp-bind--type",
                    AttributeValue::Text(b"state.type".to_vec()),
                );
                processor.set_attribute(
                    b"data-wp-on--click",
                    AttributeValue::Text(b"actions.openSearchInput".to_vec()),
                );
                processor.set_attribute(b"aria-label", AttributeValue::Text(expand_label));
                processor.set_attribute(
                    b"aria-controls",
                    AttributeValue::Text(format!("wp-block-search__input-{input_id}").into_bytes()),
                );
                processor.set_attribute(b"aria-expanded", AttributeValue::Text(b"false".to_vec()));
                processor.set_attribute(b"type", AttributeValue::Text(b"button".to_vec()));
            } else {
                processor.set_attribute(b"aria-label", AttributeValue::Text(aria));
            }
        }
        button = processor.get_updated_html();
    }
    let mut field_classes = b"wp-block-search__inside-wrapper".to_vec();
    if is_button_inside && !border_classes.is_empty() {
        field_classes.push(b' ');
        field_classes.extend(&border_classes);
    }
    let field = [
        b"<div class=\"".as_slice(),
        &crate::blocks::escaped(ctx, &field_classes)?,
        b"\" ",
        &inline.wrapper,
        b">",
        &input,
        &button,
        b"</div>",
    ]
    .concat();
    let attributes = wrapper(ctx, block, classnames.join(" ").as_bytes())?;
    let tag_name = text(attr(block, "tagName"));
    let use_search_element = tag_name == b"search";
    if ctx
        .hooks()
        .has("current_theme_supports-html5", None, None)
        .to_bool()
    {
        return unsupported("current_theme_supports-html5 callbacks");
    }
    let form_directives = if is_expandable {
        let aria_expanded = wprs_feeds::i18n::translate(ctx, "Submit Search")?;
        let aria_collapsed = wprs_feeds::i18n::translate(ctx, "Expand search field")?;
        let ctx_json = serde_json::json!({
            "isSearchInputVisible": false,
            "inputId": input_id,
            "ariaLabelExpanded": aria_expanded,
            "ariaLabelCollapsed": aria_collapsed,
        })
        .to_string();
        let esc_ctx = crate::blocks::escaped(ctx, ctx_json.as_bytes())?;
        [
            b"\n\t\t data-wp-interactive=\"core/search\"\n\t\t data-wp-context='".as_slice(),
            &esc_ctx,
            b"'\n\t\t data-wp-class--wp-block-search__searchfield-hidden=\"!context.isSearchInputVisible\"\n\t\t data-wp-on--keydown=\"actions.handleSearchKeydown\"\n\t\t data-wp-on--focusout=\"actions.handleSearchFocusout\"\n\t\t",
        ]
        .concat()
    } else {
        Vec::new()
    };
    let home = content::home_url(ctx, b"/")?;
    let action = content::esc_url(ctx, &home)?;
    if use_search_element {
        return Ok([
            b"<search ".as_slice(),
            &attributes,
            b" ",
            &form_directives,
            b"><form method=\"get\" action=\"",
            &action,
            b"\">",
            &label,
            &field,
            b"</form></search>",
        ]
        .concat());
    }
    Ok([
        b"<form role=\"search\" method=\"get\" action=\"".as_slice(),
        &action,
        b"\" ",
        &attributes,
        b" ",
        &form_directives,
        b">",
        &label,
        &field,
        b"</form>",
    ]
    .concat())
}

fn esc<C: ThemeContext>(ctx: &mut C, value: &[u8]) -> Result<Vec<u8>, ThemeError> {
    crate::blocks::escaped(ctx, value)
}

/// PHP string conversion of a scalar attribute value.
fn scalar(value: &Value) -> Result<Vec<u8>, ThemeError> {
    crate::style_engine::php_string(value)
}

fn style_attr(block: &Block, path: &[&str]) -> Option<Value> {
    let mut full = vec!["style"];
    full.extend_from_slice(path);
    attribute(block, &full).cloned()
}

/// PHP intval() on a string or number.
fn intval(value: &[u8]) -> i64 {
    let text = value
        .iter()
        .skip_while(|b| b" \t\n\r\x0b\x0c".contains(b))
        .copied()
        .collect::<Vec<u8>>();
    let (sign, digits) = match text.first() {
        Some(b'-') => (-1, &text[1..]),
        Some(b'+') => (1, &text[1..]),
        _ => (1, &text[..]),
    };
    let digits: Vec<u8> = digits
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .copied()
        .collect();
    std::str::from_utf8(&digits)
        .ok()
        .and_then(|d| d.parse::<i64>().ok())
        .map_or(0, |n| sign * n)
}

#[derive(Default)]
struct Inline {
    input: Vec<u8>,
    button: Vec<u8>,
    wrapper: Vec<u8>,
    label: Vec<u8>,
}

/// search.php::apply_block_core_search_border_style.
fn border_style<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    property: &str,
    side: Option<&str>,
    styles: &mut [Vec<Vec<u8>>; 3],
) -> Result<(), ThemeError> {
    let inside =
        matches!(attr(block, "buttonPosition"), Some(Value::String(s)) if s == b"button-inside");
    let path: Vec<&str> = match side {
        Some(side) => vec!["border", side, property],
        None => vec!["border", property],
    };
    let Some(value) = style_attr(block, &path).filter(Value::to_bool) else {
        return Ok(());
    };
    let mut value = scalar(&value)?;
    if property == "color" && side.is_some() && value.windows(17).any(|w| w == b"var:preset|color|")
    {
        let index = value.iter().rposition(|b| *b == b'|').map_or(0, |i| i + 1);
        value = [
            b"var(--wp--preset--color--".as_slice(),
            &value[index..],
            b")",
        ]
        .concat();
    }
    let suffix = match side {
        Some(side) => format!("{side}-{property}"),
        None => property.to_string(),
    };
    let declaration = [
        format!("border-{suffix}: ").into_bytes(),
        esc(ctx, &value)?,
        b";".to_vec(),
    ]
    .concat();
    let [wrapper, button, input] = styles;
    if inside {
        wrapper.push(declaration);
    } else {
        button.push(declaration.clone());
        input.push(declaration);
    }
    Ok(())
}

/// search.php::styles_for_block_core_search.
fn styles<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Inline, ThemeError> {
    let mut groups: [Vec<Vec<u8>>; 3] = Default::default();
    let mut label_styles: Vec<Vec<u8>> = Vec::new();
    let position = text(attr(block, "buttonPosition"));
    let inside = position == b"button-inside";
    let show_label = !matches!(attr(block, "showLabel"), None | Some(Value::Bool(false)));
    let width = attr(block, "width");
    let unit = attr(block, "widthUnit");
    if !empty(&width) && !empty(&unit) {
        let number = match width.unwrap() {
            Value::Int(n) => n,
            Value::Float(f) => f as i64,
            other => intval(&esc(ctx, &scalar(&other)?)?),
        };
        let unit = esc(ctx, &scalar(&unit.unwrap())?)?;
        groups[0].push([format!("width: {number}").into_bytes(), unit, b";".to_vec()].concat());
    }
    for property in ["width", "color", "style"] {
        for side in [
            None,
            Some("top"),
            Some("right"),
            Some("bottom"),
            Some("left"),
        ] {
            border_style(ctx, block, property, side, &mut groups)?;
        }
    }
    let [wrapper_styles, button_styles, input_styles] = &mut groups;
    if let Some(radius) = style_attr(block, &["border", "radius"]).filter(Value::to_bool) {
        let padding = "4px";
        if let Value::Array(corners) = &radius {
            for (key, value) in corners.iter() {
                let mut value = value.clone();
                if let Value::String(text) = &value
                    && text.windows(25).any(|w| w == b"var:preset|border-radius|")
                {
                    let index = text.iter().rposition(|b| *b == b'|').map_or(0, |i| i + 1);
                    let slug = crate::style_engine::kebab_case(&text[index..])?;
                    value = Value::String(
                        [b"var(--wp--preset--border-radius--".as_slice(), &slug, b")"].concat(),
                    );
                }
                if matches!(value, Value::Null) {
                    continue;
                }
                let key = match key {
                    Key::String(s) => s.clone(),
                    Key::Int(i) => i.to_string().into_bytes(),
                };
                let mut name = Vec::new();
                for (i, b) in key.iter().enumerate() {
                    if i > 0 && b.is_ascii_uppercase() {
                        name.push(b'-');
                    }
                    name.push(b.to_ascii_lowercase());
                }
                let value = scalar(&value)?;
                let declaration = [
                    b"border-".as_slice(),
                    &esc(ctx, &name)?,
                    b"-radius: ",
                    &esc(ctx, &value)?,
                    b";",
                ]
                .concat();
                input_styles.push(declaration.clone());
                button_styles.push(declaration);
                if inside
                    && (intval(&value) != 0
                        || value
                            .windows(33)
                            .any(|w| w == b"var(--wp--preset--border-radius--"))
                {
                    wrapper_styles.push(
                        [
                            b"border-".as_slice(),
                            &esc(ctx, &name)?,
                            b"-radius: calc(",
                            &esc(ctx, &value)?,
                            b" + ",
                            padding.as_bytes(),
                            b");",
                        ]
                        .concat(),
                    );
                }
            }
        } else {
            let mut radius_text = scalar(&radius)?;
            if radius.numeric_value().is_some() {
                radius_text.extend(b"px");
            }
            if radius_text
                .windows(25)
                .any(|w| w == b"var:preset|border-radius|")
            {
                let index = radius_text
                    .iter()
                    .rposition(|b| *b == b'|')
                    .map_or(0, |i| i + 1);
                let slug = crate::style_engine::kebab_case(&radius_text[index..])?;
                radius_text =
                    [b"var(--wp--preset--border-radius--".as_slice(), &slug, b")"].concat();
            }
            let declaration = [
                b"border-radius: ".as_slice(),
                &esc(ctx, &radius_text)?,
                b";",
            ]
            .concat();
            input_styles.push(declaration.clone());
            button_styles.push(declaration);
            if inside && intval(&radius_text) != 0 {
                wrapper_styles.push(
                    [
                        b"border-radius: calc(".as_slice(),
                        &esc(ctx, &radius_text)?,
                        b" + ",
                        padding.as_bytes(),
                        b");",
                    ]
                    .concat(),
                );
            }
        }
    }
    let use_input = position == b"no-button";
    for (path, css) in [
        ("text", "color"),
        ("background", "background-color"),
        ("gradient", "background"),
    ] {
        if let Some(value) = style_attr(block, &["color", path]).filter(Value::to_bool) {
            let declaration = [
                format!("{css}: ").into_bytes(),
                scalar(&value)?,
                b";".to_vec(),
            ]
            .concat();
            if use_input {
                input_styles.push(declaration);
            } else {
                button_styles.push(declaration);
            }
        }
    }
    let typography = typography_styles(ctx, block)?;
    let typography = esc(ctx, &typography)?;
    if !typography.is_empty() {
        label_styles.push(typography.clone());
        button_styles.push(typography.clone());
        input_styles.push(typography);
    }
    if let Some(value) = style_attr(block, &["typography", "textDecoration"]).filter(Value::to_bool)
    {
        let declaration = [
            b"text-decoration: ".as_slice(),
            &esc(ctx, &scalar(&value)?)?,
            b";",
        ]
        .concat();
        button_styles.push(declaration.clone());
        if show_label {
            label_styles.push(declaration);
        }
    }
    let mut render = |styles: &Vec<Vec<u8>>| -> Result<Vec<u8>, ThemeError> {
        if styles.is_empty() {
            return Ok(Vec::new());
        }
        let css = crate::style_engine::safecss(ctx, &styles.join(&b' '))?;
        Ok([b" style=\"".as_slice(), &esc(ctx, &css)?, b"\""].concat())
    };
    Ok(Inline {
        input: render(input_styles)?,
        button: render(button_styles)?,
        wrapper: render(wrapper_styles)?,
        label: render(&label_styles)?,
    })
}

/// search.php::get_typography_classes_for_block_core_search.
fn typography_classes<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let mut classes = Vec::new();
    if let Some(size) = attr(block, "fontSize").filter(Value::to_bool) {
        classes.push(
            [
                b"has-".as_slice(),
                &esc(ctx, &scalar(&size)?)?,
                b"-font-size",
            ]
            .concat(),
        );
    }
    if let Some(family) = attr(block, "fontFamily").filter(Value::to_bool) {
        classes.push(
            [
                b"has-".as_slice(),
                &esc(ctx, &scalar(&family)?)?,
                b"-font-family",
            ]
            .concat(),
        );
    }
    Ok(classes.join(&b' '))
}

/// search.php::get_typography_styles_for_block_core_search.
fn typography_styles<C: ThemeContext>(ctx: &mut C, block: &Block) -> Result<Vec<u8>, ThemeError> {
    let mut out = Vec::new();
    if let Some(size) = style_attr(block, &["typography", "fontSize"]).filter(Value::to_bool) {
        let size = crate::supports::font_size_value(ctx, &size)?;
        out.extend([b"font-size: ".as_slice(), &scalar(&size)?, b";"].concat());
    }
    for (path, css) in [
        ("fontFamily", "font-family"),
        ("letterSpacing", "letter-spacing"),
        ("fontWeight", "font-weight"),
        ("fontStyle", "font-style"),
        ("lineHeight", "line-height"),
        ("textTransform", "text-transform"),
    ] {
        if let Some(value) = style_attr(block, &["typography", path]).filter(Value::to_bool) {
            out.extend(
                [
                    format!("{css}: ").into_bytes(),
                    scalar(&value)?,
                    b";".to_vec(),
                ]
                .concat(),
            );
        }
    }
    Ok(out)
}

/// search.php::get_border_color_classes_for_block_core_search.
fn border_color_classes<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
) -> Result<Vec<u8>, ThemeError> {
    let custom = style_attr(block, &["border", "color"]).is_some_and(|v| v.to_bool());
    let named = attr(block, "borderColor").filter(Value::to_bool);
    let mut classes = Vec::new();
    if custom || named.is_some() {
        classes.push(b"has-border-color".to_vec());
    }
    if let Some(named) = named {
        classes.push(
            [
                b"has-".as_slice(),
                &esc(ctx, &scalar(&named)?)?,
                b"-border-color",
            ]
            .concat(),
        );
    }
    Ok(classes.join(&b' '))
}

/// search.php::get_color_classes_for_block_core_search.
fn color_classes(block: &Block) -> Result<Vec<u8>, ThemeError> {
    let mut classes = Vec::new();
    let named_text = attr(block, "textColor").filter(Value::to_bool);
    let custom = |name: &str| style_attr(block, &["color", name]).is_some_and(|v| v.to_bool());
    if let Some(text) = &named_text {
        classes.push([b"has-text-color has-".as_slice(), &scalar(text)?, b"-color"].concat());
    } else if custom("text") {
        classes.push(b"has-text-color".to_vec());
    }
    let named_background = attr(block, "backgroundColor").filter(Value::to_bool);
    let named_gradient = attr(block, "gradient").filter(Value::to_bool);
    if named_background.is_some()
        || custom("background")
        || named_gradient.is_some()
        || custom("gradient")
    {
        classes.push(b"has-background".to_vec());
    }
    if let Some(background) = named_background {
        classes.push(
            [
                b"has-".as_slice(),
                &scalar(&background)?,
                b"-background-color",
            ]
            .concat(),
        );
    }
    if let Some(gradient) = named_gradient {
        classes.push(
            [
                b"has-".as_slice(),
                &scalar(&gradient)?,
                b"-gradient-background",
            ]
            .concat(),
        );
    }
    Ok(classes.join(&b' '))
}

/// The dynamic blocks this module renders (their render_callback).
pub(crate) fn renderers<C: crate::ThemeContext>() -> Vec<crate::blocks::Renderer<C>> {
    use crate::blocks::Renderer;
    vec![Renderer::new(b"core/search", |ctx, block, _| {
        render(ctx, block)
    })]
}
