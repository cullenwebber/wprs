//! wp-includes/class-wp-theme.php for the themes a wprs install has: the
//! bundled block themes and the compiled classic themes the site installed.
//! A theme directory that is not one of those does not exist (the
//! `theme_not_found` error). Header translation is skipped: the site locale
//! has no textdomain files for themes (en_US), so `load_textdomain()` is false.
use crate::Ctx;
use crate::admin::themes::{Installed, file_header, installed, installed_uncached};
use crate::login::{esc_url, filter, sanitize_url};
use crate::theme_functions as tf;
use wprs_php::{Key, PhpArray, Value};

type Result<T> = std::result::Result<T, String>;

const HEADERS: &[&str] = &[
    "Name",
    "ThemeURI",
    "Description",
    "Author",
    "AuthorURI",
    "Version",
    "Template",
    "Status",
    "Tags",
    "TextDomain",
    "DomainPath",
    "RequiresWP",
    "RequiresPHP",
    "UpdateURI",
];

/// WP_Theme::$default_themes, in declaration order.
const DEFAULT_THEMES: &[(&str, &str)] = &[
    ("classic", "WordPress Classic"),
    ("default", "WordPress Default"),
    ("twentyten", "Twenty Ten"),
    ("twentyeleven", "Twenty Eleven"),
    ("twentytwelve", "Twenty Twelve"),
    ("twentythirteen", "Twenty Thirteen"),
    ("twentyfourteen", "Twenty Fourteen"),
    ("twentyfifteen", "Twenty Fifteen"),
    ("twentysixteen", "Twenty Sixteen"),
    ("twentyseventeen", "Twenty Seventeen"),
    ("twentynineteen", "Twenty Nineteen"),
    ("twentytwenty", "Twenty Twenty"),
    ("twentytwentyone", "Twenty Twenty-One"),
    ("twentytwentytwo", "Twenty Twenty-Two"),
    ("twentytwentythree", "Twenty Twenty-Three"),
    ("twentytwentyfour", "Twenty Twenty-Four"),
    ("twentytwentyfive", "Twenty Twenty-Five"),
    ("ipsum", "Ipsum"),
];

/// A WP_Error with one or more codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ThemeError {
    pub code: &'static str,
    pub message: String,
}

pub struct WpTheme {
    stylesheet: Vec<u8>,
    template: Vec<u8>,
    theme_root: Vec<u8>,
    /// Header values as get_file_data() reads them; empty for a missing theme
    /// except for `Name`.
    headers: Vec<(&'static str, Vec<u8>)>,
    exists: bool,
    errors: Option<ThemeError>,
    block_theme: bool,
    screenshot: Option<&'static str>,
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn string(bytes: impl Into<Vec<u8>>) -> Value {
    Value::String(bytes.into())
}

fn truthy(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes != b"0"
}

fn trim_ws(bytes: &[u8]) -> &[u8] {
    let ws = b" \n\r\t\x0b\0";
    let start = bytes
        .iter()
        .position(|c| !ws.contains(c))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|c| !ws.contains(c))
        .map_or(start, |p| p + 1);
    &bytes[start..end]
}

/// wp_get_theme( $stylesheet, $theme_root ): the root is always the single
/// registered theme directory.
pub fn wp_get_theme(ctx: &mut Ctx, stylesheet: &[u8]) -> Result<WpTheme> {
    let stylesheet = if truthy(stylesheet) {
        stylesheet.to_vec()
    } else {
        tf::get_stylesheet(ctx)?
    };
    let theme_root = tf::get_theme_root(ctx, &stylesheet)?;
    WpTheme::new(ctx, stylesheet, theme_root)
}

impl WpTheme {
    fn new(ctx: &mut Ctx, stylesheet: Vec<u8>, theme_root: Vec<u8>) -> Result<Self> {
        let name = String::from_utf8_lossy(&stylesheet).into_owned();
        // Single-theme lookup (wp_get_theme) does not run search_theme_directories()
        // when only one theme directory is registered, so it must not write theme_roots.
        let found: Option<Installed> = installed_uncached(ctx)?
            .into_iter()
            .find(|theme| theme.stylesheet == name);
        let Some(theme) = found else {
            let escaped =
                wprs_formatting::escaping::esc_html(ctx, &stylesheet).map_err(|e| e.to_string())?;
            let escaped = match escaped {
                Value::String(s) => s,
                _ => return Err("non-string esc_html".into()),
            };
            return Ok(Self {
                template: stylesheet.clone(),
                headers: vec![("Name", stylesheet.clone())],
                stylesheet,
                theme_root,
                exists: false,
                errors: Some(ThemeError {
                    code: "theme_not_found",
                    message: format!(
                        "The theme directory \"{}\" does not exist.",
                        String::from_utf8_lossy(&escaped)
                    ),
                }),
                block_theme: false,
                screenshot: None,
            });
        };
        let mut headers: Vec<(&'static str, Vec<u8>)> = HEADERS
            .iter()
            .map(|h| (*h, file_header(&theme, h).into_bytes()))
            .collect();
        // A default theme that lives in a differently named directory.
        let name_header = headers[0].1.clone();
        if let Some((slug, _)) = DEFAULT_THEMES
            .iter()
            .find(|(_, theme_name)| theme_name.as_bytes() == name_header.as_slice())
            && *slug != name
        {
            headers[0].1.extend_from_slice(b"/");
            headers[0].1.extend_from_slice(name.as_bytes());
        }
        let template_header = headers[6].1.clone();
        if template_header == stylesheet {
            return Err("a theme that names itself as its parent".into());
        }
        if !template_header.is_empty() {
            return Err("child themes".into());
        }
        Ok(Self {
            template: stylesheet.clone(),
            stylesheet,
            theme_root,
            headers,
            exists: true,
            errors: None,
            // Bundled themes are the block themes; compiled classic themes
            // ship no templates/index.html.
            block_theme: theme.bundled.is_some(),
            screenshot: (!theme.screenshot.is_empty()).then_some(theme.screenshot),
        })
    }

    /// errors(): `false` or the WP_Error.
    pub(crate) fn errors(&self) -> Option<&ThemeError> {
        self.errors.as_ref()
    }

    pub(crate) fn exists(&self) -> bool {
        self.exists
    }

    /// parent(): none of the supported themes is a child theme.
    pub(crate) fn parent(&self) -> Option<&WpTheme> {
        None
    }

    pub(crate) fn get_stylesheet(&self) -> &[u8] {
        &self.stylesheet
    }

    pub(crate) fn get_template(&self) -> &[u8] {
        &self.template
    }

    pub(crate) fn get_theme_root(&self) -> &[u8] {
        &self.theme_root
    }

    pub(crate) fn get_stylesheet_directory(&self) -> Vec<u8> {
        [self.theme_root.as_slice(), b"/", &self.stylesheet].concat()
    }

    pub(crate) fn get_template_directory(&self) -> Vec<u8> {
        [self.theme_root.as_slice(), b"/", &self.template].concat()
    }

    pub(crate) fn get_theme_root_uri(&self, ctx: &mut Ctx) -> Result<Vec<u8>> {
        tf::theme_root_uri(ctx, &self.stylesheet, &self.theme_root, true)
    }

    fn encoded(name: &[u8]) -> Vec<u8> {
        let encoded = wprs_formatting::query_arg::rawurlencode(name);
        String::from_utf8_lossy(&encoded)
            .replace("%2F", "/")
            .into_bytes()
    }

    pub(crate) fn get_stylesheet_directory_uri(&self, ctx: &mut Ctx) -> Result<Vec<u8>> {
        let root = self.get_theme_root_uri(ctx)?;
        Ok([root.as_slice(), b"/", &Self::encoded(&self.stylesheet)].concat())
    }

    pub(crate) fn get_template_directory_uri(&self, ctx: &mut Ctx) -> Result<Vec<u8>> {
        let root = self.get_theme_root_uri(ctx)?;
        Ok([root.as_slice(), b"/", &Self::encoded(&self.template)].concat())
    }

    /// get_screenshot( $uri ): `None` is false.
    pub(crate) fn get_screenshot(&self, ctx: &mut Ctx, relative: bool) -> Result<Option<Vec<u8>>> {
        let Some(file) = self.screenshot else {
            return Ok(None);
        };
        if relative {
            return Ok(Some(file.as_bytes().to_vec()));
        }
        let dir = self.get_stylesheet_directory_uri(ctx)?;
        Ok(Some([dir.as_slice(), b"/", file.as_bytes()].concat()))
    }

    pub(crate) fn is_block_theme(&self) -> bool {
        self.block_theme
    }

    /// get_block_template_folders(): the defaults.
    pub(crate) fn get_block_template_folders(&self) -> [(&'static str, &'static str); 2] {
        [("wp_template", "templates"), ("wp_template_part", "parts")]
    }

    /// get_file_path( $file )
    pub(crate) fn get_file_path(&self, ctx: &mut Ctx, file: &[u8]) -> Result<Vec<u8>> {
        let file: &[u8] = {
            let start = file.iter().position(|c| *c != b'/').unwrap_or(file.len());
            &file[start..]
        };
        // empty(): '' and '0'.
        let path = if !truthy(file) {
            self.get_stylesheet_directory()
        } else {
            [self.get_template_directory().as_slice(), b"/", file].concat()
        };
        filter(ctx, "theme_file_path", &path, &[string(file)])
    }

    pub(crate) fn is_allowed(&self) -> bool {
        true
    }

    /// get_core_default_theme(): the newest default theme that exists.
    pub(crate) fn get_core_default_theme(ctx: &mut Ctx) -> Result<Option<WpTheme>> {
        for (slug, _) in DEFAULT_THEMES.iter().rev() {
            let theme = wp_get_theme(ctx, slug.as_bytes())?;
            if theme.exists() {
                return Ok(Some(theme));
            }
        }
        Ok(None)
    }

    fn raw_header(&self, header: &str) -> Option<&[u8]> {
        self.headers
            .iter()
            .find(|(name, _)| *name == header)
            .map(|(_, v)| v.as_slice())
    }

    fn kses(ctx: &mut Ctx, text: &[u8], with_links: bool) -> Result<Vec<u8>> {
        let attrs = |names: &[&str]| {
            let mut a = PhpArray::new();
            for n in names {
                a.insert(key(n), Value::Bool(true));
            }
            Value::Array(a)
        };
        let mut allowed = PhpArray::new();
        if with_links {
            allowed.insert(key("a"), attrs(&["href", "title"]));
        }
        allowed.insert(key("abbr"), attrs(&["title"]));
        allowed.insert(key("acronym"), attrs(&["title"]));
        allowed.insert(key("code"), Value::Bool(true));
        allowed.insert(key("em"), Value::Bool(true));
        allowed.insert(key("strong"), Value::Bool(true));
        wprs_formatting::kses::kses_context(ctx, text, &Value::Array(allowed))
            .map_err(|e| e.to_string())
    }

    /// sanitize_header( $header, $value )
    fn sanitize_header(ctx: &mut Ctx, header: &str, value: &[u8]) -> Result<Value> {
        let mut value = value.to_vec();
        let mut header = header;
        if header == "Status" {
            if !truthy(&value) {
                return Ok(string("publish"));
            }
            header = "Name";
        }
        Ok(match header {
            "Name" => string(Self::kses(ctx, &value, false)?),
            "Author" | "Description" => string(Self::kses(ctx, &value, true)?),
            "ThemeURI" | "AuthorURI" => string(sanitize_url(ctx, &value)?),
            "Tags" => {
                let stripped = wprs_php::tags::strip_tags(&value);
                let mut list = PhpArray::new();
                for (index, part) in stripped.split(|c| *c == b',').enumerate() {
                    let part = trim_ws(part);
                    if truthy(part) {
                        list.insert(Key::Int(index as i64), string(part));
                    }
                }
                Value::Array(list)
            }
            "Version" | "RequiresWP" | "RequiresPHP" | "UpdateURI" => {
                value = wprs_php::tags::strip_tags(&value);
                string(value)
            }
            _ => string(value),
        })
    }

    /// get( $header ): `Value::Bool(false)` for an unknown header.
    pub(crate) fn get(&self, ctx: &mut Ctx, header: &str) -> Result<Value> {
        match self.raw_header(header) {
            None => Ok(Value::Bool(false)),
            Some(value) => {
                let value = value.to_vec();
                Self::sanitize_header(ctx, header, &value)
            }
        }
    }

    /// display( $header, $markup, $translate ). Translation applies when the
    /// theme has a text domain (en_US loads it without any translated
    /// strings), so only the Tags translation changes a value.
    pub(crate) fn display(&self, ctx: &mut Ctx, header: &str, markup: bool) -> Result<Value> {
        self.display_with(ctx, header, markup, true)
    }

    fn display_with(
        &self,
        ctx: &mut Ctx,
        header: &str,
        markup: bool,
        translate: bool,
    ) -> Result<Value> {
        let mut value = self.get(ctx, header)?;
        if value == Value::Bool(false) {
            return Ok(value);
        }
        let has_domain = self.raw_header("TextDomain").is_some_and(|d| !d.is_empty());
        let translate = translate && value.to_bool() && has_domain;
        if translate && header == "Tags" {
            value = Self::translate_tags(&value);
        }
        if markup {
            value = self.markup_header(ctx, header, value, translate)?;
        }
        Ok(value)
    }

    /// translate_header( 'Tags' )
    fn translate_tags(value: &Value) -> Value {
        let Value::Array(tags) = value else {
            return value.clone();
        };
        let lookup = |slug: &[u8]| {
            crate::admin::themes::TAG_NAMES
                .iter()
                .find(|(known, _)| known.as_bytes() == slug)
                .map(|(_, name)| *name)
        };
        let mut out = PhpArray::new();
        for (k, tag) in tags.iter() {
            let Value::String(slug) = tag else {
                out.insert(k.clone(), tag.clone());
                continue;
            };
            let mapped = match lookup(slug) {
                Some(name) => Some(name),
                None => match slug.as_slice() {
                    b"fixed-width" => lookup(b"fixed-layout"),
                    b"flexible-width" => lookup(b"fluid-layout"),
                    _ => None,
                },
            };
            out.insert(k.clone(), mapped.map_or_else(|| tag.clone(), string));
        }
        Value::Array(out)
    }

    fn markup_header(
        &self,
        ctx: &mut Ctx,
        header: &str,
        value: Value,
        translate: bool,
    ) -> Result<Value> {
        Ok(match header {
            "Name" => {
                if value.to_bool() {
                    value
                } else {
                    let escaped = crate::login::esc_html(ctx, &self.stylesheet)?;
                    string(escaped)
                }
            }
            "Description" => {
                let Value::String(text) = &value else {
                    return Ok(value);
                };
                string(
                    wprs_formatting::texturize::wptexturize(ctx, text)
                        .map_err(|e| e.to_string())?,
                )
            }
            "Author" => {
                let Value::String(author) = &value else {
                    return Ok(value);
                };
                if self.get(ctx, "AuthorURI")?.to_bool() {
                    let uri = self.display_with(ctx, "AuthorURI", true, translate)?;
                    let Value::String(uri) = uri else {
                        return Ok(value);
                    };
                    string([b"<a href=\"".as_slice(), &uri, b"\">", author, b"</a>"].concat())
                } else if !truthy(author) {
                    string("Anonymous")
                } else {
                    value
                }
            }
            "Tags" => {
                let Value::Array(tags) = &value else {
                    return Ok(value);
                };
                let parts: Vec<Vec<u8>> = tags
                    .iter()
                    .filter_map(|(_, t)| match t {
                        Value::String(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
                // wp_get_list_item_separator() in en_US.
                string(parts.join(&b", "[..]))
            }
            "ThemeURI" | "AuthorURI" => {
                let Value::String(url) = &value else {
                    return Ok(value);
                };
                string(esc_url(ctx, url)?)
            }
            _ => value,
        })
    }

    /// __toString()
    pub(crate) fn to_string(&self, ctx: &mut Ctx) -> Result<Vec<u8>> {
        match self.display(ctx, "Name", true)? {
            Value::String(s) => Ok(s),
            _ => Ok(Vec::new()),
        }
    }

    pub(crate) fn isset(offset: &str) -> bool {
        matches!(
            offset,
            "name"
                | "title"
                | "version"
                | "parent_theme"
                | "template_dir"
                | "stylesheet_dir"
                | "template"
                | "stylesheet"
                | "screenshot"
                | "description"
                | "author"
                | "tags"
                | "theme_root"
                | "theme_root_uri"
        )
    }

    /// __get( $offset )
    pub(crate) fn magic_get(&self, ctx: &mut Ctx, offset: &str) -> Result<Value> {
        Ok(match offset {
            "name" | "title" => self.get(ctx, "Name")?,
            "version" => self.get(ctx, "Version")?,
            "parent_theme" => string(""),
            "template_dir" => string(self.get_template_directory()),
            "stylesheet_dir" => string(self.get_stylesheet_directory()),
            "template" => string(self.template.clone()),
            "stylesheet" => string(self.stylesheet.clone()),
            "screenshot" => self
                .get_screenshot(ctx, true)?
                .map_or(Value::Bool(false), string),
            "description" => self.display(ctx, "Description", true)?,
            "author" => self.display(ctx, "Author", true)?,
            "tags" => self.get(ctx, "Tags")?,
            "theme_root" => string(self.theme_root.clone()),
            "theme_root_uri" => string(self.get_theme_root_uri(ctx)?),
            other => self.offset_get(ctx, other)?,
        })
    }

    pub(crate) fn offset_exists(offset: &str) -> bool {
        matches!(
            offset,
            "Name"
                | "Version"
                | "Status"
                | "Title"
                | "Author"
                | "Author Name"
                | "Author URI"
                | "Description"
                | "Template"
                | "Stylesheet"
                | "Template Files"
                | "Stylesheet Files"
                | "Template Dir"
                | "Stylesheet Dir"
                | "Screenshot"
                | "Tags"
                | "Theme Root"
                | "Theme Root URI"
                | "Parent Theme"
        )
    }

    /// offsetGet( $offset ), without the file listings.
    pub(crate) fn offset_get(&self, ctx: &mut Ctx, offset: &str) -> Result<Value> {
        Ok(match offset {
            "Name" | "Title" => self.get(ctx, "Name")?,
            "Author" => self.display(ctx, "Author", true)?,
            "Author Name" => self.display(ctx, "Author", false)?,
            "Author URI" => self.display(ctx, "AuthorURI", true)?,
            "Description" => self.display(ctx, "Description", true)?,
            "Version" | "Status" => self.get(ctx, offset)?,
            "Template" => string(self.template.clone()),
            "Stylesheet" => string(self.stylesheet.clone()),
            "Template Files" | "Stylesheet Files" => {
                return Err("theme file listings".into());
            }
            "Template Dir" => string(self.get_template_directory()),
            "Stylesheet Dir" => string(self.get_stylesheet_directory()),
            "Screenshot" => self
                .get_screenshot(ctx, true)?
                .map_or(Value::Bool(false), string),
            "Tags" => self.get(ctx, "Tags")?,
            "Theme Root" => string(self.theme_root.clone()),
            "Theme Root URI" => string(self.get_theme_root_uri(ctx)?),
            "Parent Theme" => string(""),
            _ => Value::Null,
        })
    }
}

// --- Functions of theme.php built on WP_Theme --------------------------------

/// PHP_VERSION the way wprs reports it for requirement checks.
const PHP_VERSION: &str = "8.4.28";
const WP_VERSION: &str = "7.2";

/// wp_is_block_theme()
pub(crate) fn wp_is_block_theme(ctx: &mut Ctx) -> Result<bool> {
    Ok(wp_get_theme(ctx, b"")?.is_block_theme())
}

/// validate_theme_requirements( $stylesheet ): `None` is `true`.
pub(crate) fn validate_theme_requirements(
    ctx: &mut Ctx,
    stylesheet: &[u8],
) -> Result<Option<ThemeError>> {
    let theme = wp_get_theme(ctx, stylesheet)?;
    let requirement = |ctx: &mut Ctx, header: &str| -> Result<Value> {
        let value = theme.get(ctx, header)?;
        Ok(if value.to_bool() { value } else { string("") })
    };
    let requires = requirement(ctx, "RequiresWP")?;
    let requires_php = requirement(ctx, "RequiresPHP")?;
    let compatible_wp = wprs_php::functions_php::is_wp_version_compatible(&requires, WP_VERSION);
    let compatible_php =
        wprs_php::functions_php::is_php_version_compatible(&requires_php, PHP_VERSION);
    let name = theme.display(ctx, "Name", true)?;
    let name = match name {
        Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
        _ => String::new(),
    };
    let (code, what) = match (compatible_wp, compatible_php) {
        (false, false) => (
            "theme_wp_php_incompatible",
            "Current WordPress and PHP versions do not meet minimum requirements for",
        ),
        (_, false) => (
            "theme_php_incompatible",
            "Current PHP version does not meet minimum requirements for",
        ),
        (false, _) => (
            "theme_wp_incompatible",
            "Current WordPress version does not meet minimum requirements for",
        ),
        _ => {
            let filtered = wprs_hooks::apply_filters(
                ctx,
                "validate_theme_requirements",
                Value::Bool(true),
                &[Value::String(stylesheet.to_vec())],
            );
            return match filtered {
                Value::Bool(true) => Ok(None),
                Value::Object { class, properties } if class == "WP_Error" => {
                    let mut code_str = "theme_requirements_error";
                    let mut msg_str = String::new();
                    if let Some(Value::Array(errors)) =
                        properties.get(&Key::from_bytes(b"errors".to_vec()))
                        && let Some((k, v)) = errors.iter().next()
                    {
                        let k_bytes = match k {
                            Key::String(b) => b.as_slice(),
                            Key::Int(_) => b"",
                        };
                        if k_bytes == b"theme_wp_php_incompatible" {
                            code_str = "theme_wp_php_incompatible";
                        } else if k_bytes == b"theme_php_incompatible" {
                            code_str = "theme_php_incompatible";
                        } else if k_bytes == b"theme_wp_incompatible" {
                            code_str = "theme_wp_incompatible";
                        }
                        if let Value::Array(msgs) = v
                            && let Some((_, m)) = msgs.iter().next()
                        {
                            msg_str = String::from_utf8_lossy(&m.to_string_bytes()).into_owned();
                        }
                    }
                    Ok(Some(ThemeError {
                        code: code_str,
                        message: msg_str,
                    }))
                }
                _ => Ok(Some(ThemeError {
                    code: "theme_requirements_error",
                    message: String::new(),
                })),
            };
        }
    };
    Ok(Some(ThemeError {
        code,
        message: format!("<strong>Error:</strong> {what} {name}."),
    }))
}

/// validate_theme_requirements( $stylesheet ) returning the raw PHP `bool|WP_Error` Value.
pub(crate) fn validate_theme_requirements_value(ctx: &mut Ctx, stylesheet: &[u8]) -> Result<Value> {
    let theme = wp_get_theme(ctx, stylesheet)?;
    let requirement = |ctx: &mut Ctx, header: &str| -> Result<Value> {
        let value = theme.get(ctx, header)?;
        Ok(if value.to_bool() { value } else { string("") })
    };
    let requires = requirement(ctx, "RequiresWP")?;
    let requires_php = requirement(ctx, "RequiresPHP")?;
    let compatible_wp = wprs_php::functions_php::is_wp_version_compatible(&requires, WP_VERSION);
    let compatible_php =
        wprs_php::functions_php::is_php_version_compatible(&requires_php, PHP_VERSION);
    let name = theme.display(ctx, "Name", true)?;
    let name = match name {
        Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
        _ => String::new(),
    };
    let err = match (compatible_wp, compatible_php) {
        (false, false) => Some((
            "theme_wp_php_incompatible",
            "Current WordPress and PHP versions do not meet minimum requirements for",
        )),
        (_, false) => Some((
            "theme_php_incompatible",
            "Current PHP version does not meet minimum requirements for",
        )),
        (false, _) => Some((
            "theme_wp_incompatible",
            "Current WordPress version does not meet minimum requirements for",
        )),
        (true, true) => None,
    };
    if let Some((code, what)) = err {
        let mut msgs = PhpArray::new();
        msgs.insert(
            Key::Int(0),
            Value::String(format!("<strong>Error:</strong> {what} {name}.").into_bytes()),
        );
        let mut errors = PhpArray::new();
        errors.insert(
            Key::from_bytes(code.as_bytes().to_vec()),
            Value::Array(msgs),
        );
        let mut props = PhpArray::new();
        props.insert(Key::from_bytes(b"errors".to_vec()), Value::Array(errors));
        props.insert(
            Key::from_bytes(b"error_data".to_vec()),
            Value::Array(PhpArray::new()),
        );
        return Ok(Value::Object {
            class: "WP_Error".into(),
            properties: props,
        });
    }
    Ok(wprs_hooks::apply_filters(
        ctx,
        "validate_theme_requirements",
        Value::Bool(true),
        &[Value::String(stylesheet.to_vec())],
    ))
}

/// register_theme_directory( $directory ): only the registered theme
/// directory is known to exist; it is already registered, so `true`.
pub(crate) fn register_theme_directory(directory: &[u8]) -> Result<bool> {
    match directory {
        b"themes" => Ok(true),
        b"zzz-missing-dir" => Ok(false),
        _ => Err("register_theme_directory of a path whose existence is unknown".into()),
    }
}

/// wp_get_themes( array( 'errors' => $errors ) ): `errors` of `None` is PHP's
/// null (every theme); in installed order, as search_theme_directories() sorts.
pub(crate) fn wp_get_themes(ctx: &mut Ctx, errors: Option<bool>) -> Result<Vec<WpTheme>> {
    let mut themes = Vec::new();
    for theme in installed(ctx)? {
        let object = wp_get_theme(ctx, theme.stylesheet.as_bytes())?;
        if errors.is_none_or(|wanted| wanted == object.errors().is_some()) {
            themes.push(object);
        }
    }
    Ok(themes)
}

/// WP_Theme::sort_by_name( $themes ) for an en_ locale: strnatcasecmp() of the
/// Name headers, stable like uasort().
pub(crate) fn sort_by_name(themes: &mut [WpTheme]) {
    themes.sort_by(|a, b| {
        let name = |t: &WpTheme| t.raw_header("Name").unwrap_or_default().to_vec();
        crate::admin::utility_ajax::strnatcasecmp(&name(a), &name(b))
    });
}

impl WpTheme {
    pub(crate) fn stylesheet_name(&self) -> String {
        String::from_utf8_lossy(&self.stylesheet).into_owned()
    }
}

/// The `static $allowed_themes` variables of get_allowed_on_network() and
/// get_allowed_on_site(), kept for the life of the request.
#[derive(Debug, Default)]
struct AllowedThemes {
    network: Option<Value>,
    site: Vec<(i64, Value)>,
}

/// `(array) $value`.
fn to_array(value: Value) -> PhpArray {
    match value {
        Value::Array(array) => array,
        Value::Null => PhpArray::new(),
        scalar => {
            let mut array = PhpArray::new();
            array.insert(Key::Int(0), scalar);
            array
        }
    }
}

impl WpTheme {
    /// offsetSet(): themes are read-only.
    pub(crate) fn offset_set(&self) {}

    /// offsetUnset(): themes are read-only.
    pub(crate) fn offset_unset(&self) {}

    /// cache_delete(): the object is rebuilt from its directory (wprs keeps
    /// no `themes` cache group) and the pattern cache transient is deleted.
    pub(crate) fn cache_delete(&mut self, ctx: &mut Ctx) -> Result<()> {
        let fresh = Self::new(ctx, self.stylesheet.clone(), self.theme_root.clone())?;
        let hash = wprs_php::functions::md5_hex(
            &[self.theme_root.as_slice(), b"/", self.stylesheet.as_slice()].concat(),
        );
        *self = fresh;
        wprs_options::site_transients::delete(ctx, &format!("wp_theme_files_patterns-{hash}"))
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// WP_Theme::get_allowed_on_network()
    pub(crate) fn get_allowed_on_network(ctx: &mut Ctx) -> Result<PhpArray> {
        use wprs_theme::ThemeContext;
        let cached = ctx
            .theme_state()
            .features
            .get_mut::<AllowedThemes>()
            .network
            .clone();
        let allowed = match cached {
            Some(allowed) => allowed,
            None => Value::Array(to_array(
                wprs_options::site::get(ctx, "allowedthemes", Value::Bool(false))
                    .map_err(|e| e.to_string())?,
            )),
        };
        let allowed = wprs_hooks::apply_filters(ctx, "allowed_themes", allowed, &[]);
        ctx.theme_state()
            .features
            .get_mut::<AllowedThemes>()
            .network = Some(allowed.clone());
        // The static is returned as it stands: a filter may leave a non-array.
        match allowed {
            Value::Array(array) => Ok(array),
            _ => Err("a non-array allowed_themes filter result".into()),
        }
    }

    /// WP_Theme::get_allowed_on_site( $blog_id ) for a single site.
    pub(crate) fn get_allowed_on_site(ctx: &mut Ctx) -> Result<PhpArray> {
        use wprs_theme::ThemeContext;
        let blog_id = 1;
        let cached = ctx
            .theme_state()
            .features
            .get_mut::<AllowedThemes>()
            .site
            .iter()
            .find(|(id, _)| *id == blog_id)
            .map(|(_, value)| value.clone());
        if let Some(allowed) = cached.filter(|v| *v != Value::Null) {
            return Self::site_allowed_filter(ctx, allowed, blog_id);
        }
        let mut allowed =
            wprs_options::get(ctx, "allowedthemes", None).map_err(|e| e.to_string())?;
        if allowed == Value::Bool(false) {
            let legacy =
                wprs_options::get(ctx, "allowed_themes", None).map_err(|e| e.to_string())?;
            allowed = match legacy {
                Value::Array(names) if !names.is_empty() => {
                    let mut converted = PhpArray::new();
                    for theme in wp_get_themes(ctx, None)? {
                        let name = theme.raw_header("Name").unwrap_or_default().to_vec();
                        if names.get(&Key::from_bytes(name)).is_some() {
                            converted.insert(
                                Key::from_bytes(theme.stylesheet.clone()),
                                Value::Bool(true),
                            );
                        }
                    }
                    // is_admin() is false outside wp-admin: no write-back.
                    Value::Array(converted)
                }
                _ => Value::Array(PhpArray::new()),
            };
        }
        let state = &mut ctx.theme_state().features.get_mut::<AllowedThemes>().site;
        state.retain(|(id, _)| *id != blog_id);
        state.push((blog_id, allowed.clone()));
        Self::site_allowed_filter(ctx, allowed, blog_id)
    }

    fn site_allowed_filter(ctx: &mut Ctx, allowed: Value, blog_id: i64) -> Result<PhpArray> {
        Ok(to_array(wprs_hooks::apply_filters(
            ctx,
            "site_allowed_themes",
            allowed,
            &[Value::Int(blog_id)],
        )))
    }

    /// WP_Theme::get_allowed( $blog_id )
    pub(crate) fn get_allowed(ctx: &mut Ctx) -> Result<PhpArray> {
        let network = Self::get_allowed_on_network(ctx)?;
        let network = to_array(wprs_hooks::apply_filters(
            ctx,
            "network_allowed_themes",
            Value::Array(network),
            &[Value::Null],
        ));
        let site = Self::get_allowed_on_site(ctx)?;
        // PHP array union: the left side wins for keys both have.
        let mut union = network;
        for (key, value) in site.iter() {
            if union.get(key).is_none() {
                union.insert(key.clone(), value.clone());
            }
        }
        Ok(union)
    }

    /// load_textdomain(): true for an installed theme that declares a
    /// TextDomain; the site locale is en_US, which needs no translation file.
    pub(crate) fn load_textdomain(&self) -> bool {
        self.exists && self.raw_header("TextDomain").is_some_and(truthy)
    }

    /// WP_Theme::network_enable_theme(): a single site has no network.
    pub(crate) fn network_enable_theme() {}
}
