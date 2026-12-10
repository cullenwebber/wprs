//! style-engine/class-wp-style-engine.php and style-engine.php: block style
//! parsing into classnames and declarations, and declaration compilation
//! through WP_Style_Engine_CSS_Declarations (sanitize_key, wp_strip_all_tags
//! and safecss_filter_attr).
use crate::{ThemeContext, ThemeError};
use std::collections::BTreeMap;
use wprs_formatting::protocols::ProtocolContext;
use wprs_hooks::apply_filters;
use wprs_php::{Key, Value, pcre};

fn unsupported<T>(part: impl Into<String>) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

#[derive(Clone, Copy)]
enum ValueFunc {
    Individual,
    UrlOrValue,
    BackgroundClip,
}

/// `WP_Style_Engine::VALID_BACKGROUND_CLIP_VALUES` (WordPress 7.2).
pub const VALID_BACKGROUND_CLIP_VALUES: &[&str] =
    &["border-box", "padding-box", "content-box", "text"];

struct Definition {
    key: &'static str,
    default: Option<&'static str>,
    individual: Option<&'static str>,
    path: &'static [&'static str],
    css_vars: &'static [(&'static str, &'static str)],
    /// (classname, property key); None stands for `true`.
    classnames: &'static [(&'static str, Option<&'static str>)],
    value_func: Option<ValueFunc>,
}

const fn def(
    key: &'static str,
    default: Option<&'static str>,
    individual: Option<&'static str>,
    path: &'static [&'static str],
    css_vars: &'static [(&'static str, &'static str)],
    classnames: &'static [(&'static str, Option<&'static str>)],
    value_func: Option<ValueFunc>,
) -> Definition {
    Definition {
        key,
        default,
        individual,
        path,
        css_vars,
        classnames,
        value_func,
    }
}

const COLOR_VAR: &[(&str, &str)] = &[("color", "--wp--preset--color--$slug")];
const GRADIENT_VAR: &[(&str, &str)] = &[("gradient", "--wp--preset--gradient--$slug")];
const DIMENSION_VAR: &[(&str, &str)] = &[("dimension", "--wp--preset--dimension--$slug")];
const SPACING_VAR: &[(&str, &str)] = &[("spacing", "--wp--preset--spacing--$slug")];

/// WP_Style_Engine::BLOCK_STYLE_DEFINITIONS_METADATA, in source order.
const DEFINITIONS: &[(&str, &[Definition])] = &[
    (
        "background",
        &[
            def(
                "backgroundImage",
                Some("background-image"),
                None,
                &["background", "backgroundImage"],
                &[],
                &[],
                Some(ValueFunc::UrlOrValue),
            ),
            def(
                "backgroundPosition",
                Some("background-position"),
                None,
                &["background", "backgroundPosition"],
                &[],
                &[],
                None,
            ),
            def(
                "backgroundRepeat",
                Some("background-repeat"),
                None,
                &["background", "backgroundRepeat"],
                &[],
                &[],
                None,
            ),
            def(
                "backgroundSize",
                Some("background-size"),
                None,
                &["background", "backgroundSize"],
                &[],
                &[],
                None,
            ),
            def(
                "backgroundAttachment",
                Some("background-attachment"),
                None,
                &["background", "backgroundAttachment"],
                &[],
                &[],
                None,
            ),
            def(
                "gradient",
                Some("background-image"),
                None,
                &["background", "gradient"],
                GRADIENT_VAR,
                &[("has-background", None)],
                None,
            ),
            def(
                "backgroundClip",
                None,
                None,
                &["background", "backgroundClip"],
                &[],
                &[],
                Some(ValueFunc::BackgroundClip),
            ),
        ],
    ),
    (
        "color",
        &[
            def(
                "text",
                Some("color"),
                None,
                &["color", "text"],
                COLOR_VAR,
                &[("has-text-color", None), ("has-$slug-color", Some("color"))],
                None,
            ),
            def(
                "background",
                Some("background-color"),
                None,
                &["color", "background"],
                COLOR_VAR,
                &[
                    ("has-background", None),
                    ("has-$slug-background-color", Some("color")),
                ],
                None,
            ),
            def(
                "gradient",
                Some("background"),
                None,
                &["color", "gradient"],
                GRADIENT_VAR,
                &[
                    ("has-background", None),
                    ("has-$slug-gradient-background", Some("gradient")),
                ],
                None,
            ),
        ],
    ),
    (
        "border",
        &[
            def(
                "color",
                Some("border-color"),
                Some("border-%s-color"),
                &["border", "color"],
                &[],
                &[
                    ("has-border-color", None),
                    ("has-$slug-border-color", Some("color")),
                ],
                None,
            ),
            def(
                "radius",
                Some("border-radius"),
                Some("border-%s-radius"),
                &["border", "radius"],
                &[("border-radius", "--wp--preset--border-radius--$slug")],
                &[],
                None,
            ),
            def(
                "style",
                Some("border-style"),
                Some("border-%s-style"),
                &["border", "style"],
                &[],
                &[],
                None,
            ),
            def(
                "width",
                Some("border-width"),
                Some("border-%s-width"),
                &["border", "width"],
                &[],
                &[],
                None,
            ),
            def(
                "top",
                None,
                None,
                &["border", "top"],
                COLOR_VAR,
                &[],
                Some(ValueFunc::Individual),
            ),
            def(
                "right",
                None,
                None,
                &["border", "right"],
                COLOR_VAR,
                &[],
                Some(ValueFunc::Individual),
            ),
            def(
                "bottom",
                None,
                None,
                &["border", "bottom"],
                COLOR_VAR,
                &[],
                Some(ValueFunc::Individual),
            ),
            def(
                "left",
                None,
                None,
                &["border", "left"],
                COLOR_VAR,
                &[],
                Some(ValueFunc::Individual),
            ),
        ],
    ),
    (
        "shadow",
        &[def(
            "shadow",
            Some("box-shadow"),
            None,
            &["shadow"],
            &[("shadow", "--wp--preset--shadow--$slug")],
            &[],
            None,
        )],
    ),
    (
        "dimensions",
        &[
            def(
                "aspectRatio",
                Some("aspect-ratio"),
                None,
                &["dimensions", "aspectRatio"],
                &[],
                &[("has-aspect-ratio", None)],
                None,
            ),
            def(
                "height",
                Some("height"),
                None,
                &["dimensions", "height"],
                DIMENSION_VAR,
                &[],
                None,
            ),
            def(
                "minHeight",
                Some("min-height"),
                None,
                &["dimensions", "minHeight"],
                DIMENSION_VAR,
                &[],
                None,
            ),
            def(
                "minWidth",
                Some("min-width"),
                None,
                &["dimensions", "minWidth"],
                DIMENSION_VAR,
                &[],
                None,
            ),
            def(
                "objectFit",
                Some("object-fit"),
                None,
                &["dimensions", "objectFit"],
                &[],
                &[],
                None,
            ),
            def(
                "width",
                Some("width"),
                None,
                &["dimensions", "width"],
                DIMENSION_VAR,
                &[],
                None,
            ),
        ],
    ),
    (
        "spacing",
        &[
            def(
                "padding",
                Some("padding"),
                Some("padding-%s"),
                &["spacing", "padding"],
                SPACING_VAR,
                &[],
                None,
            ),
            def(
                "margin",
                Some("margin"),
                Some("margin-%s"),
                &["spacing", "margin"],
                SPACING_VAR,
                &[],
                None,
            ),
        ],
    ),
    (
        "typography",
        &[
            def(
                "fontSize",
                Some("font-size"),
                None,
                &["typography", "fontSize"],
                &[("font-size", "--wp--preset--font-size--$slug")],
                &[("has-$slug-font-size", Some("font-size"))],
                None,
            ),
            def(
                "fontFamily",
                Some("font-family"),
                None,
                &["typography", "fontFamily"],
                &[("font-family", "--wp--preset--font-family--$slug")],
                &[("has-$slug-font-family", Some("font-family"))],
                None,
            ),
            def(
                "fontStyle",
                Some("font-style"),
                None,
                &["typography", "fontStyle"],
                &[],
                &[],
                None,
            ),
            def(
                "fontWeight",
                Some("font-weight"),
                None,
                &["typography", "fontWeight"],
                &[],
                &[],
                None,
            ),
            def(
                "lineHeight",
                Some("line-height"),
                None,
                &["typography", "lineHeight"],
                &[],
                &[],
                None,
            ),
            def(
                "textColumns",
                Some("column-count"),
                None,
                &["typography", "textColumns"],
                &[],
                &[],
                None,
            ),
            def(
                "textDecoration",
                Some("text-decoration"),
                None,
                &["typography", "textDecoration"],
                &[],
                &[],
                None,
            ),
            def(
                "textIndent",
                Some("text-indent"),
                None,
                &["typography", "textIndent"],
                &[],
                &[],
                None,
            ),
            def(
                "textShadow",
                Some("text-shadow"),
                None,
                &["typography", "textShadow"],
                &[("text-shadow", "--wp--preset--text-shadow--$slug")],
                &[("has-$slug-text-shadow", Some("text-shadow"))],
                None,
            ),
            def(
                "textTransform",
                Some("text-transform"),
                None,
                &["typography", "textTransform"],
                &[],
                &[],
                None,
            ),
            def(
                "letterSpacing",
                Some("letter-spacing"),
                None,
                &["typography", "letterSpacing"],
                &[],
                &[],
                None,
            ),
            def(
                "writingMode",
                Some("writing-mode"),
                None,
                &["typography", "writingMode"],
                &[],
                &[],
                None,
            ),
        ],
    ),
];

fn definition(group: &str, key: &str) -> Option<&'static Definition> {
    DEFINITIONS
        .iter()
        .find(|(name, _)| *name == group)
        .and_then(|(_, defs)| defs.iter().find(|def| def.key == key))
}

/// functions.php::_wp_array_get over a PHP value.
pub(crate) fn array_get<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for segment in path {
        let Value::Array(array) = current else {
            return None;
        };
        current = array.get(&Key::from_bytes(segment.as_bytes().to_vec()))?;
    }
    Some(current)
}

fn empty(value: Option<&Value>) -> bool {
    !value.is_some_and(Value::to_bool)
}

/// WP_Style_Engine::is_valid_style_value.
pub fn is_valid_style_value(value: &Value) -> bool {
    matches!(value, Value::String(s) if s == b"0") || value.to_bool()
}

fn is_valid(value: &Value) -> bool {
    is_valid_style_value(value)
}

/// PHP string conversion for scalar style values.
pub(crate) fn php_string(value: &Value) -> Result<Vec<u8>, ThemeError> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Null | Value::Bool(false) => Ok(Vec::new()),
        Value::Bool(true) => Ok(b"1".to_vec()),
        Value::Int(_) | Value::Float(_) => wprs_php::encode_stored(value)
            .map_err(|_| ThemeError::Unsupported("style value string conversion".into())),
        _ => unsupported("array to string conversion in style value"),
    }
}

/// functions.php::_wp_to_kebab_case.
pub(crate) fn kebab_case(input: &[u8]) -> Result<Vec<u8>, ThemeError> {
    if !input.is_ascii() {
        return unsupported("non-ASCII _wp_to_kebab_case input");
    }
    const LOWER: &str = r"a-z\xdf-\xf6\xf8-\xff";
    const NON_CHAR: &str = r"\x00-\x2f\x3a-\x40\x5b-\x60\x7b-\xbf";
    const PUNCTUATION: &str = r"\x{2000}-\x{206f}";
    const SPACE: &str = r" \t\x0b\f\xa0\x{feff}\n\r\x{2028}\x{2029}\x{1680}\x{180e}\x{2000}\x{2001}\x{2002}\x{2003}\x{2004}\x{2005}\x{2006}\x{2007}\x{2008}\x{2009}\x{200a}\x{202f}\x{205f}\x{3000}";
    const UPPER: &str = r"A-Z\xc0-\xd6\xd8-\xde";
    let break_range = format!("{NON_CHAR}{PUNCTUATION}{SPACE}");
    let rs_break = format!("[{break_range}]");
    let digits = r"\d+";
    let lower = format!("[{LOWER}]");
    let misc = format!("[^{break_range}{digits}{LOWER}{UPPER}]");
    let upper = format!("[{UPPER}]");
    let misc_lower = format!("(?:{lower}|{misc})");
    let misc_upper = format!("(?:{upper}|{misc})");
    let ord_lower = r"\d*(?:1st|2nd|3rd|(?![123])\dth)(?=\b|[A-Z_])";
    let ord_upper = r"\d*(?:1ST|2ND|3RD|(?![123])\dTH)(?=\b|[a-z_])";
    let regexp = format!(
        "/{}/u",
        [
            format!("{upper}?{lower}+(?={rs_break}|{upper}|$)"),
            format!("{misc_upper}+(?={rs_break}|{upper}{misc_lower}|$)"),
            format!("{upper}?{misc_lower}+"),
            format!("{upper}+"),
            ord_upper.to_string(),
            ord_lower.to_string(),
            digits.to_string(),
        ]
        .join("|")
    );
    let input: Vec<u8> = input.iter().copied().filter(|b| *b != b'\'').collect();
    let matches = pcre::preg_match_all(regexp.as_bytes(), &input)
        .map_err(|e| ThemeError::Unsupported(format!("_wp_to_kebab_case: {e}")))?;
    let words: Vec<&[u8]> = matches
        .iter()
        .filter_map(|groups| groups[0].map(|(s, e)| &input[s..e]))
        .collect();
    Ok(words.join(&b'-').to_ascii_lowercase())
}

/// WP_Style_Engine::get_slug_from_preset_value.
pub fn get_slug_from_preset_value(
    value: &Value,
    property_key: &str,
) -> Result<Vec<u8>, ThemeError> {
    let Value::String(value) = value else {
        return Ok(Vec::new());
    };
    let needle = format!("var:preset|{property_key}|");
    if !value
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
    {
        return Ok(Vec::new());
    }
    let index = value.iter().rposition(|b| *b == b'|').map_or(0, |i| i + 1);
    kebab_case(&value[index..])
}

/// WP_Style_Engine::get_css_var_value.
pub fn get_css_var_value(value: &Value, css_vars: &[(&str, &str)]) -> Result<Vec<u8>, ThemeError> {
    for (property_key, pattern) in css_vars {
        let slug = get_slug_from_preset_value(value, property_key)?;
        if is_valid_style_value(&Value::String(slug.clone())) {
            let var = pattern.replace("$slug", &String::from_utf8_lossy(&slug));
            return Ok(format!("var({var})").into_bytes());
        }
    }
    Ok(Vec::new())
}

fn slug_from_preset(value: &Value, property_key: &str) -> Result<Vec<u8>, ThemeError> {
    get_slug_from_preset_value(value, property_key)
}

fn css_var_value(value: &Value, css_vars: &[(&str, &str)]) -> Result<Vec<u8>, ThemeError> {
    get_css_var_value(value, css_vars)
}

fn contains_var(value: &Value) -> bool {
    matches!(value, Value::String(s) if s.windows(4).any(|w| w == b"var:"))
}

/// A sanitized (property, value) pair.
pub type Declaration = (Vec<u8>, Vec<u8>);

/// Declarations keyed by property, with PHP array_merge semantics.
#[derive(Debug, Default, Clone)]
pub struct Declarations(pub Vec<(Vec<u8>, Value)>);

impl Declarations {
    fn set(&mut self, property: Vec<u8>, value: Value) {
        if let Some((_, existing)) = self.0.iter_mut().find(|(p, _)| *p == property) {
            *existing = value;
        } else {
            self.0.push((property, value));
        }
    }
    fn get(&self, property: &[u8]) -> Option<&Value> {
        self.0.iter().find(|(p, _)| p == property).map(|(_, v)| v)
    }
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub classnames: Vec<Vec<u8>>,
    pub declarations: Declarations,
}

/// WP_Style_Engine::parse_block_styles.
pub fn parse_block_styles(block_styles: &Value, convert_vars: bool) -> Result<Parsed, ThemeError> {
    let mut parsed = Parsed::default();
    if !matches!(block_styles, Value::Array(array) if !array.is_empty()) {
        return Ok(parsed);
    }
    for (group, definitions) in DEFINITIONS {
        if empty(array_get(block_styles, &[group])) {
            continue;
        }
        for definition in *definitions {
            let Some(style_value) = array_get(block_styles, definition.path) else {
                continue;
            };
            if !is_valid(style_value) {
                continue;
            }
            parsed
                .classnames
                .extend(classnames(style_value, definition)?);
            let declarations = css_declarations(style_value, definition, convert_vars)?;
            for (property, value) in declarations.0 {
                let value = if property == b"background-image"
                    && let Some(previous) = parsed.declarations.get(b"background-image")
                {
                    Value::String(
                        [php_string(&value)?, b", ".to_vec(), php_string(previous)?].concat(),
                    )
                } else {
                    value
                };
                parsed.declarations.set(property, value);
            }
        }
    }
    Ok(parsed)
}

/// WP_Style_Engine::get_classnames.
fn classnames(value: &Value, definition: &Definition) -> Result<Vec<Vec<u8>>, ThemeError> {
    if !value.to_bool() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for (classname, property_key) in definition.classnames {
        let Some(property_key) = property_key else {
            out.push(classname.as_bytes().to_vec());
            continue;
        };
        let slug = slug_from_preset(value, property_key)?;
        if Value::String(slug.clone()).to_bool() {
            out.push(
                classname
                    .replace("$slug", &String::from_utf8_lossy(&slug))
                    .into_bytes(),
            );
        }
    }
    Ok(out)
}

/// WP_Style_Engine::get_css_declarations.
fn css_declarations(
    value: &Value,
    definition: &Definition,
    convert_vars: bool,
) -> Result<Declarations, ThemeError> {
    let mut out = Declarations::default();
    match definition.value_func {
        Some(ValueFunc::Individual) => {
            return individual_declarations(value, definition, convert_vars);
        }
        Some(ValueFunc::UrlOrValue) => {
            if !value.to_bool() {
                return Ok(out);
            }
            if let Some(default) = definition.default {
                if let Some(url) = array_get(value, &["url"]).filter(|url| url.to_bool()) {
                    let url = [b"url('".to_vec(), php_string(url)?, b"')".to_vec()].concat();
                    out.set(default.as_bytes().to_vec(), Value::String(url));
                } else if let Value::String(_) = value {
                    out.set(default.as_bytes().to_vec(), value.clone());
                }
            }
            return Ok(out);
        }
        Some(ValueFunc::BackgroundClip) => {
            let Value::String(clip) = value else {
                return Ok(out);
            };
            let Ok(clip_str) = std::str::from_utf8(clip) else {
                return Ok(out);
            };
            if !VALID_BACKGROUND_CLIP_VALUES.contains(&clip_str) {
                return Ok(out);
            }
            out.set(b"background-clip".to_vec(), Value::String(clip.clone()));
            if clip_str == "text" {
                out.set(
                    b"-webkit-background-clip".to_vec(),
                    Value::String(b"text".to_vec()),
                );
                out.set(
                    b"-webkit-text-fill-color".to_vec(),
                    Value::String(b"transparent".to_vec()),
                );
            } else {
                out.set(
                    b"-webkit-text-fill-color".to_vec(),
                    Value::String(b"currentColor".to_vec()),
                );
            }
            return Ok(out);
        }
        None => {}
    }
    let default = definition.default.unwrap_or_default().as_bytes().to_vec();
    if contains_var(value) {
        if !convert_vars && !definition.css_vars.is_empty() {
            let css_var = css_var_value(value, definition.css_vars)?;
            if is_valid(&Value::String(css_var.clone())) {
                out.set(default, Value::String(css_var));
            }
        }
        return Ok(out);
    }
    if let Value::Array(values) = value {
        let Some(individual) = definition.individual else {
            return Ok(out);
        };
        for (key, item) in values.iter() {
            let mut item = item.clone();
            if contains_var(&item) && !convert_vars && !definition.css_vars.is_empty() {
                item = Value::String(css_var_value(&item, definition.css_vars)?);
            }
            let key = match key {
                Key::String(s) => s.clone(),
                Key::Int(i) => i.to_string().into_bytes(),
            };
            let property = individual
                .replace("%s", &String::from_utf8_lossy(&kebab_case(&key)?))
                .into_bytes();
            if !property.is_empty() && is_valid(&item) {
                out.set(property, item);
            }
        }
        return Ok(out);
    }
    out.set(default, value.clone());
    Ok(out)
}

/// WP_Style_Engine::get_individual_property_css_declarations.
fn individual_declarations(
    value: &Value,
    definition: &Definition,
    convert_vars: bool,
) -> Result<Declarations, ThemeError> {
    let mut out = Declarations::default();
    let Value::Array(values) = value else {
        return Ok(out);
    };
    if values.is_empty() {
        return Ok(out);
    }
    let group = definition.path[0];
    let side = definition.path[1];
    for (css_property, item) in values.iter() {
        if !item.to_bool() {
            continue;
        }
        let Key::String(css_property) = css_property else {
            continue;
        };
        let Some(style_definition) = definition_by_bytes(group, css_property) else {
            continue;
        };
        let Some(individual) = style_definition.individual else {
            continue;
        };
        let mut item = item.clone();
        if contains_var(&item) && !convert_vars && !definition.css_vars.is_empty() {
            item = Value::String(css_var_value(&item, definition.css_vars)?);
        }
        out.set(individual.replace("%s", side).into_bytes(), item);
    }
    Ok(out)
}

fn definition_by_bytes(group: &str, key: &[u8]) -> Option<&'static Definition> {
    std::str::from_utf8(key)
        .ok()
        .and_then(|key| definition(group, key))
}

/// formatting.php::sanitize_key.
pub(crate) fn sanitize_key<C: ProtocolContext>(
    ctx: &mut C,
    key: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let sanitized: Vec<u8> = key
        .to_ascii_lowercase()
        .into_iter()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        .collect();
    match apply_filters(
        ctx,
        "sanitize_key",
        Value::String(sanitized),
        &[Value::String(key.to_vec())],
    ) {
        Value::String(s) => Ok(s),
        _ => unsupported("non-string sanitize_key result"),
    }
}

/// WP_Style_Engine_CSS_Declarations::add_declarations: sanitized properties
/// with trimmed, non-empty string values.
pub fn declarations_object<C: ProtocolContext>(
    ctx: &mut C,
    declarations: &Declarations,
) -> Result<Vec<Declaration>, ThemeError> {
    let mut out: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for (property, value) in &declarations.0 {
        let property = sanitize_key(ctx, property)?;
        if property.is_empty() || property == b"0" {
            continue;
        }
        let Value::String(value) = value else {
            continue;
        };
        let value = wprs_formatting::protocols::trim(value).to_vec();
        if value.is_empty() {
            continue;
        }
        if let Some((_, existing)) = out.iter_mut().find(|(p, _)| *p == property) {
            *existing = value;
        } else {
            out.push((property, value));
        }
    }
    Ok(out)
}

/// WP_Style_Engine_CSS_Declarations::filter_declaration (no spacer, no options).
pub fn filter_declaration<C: ProtocolContext>(
    ctx: &mut C,
    property: &[u8],
    value: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    CssDeclarations::filter_declaration(ctx, property, value, b"", DeclarationOptions::default())
}

pub fn safecss<C: ProtocolContext>(ctx: &mut C, css: &[u8]) -> Result<Vec<u8>, ThemeError> {
    wprs_formatting::css::safecss_filter_attr(ctx, css)
        .map_err(|error| ThemeError::Unsupported(error.to_string()))
}

/// WP_Style_Engine_CSS_Declarations::get_declarations_string (not prettified).
pub fn declarations_string<C: ProtocolContext>(
    ctx: &mut C,
    declarations: &[(Vec<u8>, Vec<u8>)],
) -> Result<Vec<u8>, ThemeError> {
    let mut out = Vec::new();
    for (property, value) in declarations {
        let filtered = filter_declaration(ctx, property, value)?;
        if Value::String(filtered.clone()).to_bool() {
            out.extend(filtered);
            out.push(b';');
        }
    }
    while out.last().is_some_and(|b| b" \t\n\r\0\x0b".contains(b)) {
        out.pop();
    }
    Ok(out)
}

/// wp_style_engine_get_styles output.
#[derive(Debug, Default)]
pub struct Styles {
    pub css: Vec<u8>,
    pub classnames: Vec<u8>,
}

/// style-engine.php::wp_style_engine_get_styles. A selector with a context
/// stores the rule in the request's block-supports store.
pub fn get_styles<C: ThemeContext>(
    ctx: &mut C,
    block_styles: &Value,
    selector: Option<&str>,
    store: bool,
    convert_vars: bool,
) -> Result<Styles, ThemeError> {
    let parsed = parse_block_styles(block_styles, convert_vars)?;
    let mut out = Styles::default();
    if !parsed.declarations.0.is_empty() {
        let declarations = declarations_object(ctx, &parsed.declarations)?;
        out.css = match selector {
            Some(selector) if !selector.is_empty() && selector != "0" => {
                let body = declarations_string(ctx, &declarations)?;
                if body.is_empty() {
                    Vec::new()
                } else {
                    [selector.as_bytes(), b"{", &body, b"}"].concat()
                }
            }
            _ => declarations_string(ctx, &declarations)?,
        };
        if store && let Some(selector) = selector.filter(|s| !s.is_empty() && *s != "0") {
            store_rule(ctx, selector, &declarations)?;
        }
    }
    if !parsed.classnames.is_empty() {
        let mut unique: Vec<Vec<u8>> = Vec::new();
        for class in parsed.classnames {
            if !unique.contains(&class) {
                unique.push(class);
            }
        }
        out.classnames = unique.join(&b' ');
    }
    Ok(out)
}

/// WP_Style_Engine::store_css_rule in the block-supports context, for
/// declarations already passed through WP_Style_Engine_CSS_Declarations.
/// The request store prints `property:value;`, so every declaration must
/// survive filter_declaration unchanged.
pub fn store_rule<C: ThemeContext>(
    ctx: &mut C,
    selector: &str,
    declarations: &[Declaration],
) -> Result<(), ThemeError> {
    store_grouped_rule(ctx, selector, "", declarations)
}

/// store_rule with a `rules_group` (a nested @rule such as a media query).
pub fn store_grouped_rule<C: ThemeContext>(
    ctx: &mut C,
    selector: &str,
    rules_group: &str,
    declarations: &[Declaration],
) -> Result<(), ThemeError> {
    store_rule_with(ctx, selector, rules_group, declarations, false)
}

/// store_grouped_rule for declarations added with `'important' => true`:
/// filter_declaration appends ` !important` to each printed declaration.
pub fn store_important_rule<C: ThemeContext>(
    ctx: &mut C,
    selector: &str,
    rules_group: &str,
    declarations: &[Declaration],
) -> Result<(), ThemeError> {
    store_rule_with(ctx, selector, rules_group, declarations, true)
}

fn store_rule_with<C: ThemeContext>(
    ctx: &mut C,
    selector: &str,
    rules_group: &str,
    declarations: &[Declaration],
    important: bool,
) -> Result<(), ThemeError> {
    let mut stored = Vec::new();
    for (property, value) in declarations {
        let filtered = filter_declaration(ctx, property, value)?;
        // get_declarations_string skips declarations safecss removes.
        if filtered.is_empty() {
            continue;
        }
        if filtered != [property.as_slice(), b":", value].concat() {
            return unsupported("stored style declaration changed by safecss");
        }
        let value = String::from_utf8_lossy(value).into_owned();
        stored.push((
            String::from_utf8_lossy(property).into_owned(),
            if important {
                format!("{value} !important")
            } else {
                value
            },
        ));
    }
    if !stored.is_empty() {
        ctx.theme_state().layout_styles.add_grouped(
            selector.to_string(),
            rules_group.to_string(),
            stored,
        );
    }
    Ok(())
}

/// Raw (property, value) pairs as WP_Style_Engine_CSS_Declarations keeps them.
pub fn declarations_from(pairs: Vec<(&str, Value)>) -> Declarations {
    Declarations(
        pairs
            .into_iter()
            .map(|(property, value)| (property.as_bytes().to_vec(), value))
            .collect(),
    )
}

/// Options for a single CSS declaration (WP_Style_Engine_CSS_Declarations).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DeclarationOptions {
    pub important: bool,
}

impl DeclarationOptions {
    fn is_empty(&self) -> bool {
        !self.important
    }
}

/// style-engine/class-wp-style-engine-css-declarations.php:
/// WP_Style_Engine_CSS_Declarations.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CssDeclarations {
    declarations: Vec<(Vec<u8>, Vec<u8>)>,
    declaration_options: Vec<(Vec<u8>, DeclarationOptions)>,
}

impl CssDeclarations {
    /// WP_Style_Engine_CSS_Declarations::__construct.
    pub fn new<C: ProtocolContext>(
        ctx: &mut C,
        declarations: &[(Vec<u8>, Value)],
    ) -> Result<Self, ThemeError> {
        let mut obj = Self::default();
        obj.add_declarations(ctx, declarations)?;
        Ok(obj)
    }

    /// WP_Style_Engine_CSS_Declarations::sanitize_property.
    pub fn sanitize_property<C: ProtocolContext>(
        ctx: &mut C,
        property: &[u8],
    ) -> Result<Vec<u8>, ThemeError> {
        sanitize_key(ctx, property)
    }

    /// WP_Style_Engine_CSS_Declarations::add_declaration.
    pub fn add_declaration<C: ProtocolContext>(
        &mut self,
        ctx: &mut C,
        property: &[u8],
        value: &Value,
        options: DeclarationOptions,
    ) -> Result<&mut Self, ThemeError> {
        let property = Self::sanitize_property(ctx, property)?;
        if property.is_empty() || property == b"0" {
            return Ok(self);
        }
        let Value::String(value) = value else {
            return Ok(self);
        };
        let value = wprs_formatting::protocols::trim(value).to_vec();
        if value.is_empty() {
            return Ok(self);
        }
        if let Some((_, existing)) = self.declarations.iter_mut().find(|(p, _)| *p == property) {
            *existing = value;
        } else {
            self.declarations.push((property.clone(), value));
        }
        if !options.is_empty() {
            if let Some((_, existing)) = self
                .declaration_options
                .iter_mut()
                .find(|(p, _)| *p == property)
            {
                *existing = options;
            } else {
                self.declaration_options.push((property, options));
            }
        } else {
            self.declaration_options.retain(|(p, _)| *p != property);
        }
        Ok(self)
    }

    /// WP_Style_Engine_CSS_Declarations::remove_declaration.
    pub fn remove_declaration(&mut self, property: &[u8]) -> &mut Self {
        self.declarations.retain(|(p, _)| p.as_slice() != property);
        self.declaration_options
            .retain(|(p, _)| p.as_slice() != property);
        self
    }

    /// WP_Style_Engine_CSS_Declarations::add_declarations.
    pub fn add_declarations<C: ProtocolContext>(
        &mut self,
        ctx: &mut C,
        declarations: &[(Vec<u8>, Value)],
    ) -> Result<&mut Self, ThemeError> {
        for (property, value) in declarations {
            self.add_declaration(ctx, property, value, DeclarationOptions::default())?;
        }
        Ok(self)
    }

    /// WP_Style_Engine_CSS_Declarations::remove_declarations.
    pub fn remove_declarations(&mut self, properties: &[&[u8]]) -> &mut Self {
        for property in properties {
            self.remove_declaration(property);
        }
        self
    }

    /// WP_Style_Engine_CSS_Declarations::get_declarations.
    pub fn get_declarations(&self) -> &[(Vec<u8>, Vec<u8>)] {
        &self.declarations
    }

    /// WP_Style_Engine_CSS_Declarations::get_declaration_options.
    pub fn get_declaration_options(&self) -> &[(Vec<u8>, DeclarationOptions)] {
        &self.declaration_options
    }

    /// WP_Style_Engine_CSS_Declarations::filter_declaration.
    pub fn filter_declaration<C: ProtocolContext>(
        ctx: &mut C,
        property: &[u8],
        value: &[u8],
        spacer: &[u8],
        options: DeclarationOptions,
    ) -> Result<Vec<u8>, ThemeError> {
        let filtered_value =
            wprs_formatting::text::strip_all_tags::<()>(&Value::String(value.to_vec()), true)
                .map_err(|_| ThemeError::Unsupported("wp_strip_all_tags in style engine".into()))?;
        if filtered_value.is_empty() {
            return Ok(Vec::new());
        }
        let filtered_declaration =
            safecss(ctx, &[property, b":", spacer, &filtered_value].concat())?;
        if options.important
            && !filtered_declaration.is_empty()
            && !filtered_declaration.contains(&b';')
        {
            return Ok([filtered_declaration, b" !important".to_vec()].concat());
        }
        Ok(filtered_declaration)
    }

    /// WP_Style_Engine_CSS_Declarations::get_declarations_string.
    pub fn get_declarations_string<C: ProtocolContext>(
        &self,
        ctx: &mut C,
        should_prettify: bool,
        indent_count: usize,
    ) -> Result<Vec<u8>, ThemeError> {
        let indent = if should_prettify {
            vec![b'\t'; indent_count]
        } else {
            Vec::new()
        };
        let suffix: &[u8] = if should_prettify && indent_count > 0 {
            b"\n"
        } else if should_prettify {
            b" "
        } else {
            b""
        };
        let spacer: &[u8] = if should_prettify { b" " } else { b"" };

        let mut out = Vec::new();
        for (property, value) in &self.declarations {
            let options = self
                .declaration_options
                .iter()
                .find(|(p, _)| p == property)
                .map_or(DeclarationOptions::default(), |(_, o)| *o);
            let filtered = Self::filter_declaration(ctx, property, value, spacer, options)?;
            if Value::String(filtered.clone()).to_bool() {
                out.extend(&indent);
                out.extend(&filtered);
                out.push(b';');
                out.extend(suffix);
            }
        }
        while out.last().is_some_and(|b| b" \t\n\r\0\x0b".contains(b)) {
            out.pop();
        }
        Ok(out)
    }

    pub fn is_empty(&self) -> bool {
        self.declarations.is_empty()
    }
}

/// Declarations argument to WP_Style_Engine_CSS_Rule::add_declarations and
/// WP_Style_Engine::store_css_rule: either a raw associative array or an
/// existing WP_Style_Engine_CSS_Declarations object.
pub enum CssDeclarationsInput<'a> {
    Raw(&'a [(Vec<u8>, Value)]),
    Object(&'a CssDeclarations),
}

impl CssDeclarationsInput<'_> {
    fn is_empty(&self) -> bool {
        match self {
            Self::Raw(items) => items.is_empty(),
            // In PHP, `! empty( $object )` is always true for an object instance.
            Self::Object(_) => false,
        }
    }
}

/// style-engine/class-wp-style-engine-css-rule.php: WP_Style_Engine_CSS_Rule.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CssRule {
    selector: Vec<u8>,
    declarations: CssDeclarations,
    rules_group: Vec<u8>,
}

impl CssRule {
    /// WP_Style_Engine_CSS_Rule::__construct.
    pub fn new<C: ProtocolContext>(
        ctx: &mut C,
        selector: Vec<u8>,
        declarations: CssDeclarationsInput<'_>,
        rules_group: Vec<u8>,
    ) -> Result<Self, ThemeError> {
        let mut rule = Self {
            selector,
            declarations: match declarations {
                CssDeclarationsInput::Object(obj) => obj.clone(),
                CssDeclarationsInput::Raw(_) => CssDeclarations::default(),
            },
            rules_group,
        };
        if let CssDeclarationsInput::Raw(raw) = declarations {
            rule.add_declarations(ctx, CssDeclarationsInput::Raw(raw))?;
        }
        Ok(rule)
    }

    /// WP_Style_Engine_CSS_Rule::set_selector.
    pub fn set_selector(&mut self, selector: Vec<u8>) -> &mut Self {
        self.selector = selector;
        self
    }

    /// WP_Style_Engine_CSS_Rule::add_declarations.
    pub fn add_declarations<C: ProtocolContext>(
        &mut self,
        ctx: &mut C,
        declarations: CssDeclarationsInput<'_>,
    ) -> Result<&mut Self, ThemeError> {
        match declarations {
            CssDeclarationsInput::Raw(raw) => {
                for (property, value) in raw {
                    self.declarations.add_declaration(
                        ctx,
                        property,
                        value,
                        DeclarationOptions::default(),
                    )?;
                }
            }
            CssDeclarationsInput::Object(obj) => {
                let opts = obj.get_declaration_options();
                for (property, value) in obj.get_declarations() {
                    let decl_opt = opts
                        .iter()
                        .find(|(p, _)| p == property)
                        .map_or(DeclarationOptions::default(), |(_, o)| *o);
                    self.declarations.add_declaration(
                        ctx,
                        property,
                        &Value::String(value.clone()),
                        decl_opt,
                    )?;
                }
            }
        }
        Ok(self)
    }

    /// WP_Style_Engine_CSS_Rule::set_rules_group.
    pub fn set_rules_group(&mut self, rules_group: Vec<u8>) -> &mut Self {
        self.rules_group = rules_group;
        self
    }

    /// WP_Style_Engine_CSS_Rule::get_rules_group.
    pub fn get_rules_group(&self) -> &[u8] {
        &self.rules_group
    }

    /// WP_Style_Engine_CSS_Rule::get_declarations.
    pub fn get_declarations(&self) -> &CssDeclarations {
        &self.declarations
    }

    /// Mutable access to declarations (matching PHP returning the object reference).
    pub fn get_declarations_mut(&mut self) -> &mut CssDeclarations {
        &mut self.declarations
    }

    /// WP_Style_Engine_CSS_Rule::get_selector.
    pub fn get_selector(&self) -> &[u8] {
        &self.selector
    }

    /// WP_Style_Engine_CSS_Rule::get_css.
    pub fn get_css<C: ProtocolContext>(
        &self,
        ctx: &mut C,
        should_prettify: bool,
        indent_count: usize,
    ) -> Result<Vec<u8>, ThemeError> {
        let rule_indent = if should_prettify {
            vec![b'\t'; indent_count]
        } else {
            Vec::new()
        };
        let nested_rule_indent = if should_prettify {
            vec![b'\t'; indent_count + 1]
        } else {
            Vec::new()
        };
        let declarations_indent = if should_prettify { indent_count + 1 } else { 0 };
        let nested_declarations_indent = if should_prettify { indent_count + 2 } else { 0 };
        let suffix: &[u8] = if should_prettify { b"\n" } else { b"" };
        let spacer: &[u8] = if should_prettify { b" " } else { b"" };

        let selector: Vec<u8> = if should_prettify {
            let parts: Vec<&[u8]> = self
                .selector
                .split(|b| *b == b',')
                .map(wprs_formatting::protocols::trim)
                .collect();
            parts.join(b",\n".as_slice())
        } else {
            self.selector.clone()
        };

        let has_rules_group = !self.rules_group.is_empty() && self.rules_group != b"0";
        let css_declarations = self.declarations.get_declarations_string(
            ctx,
            should_prettify,
            if has_rules_group {
                nested_declarations_indent
            } else {
                declarations_indent
            },
        )?;
        if css_declarations.is_empty() || css_declarations == b"0" {
            return Ok(Vec::new());
        }

        let mut out = Vec::new();
        if has_rules_group {
            out.extend(&rule_indent);
            out.extend(&self.rules_group);
            out.extend(spacer);
            out.push(b'{');
            out.extend(suffix);
            out.extend(&nested_rule_indent);
            out.extend(&selector);
            out.extend(spacer);
            out.push(b'{');
            out.extend(suffix);
            out.extend(&css_declarations);
            out.extend(suffix);
            out.extend(&nested_rule_indent);
            out.push(b'}');
            out.extend(suffix);
            out.extend(&rule_indent);
            out.push(b'}');
        } else {
            out.extend(&rule_indent);
            out.extend(&selector);
            out.extend(spacer);
            out.push(b'{');
            out.extend(suffix);
            out.extend(&css_declarations);
            out.extend(suffix);
            out.extend(&rule_indent);
            out.push(b'}');
        }
        Ok(out)
    }
}

/// style-engine/class-wp-style-engine-css-rules-store.php:
/// WP_Style_Engine_CSS_Rules_Store.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CssRulesStore {
    name: String,
    rules: Vec<(Vec<u8>, CssRule)>,
}

impl CssRulesStore {
    /// WP_Style_Engine_CSS_Rules_Store::set_name.
    pub fn set_name(&mut self, name: String) {
        self.name = name;
    }

    /// WP_Style_Engine_CSS_Rules_Store::get_name.
    pub fn get_name(&self) -> &str {
        &self.name
    }

    /// WP_Style_Engine_CSS_Rules_Store::get_all_rules.
    pub fn get_all_rules(&self) -> &[(Vec<u8>, CssRule)] {
        &self.rules
    }

    /// WP_Style_Engine_CSS_Rules_Store::add_rule.
    pub fn add_rule(&mut self, selector: &[u8], rules_group: &[u8]) -> Option<&mut CssRule> {
        let selector = if selector.is_empty() || selector == b"0" {
            b"".as_slice()
        } else {
            wprs_formatting::protocols::trim(selector)
        };
        let rules_group = if rules_group.is_empty() || rules_group == b"0" {
            b"".as_slice()
        } else {
            wprs_formatting::protocols::trim(rules_group)
        };
        if selector.is_empty() || selector == b"0" {
            return None;
        }
        let has_group = !rules_group.is_empty() && rules_group != b"0";
        let key = if has_group {
            [rules_group, b" ", selector].concat()
        } else {
            selector.to_vec()
        };
        if let Some(pos) = self.rules.iter().position(|(k, _)| *k == key) {
            return Some(&mut self.rules[pos].1);
        }
        let rule = CssRule {
            selector: selector.to_vec(),
            declarations: CssDeclarations::default(),
            rules_group: if has_group {
                rules_group.to_vec()
            } else {
                Vec::new()
            },
        };
        self.rules.push((key, rule));
        self.rules.last_mut().map(|(_, r)| r)
    }

    /// WP_Style_Engine_CSS_Rules_Store::remove_rule.
    pub fn remove_rule(&mut self, selector: &[u8]) {
        self.rules.retain(|(k, _)| k.as_slice() != selector);
    }
}

/// Per-request registry of WP_Style_Engine_CSS_Rules_Store instances
/// (replaces WP_Style_Engine_CSS_Rules_Store::$stores).
#[derive(Debug, Default, Clone)]
pub struct StyleEngineStores {
    stores: Vec<(String, CssRulesStore)>,
}

impl StyleEngineStores {
    /// WP_Style_Engine_CSS_Rules_Store::get_store / WP_Style_Engine::get_store.
    pub fn get_store(&mut self, store_name: &str) -> Option<&mut CssRulesStore> {
        if store_name.is_empty() || store_name == "0" {
            return None;
        }
        if let Some(pos) = self.stores.iter().position(|(n, _)| n == store_name) {
            return Some(&mut self.stores[pos].1);
        }
        let mut store = CssRulesStore::default();
        store.set_name(store_name.to_string());
        self.stores.push((store_name.to_string(), store));
        self.stores.last_mut().map(|(_, s)| s)
    }

    /// WP_Style_Engine_CSS_Rules_Store::get_stores.
    pub fn get_stores(&self) -> &[(String, CssRulesStore)] {
        &self.stores
    }

    /// WP_Style_Engine_CSS_Rules_Store::remove_all_stores.
    pub fn remove_all_stores(&mut self) {
        self.stores.clear();
    }
}

/// Request-scoped WP_Style_Engine_CSS_Rules_Store::get_store / WP_Style_Engine::get_store.
pub fn get_store<'a, C: ThemeContext>(
    ctx: &'a mut C,
    store_name: &str,
) -> Option<&'a mut CssRulesStore> {
    ctx.theme_state()
        .features
        .get_mut::<StyleEngineStores>()
        .get_store(store_name)
}

/// Request-scoped WP_Style_Engine_CSS_Rules_Store::remove_all_stores.
pub fn remove_all_stores<C: ThemeContext>(ctx: &mut C) {
    ctx.theme_state()
        .features
        .get_mut::<StyleEngineStores>()
        .remove_all_stores();
}

/// Options for WP_Style_Engine_Processor::get_css.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ProcessorOptions {
    pub optimize: bool,
    pub prettify: bool,
}

type RuleIdentity = (
    BTreeMap<Vec<u8>, Vec<u8>>,
    BTreeMap<Vec<u8>, DeclarationOptions>,
);

/// style-engine/class-wp-style-engine-processor.php: WP_Style_Engine_Processor.
#[derive(Debug, Default, Clone)]
pub struct StyleEngineProcessor {
    stores: Vec<(String, CssRulesStore)>,
    css_rules: Vec<(Vec<u8>, CssRule)>,
}

impl StyleEngineProcessor {
    /// WP_Style_Engine_Processor::add_store.
    pub fn add_store(&mut self, store: CssRulesStore) -> &mut Self {
        let name = store.get_name().to_string();
        if let Some((_, existing)) = self.stores.iter_mut().find(|(n, _)| *n == name) {
            *existing = store;
        } else {
            self.stores.push((name, store));
        }
        self
    }

    /// WP_Style_Engine_Processor::add_rules.
    pub fn add_rules<C: ProtocolContext>(
        &mut self,
        ctx: &mut C,
        css_rules: Vec<CssRule>,
    ) -> Result<&mut Self, ThemeError> {
        for rule in css_rules {
            let selector = rule.get_selector();
            let rules_group = rule.get_rules_group();
            let has_group = !rules_group.is_empty() && rules_group != b"0";
            let key = if has_group {
                [rules_group, b" ", selector].concat()
            } else {
                selector.to_vec()
            };
            if let Some((_, existing)) = self.css_rules.iter_mut().find(|(k, _)| *k == key) {
                existing
                    .add_declarations(ctx, CssDeclarationsInput::Object(rule.get_declarations()))?;
            } else {
                self.css_rules.push((key, rule));
            }
        }
        Ok(self)
    }

    /// WP_Style_Engine_Processor::combine_rules_selectors.
    fn combine_rules_selectors(&mut self) {
        let mut selectors_id: Vec<(Vec<u8>, RuleIdentity)> = Vec::new();
        for (_, rule) in &self.css_rules {
            let decls: BTreeMap<Vec<u8>, Vec<u8>> = rule
                .get_declarations()
                .get_declarations()
                .iter()
                .cloned()
                .collect();
            let opts: BTreeMap<Vec<u8>, DeclarationOptions> = rule
                .get_declarations()
                .get_declaration_options()
                .iter()
                .cloned()
                .collect();
            let sel = rule.get_selector().to_vec();
            let identity = (decls, opts);
            if let Some((_, existing)) = selectors_id.iter_mut().find(|(s, _)| *s == sel) {
                *existing = identity;
            } else {
                selectors_id.push((sel, identity));
            }
        }

        let snapshot = selectors_id.clone();
        for (selector, identity) in snapshot {
            let duplicates: Vec<Vec<u8>> = selectors_id
                .iter()
                .filter(|(_, id)| *id == identity)
                .map(|(s, _)| s.clone())
                .collect();
            if duplicates.len() <= 1 {
                continue;
            }
            let Some(declarations) = self
                .css_rules
                .iter()
                .find(|(k, _)| *k == selector)
                .map(|(_, r)| r.get_declarations().clone())
            else {
                continue;
            };
            for key in &duplicates {
                selectors_id.retain(|(s, _)| s != key);
                self.css_rules.retain(|(k, _)| k != key);
            }
            let combined: Vec<u8> = duplicates.join(&b',');
            let new_rule = CssRule {
                selector: combined.clone(),
                declarations,
                rules_group: Vec::new(),
            };
            if let Some((_, existing)) = self.css_rules.iter_mut().find(|(k, _)| *k == combined) {
                *existing = new_rule;
            } else {
                self.css_rules.push((combined, new_rule));
            }
        }
    }

    /// WP_Style_Engine_Processor::get_css.
    pub fn get_css<C: ProtocolContext>(
        &mut self,
        ctx: &mut C,
        options: ProcessorOptions,
    ) -> Result<Vec<u8>, ThemeError> {
        let store_rules: Vec<CssRule> = self
            .stores
            .iter()
            .flat_map(|(_, store)| store.get_all_rules().iter().map(|(_, r)| r.clone()))
            .collect();
        self.add_rules(ctx, store_rules)?;

        if options.optimize {
            self.combine_rules_selectors();
        }

        let mut css = Vec::new();
        for (_, rule) in &self.css_rules {
            css.extend(rule.get_css(ctx, options.prettify, 0)?);
            if options.prettify {
                css.push(b'\n');
            }
        }
        Ok(css)
    }
}

/// WP_Style_Engine::store_css_rule.
pub fn store_css_rule<C: ProtocolContext>(
    ctx: &mut C,
    stores: &mut StyleEngineStores,
    store_name: &str,
    css_selector: &[u8],
    css_declarations: CssDeclarationsInput<'_>,
    rules_group: &[u8],
) -> Result<(), ThemeError> {
    if store_name.is_empty()
        || store_name == "0"
        || css_selector.is_empty()
        || css_selector == b"0"
        || css_declarations.is_empty()
    {
        return Ok(());
    }
    if let Some(store) = stores.get_store(store_name)
        && let Some(rule) = store.add_rule(css_selector, rules_group)
    {
        rule.add_declarations(ctx, css_declarations)?;
    }
    Ok(())
}

/// WP_Style_Engine::compile_css.
pub fn compile_css<C: ProtocolContext>(
    ctx: &mut C,
    css_declarations: &[(Vec<u8>, Value)],
    css_selector: Option<&[u8]>,
) -> Result<Vec<u8>, ThemeError> {
    if css_declarations.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(selector) = css_selector.filter(|s| !s.is_empty() && *s != b"0") {
        let rule = CssRule::new(
            ctx,
            selector.to_vec(),
            CssDeclarationsInput::Raw(css_declarations),
            Vec::new(),
        )?;
        return rule.get_css(ctx, false, 0);
    }
    let decls = CssDeclarations::new(ctx, css_declarations)?;
    decls.get_declarations_string(ctx, false, 0)
}

/// WP_Style_Engine::compile_stylesheet_from_css_rules.
pub fn compile_stylesheet_from_css_rules<C: ProtocolContext>(
    ctx: &mut C,
    css_rules: Vec<CssRule>,
    options: ProcessorOptions,
) -> Result<Vec<u8>, ThemeError> {
    let mut processor = StyleEngineProcessor::default();
    processor.add_rules(ctx, css_rules)?;
    processor.get_css(ctx, options)
}

/// Options for wp_style_engine_get_styles.
#[derive(Debug, Default, Clone, Copy)]
pub struct GetStylesOptions<'a> {
    pub selector: Option<&'a [u8]>,
    pub context: Option<&'a str>,
    pub convert_vars_to_classnames: bool,
}

/// Return value of wp_style_engine_get_styles (after array_filter).
#[derive(Debug, Default)]
pub struct StyleEngineOutput {
    pub css: Option<Vec<u8>>,
    pub declarations: Option<Declarations>,
    pub classnames: Option<Vec<u8>>,
}

/// style-engine.php::wp_style_engine_get_styles.
pub fn wp_style_engine_get_styles<C: ProtocolContext>(
    ctx: &mut C,
    stores: &mut StyleEngineStores,
    block_styles: &Value,
    options: &GetStylesOptions<'_>,
) -> Result<StyleEngineOutput, ThemeError> {
    let parsed = parse_block_styles(block_styles, options.convert_vars_to_classnames)?;
    let mut out = StyleEngineOutput::default();

    if !parsed.declarations.0.is_empty() {
        let css = compile_css(ctx, &parsed.declarations.0, options.selector)?;
        if !css.is_empty() && css != b"0" {
            out.css = Some(css);
        }
        if let Some(context) = options.context.filter(|c| !c.is_empty() && *c != "0") {
            let selector = options.selector.unwrap_or_default();
            store_css_rule(
                ctx,
                stores,
                context,
                selector,
                CssDeclarationsInput::Raw(&parsed.declarations.0),
                b"",
            )?;
        }
        out.declarations = Some(parsed.declarations);
    }

    if !parsed.classnames.is_empty() {
        let mut unique: Vec<Vec<u8>> = Vec::new();
        for class in parsed.classnames {
            if !unique.contains(&class) {
                unique.push(class);
            }
        }
        let joined = unique.join(&b' ');
        if !joined.is_empty() && joined != b"0" {
            out.classnames = Some(joined);
        }
    }

    Ok(out)
}

/// Input rule for wp_style_engine_get_stylesheet_from_css_rules.
pub struct CssRuleInput<'a> {
    pub selector: &'a [u8],
    pub declarations: CssDeclarationsInput<'a>,
    pub rules_group: &'a [u8],
}

/// Options for wp_style_engine_get_stylesheet_from_css_rules.
#[derive(Debug, Default, Clone, Copy)]
pub struct StylesheetOptions<'a> {
    pub context: Option<&'a str>,
    pub processor: ProcessorOptions,
}

/// style-engine.php::wp_style_engine_get_stylesheet_from_css_rules.
pub fn wp_style_engine_get_stylesheet_from_css_rules<C: ProtocolContext>(
    ctx: &mut C,
    stores: &mut StyleEngineStores,
    css_rules: &[CssRuleInput<'_>],
    options: &StylesheetOptions<'_>,
) -> Result<Vec<u8>, ThemeError> {
    if css_rules.is_empty() {
        return Ok(Vec::new());
    }
    let mut rule_objects = Vec::new();
    for css_rule in css_rules {
        if css_rule.selector.is_empty()
            || css_rule.selector == b"0"
            || css_rule.declarations.is_empty()
        {
            continue;
        }
        if let Some(context) = options.context.filter(|c| !c.is_empty() && *c != "0") {
            store_css_rule(
                ctx,
                stores,
                context,
                css_rule.selector,
                match &css_rule.declarations {
                    CssDeclarationsInput::Raw(r) => CssDeclarationsInput::Raw(r),
                    CssDeclarationsInput::Object(o) => CssDeclarationsInput::Object(o),
                },
                css_rule.rules_group,
            )?;
        }
        rule_objects.push(CssRule::new(
            ctx,
            css_rule.selector.to_vec(),
            match &css_rule.declarations {
                CssDeclarationsInput::Raw(r) => CssDeclarationsInput::Raw(r),
                CssDeclarationsInput::Object(o) => CssDeclarationsInput::Object(o),
            },
            css_rule.rules_group.to_vec(),
        )?);
    }
    if rule_objects.is_empty() {
        return Ok(Vec::new());
    }
    compile_stylesheet_from_css_rules(ctx, rule_objects, options.processor)
}

/// style-engine.php::wp_style_engine_get_stylesheet_from_context.
pub fn wp_style_engine_get_stylesheet_from_context<C: ProtocolContext>(
    ctx: &mut C,
    stores: &mut StyleEngineStores,
    context: &str,
    options: ProcessorOptions,
) -> Result<Vec<u8>, ThemeError> {
    let Some(store) = stores.get_store(context) else {
        return Ok(Vec::new());
    };
    let rules: Vec<CssRule> = store
        .get_all_rules()
        .iter()
        .map(|(_, r)| r.clone())
        .collect();
    compile_stylesheet_from_css_rules(ctx, rules, options)
}

#[cfg(test)]
mod wp72_tests {
    use super::*;
    use wprs_php::Value;

    #[test]
    fn parses_text_shadow_preset_and_custom() {
        let preset_input = Value::from_json(serde_json::json!({
            "typography": { "textShadow": "var:preset|text-shadow|light" }
        }));
        let with_classes = parse_block_styles(&preset_input, true).unwrap();
        assert_eq!(
            with_classes.classnames,
            vec![b"has-light-text-shadow".to_vec()]
        );
        assert!(with_classes.declarations.0.is_empty());

        let with_vars = parse_block_styles(&preset_input, false).unwrap();
        assert_eq!(
            with_vars.declarations.get(b"text-shadow"),
            Some(&Value::String(
                b"var(--wp--preset--text-shadow--light)".to_vec()
            ))
        );

        let custom_input = Value::from_json(serde_json::json!({
            "typography": { "textShadow": "2px 2px 4px rgba(0, 0, 0, 0.4)" }
        }));
        let custom = parse_block_styles(&custom_input, true).unwrap();
        assert!(custom.classnames.is_empty());
        assert_eq!(
            custom.declarations.get(b"text-shadow"),
            Some(&Value::String(b"2px 2px 4px rgba(0, 0, 0, 0.4)".to_vec()))
        );
    }

    #[test]
    fn parses_background_clip_declarations() {
        let text_clip = Value::from_json(serde_json::json!({
            "background": { "backgroundClip": "text" }
        }));
        let parsed = parse_block_styles(&text_clip, false).unwrap();
        assert_eq!(
            parsed.declarations.get(b"background-clip"),
            Some(&Value::String(b"text".to_vec()))
        );
        assert_eq!(
            parsed.declarations.get(b"-webkit-background-clip"),
            Some(&Value::String(b"text".to_vec()))
        );
        assert_eq!(
            parsed.declarations.get(b"-webkit-text-fill-color"),
            Some(&Value::String(b"transparent".to_vec()))
        );

        let box_clip = Value::from_json(serde_json::json!({
            "background": { "backgroundClip": "border-box" }
        }));
        let parsed_box = parse_block_styles(&box_clip, false).unwrap();
        assert_eq!(
            parsed_box.declarations.get(b"background-clip"),
            Some(&Value::String(b"border-box".to_vec()))
        );
        assert_eq!(
            parsed_box.declarations.get(b"-webkit-background-clip"),
            None
        );
        assert_eq!(
            parsed_box.declarations.get(b"-webkit-text-fill-color"),
            Some(&Value::String(b"currentColor".to_vec()))
        );

        let invalid = Value::from_json(serde_json::json!({
            "background": { "backgroundClip": "invalid-box" }
        }));
        assert!(
            parse_block_styles(&invalid, false)
                .unwrap()
                .declarations
                .0
                .is_empty()
        );
    }
}
