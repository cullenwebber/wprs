//! WordPress 7.2 Icons API: `WP_Icon_Collections_Registry`, `WP_Icons_Registry`,
//! `core` & `core-admin` inline SVG icon library, and admin menu / admin bar helpers.
//!
//! Ported from WordPress 7.2:
//! - `wp-includes/icons.php`
//! - `wp-includes/class-wp-icons-registry.php`
//! - `wp-includes/class-wp-icon-collections-registry.php`
//! - `wp-includes/assets/icon-library-manifest.php`
//! - `wp-admin/menu-header.php` (`_wp_menu_output` icon resolution)
//! - `wp-includes/admin-bar.php` (`_wp_admin_bar_icon`)

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::icons_data::BUILTIN_ICONS;

/// Properties of a registered icon collection (`WP_Icon_Collections_Registry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconCollection {
    pub slug: String,
    pub label: String,
    pub description: String,
    /// Whether the collection and its icons are exposed through the REST API / editor picker.
    /// `core` is `true`; `core-admin` is `false` (server-side admin chrome only).
    pub public: bool,
}

/// Properties of a registered icon (`WP_Icons_Registry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconDefinition {
    /// Namespaced icon name in `"collection/icon-name"` form (e.g. `"core-admin/dashboard"`).
    pub name: String,
    /// Collection slug (e.g. `"core"` or `"core-admin"`).
    pub collection: String,
    /// Human-readable label.
    pub label: String,
    /// Inline SVG markup.
    pub content: String,
    /// Optional search keywords matched alongside name and label.
    pub keywords: Vec<String>,
}

/// Rendering options for [`wp_get_icon()`] / [`IconsRegistry::render_icon()`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconRenderArgs {
    /// Width and height in pixels. `None` leaves the SVG's intrinsic dimensions untouched.
    /// Defaults to `Some(24)`.
    pub size: Option<u32>,
    /// Space-separated CSS classes to add to the `<svg>` tag.
    pub class: String,
    /// Accessible label. If non-empty, sets `role="img"` and `aria-label="..."`.
    /// If empty, sets `aria-hidden="true"` and `focusable="false"`.
    pub label: String,
}

impl Default for IconRenderArgs {
    fn default() -> Self {
        Self {
            size: Some(24),
            class: String::new(),
            label: String::new(),
        }
    }
}

/// Rendered admin sidebar menu icon parts (matching `wp-admin/menu-header.php`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuIconRendered {
    /// Inner HTML placed inside `<div class="wp-menu-image...">...</div>`.
    pub img: String,
    /// Optional inline ` style="..."` attribute (for `data:image/svg+xml;base64,...`).
    pub img_style: String,
    /// Extra CSS class suffix appended to `wp-menu-image` (leading space included).
    pub img_class: String,
}

/// Checks whether a single slug segment matches `^[a-z0-9](?:[a-z0-9_-]*[a-z0-9])?$`.
pub fn is_valid_icon_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let is_edge = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    let is_mid = |b: u8| is_edge(b) || b == b'-' || b == b'_';
    if !is_edge(bytes[0]) || !is_edge(bytes[bytes.len() - 1]) {
        return false;
    }
    bytes.iter().all(|&b| is_mid(b))
}

/// `wp_is_valid_icon_name( $icon_name )` (`@since 7.2.0`).
///
/// Checks whether `icon_name` has the form `"collection/icon-name"`.
pub fn wp_is_valid_icon_name(icon_name: &str) -> bool {
    let Some((collection, unqualified)) = icon_name.split_once('/') else {
        return false;
    };
    !unqualified.contains('/') && is_valid_icon_slug(collection) && is_valid_icon_slug(unqualified)
}

/// Registry of icon collections (`WP_Icon_Collections_Registry`).
#[derive(Debug, Clone, Default)]
pub struct IconCollectionsRegistry {
    collections: BTreeMap<String, IconCollection>,
}

impl IconCollectionsRegistry {
    /// Creates an empty collections registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a collections registry pre-populated with WordPress 7.2's default
    /// `core` (public) and `core-admin` (non-public) collections.
    pub fn with_defaults() -> Self {
        let mut reg = Self::new();
        reg.register("core", "WordPress", "Default icon collection.", true);
        reg.register(
            "core-admin",
            "WordPress Admin",
            "Icon collection used by the WordPress admin interface.",
            false,
        );
        reg
    }

    /// Registers a new icon collection. Returns `false` if the slug or label is invalid
    /// or the collection is already registered.
    pub fn register(&mut self, slug: &str, label: &str, description: &str, public: bool) -> bool {
        if !is_valid_icon_slug(slug) || label.is_empty() || self.is_registered(slug) {
            return false;
        }
        self.collections.insert(
            slug.to_owned(),
            IconCollection {
                slug: slug.to_owned(),
                label: label.to_owned(),
                description: description.to_owned(),
                public,
            },
        );
        true
    }

    /// Unregisters an icon collection by slug.
    pub fn unregister(&mut self, slug: &str) -> bool {
        self.collections.remove(slug).is_some()
    }

    /// Returns whether a collection slug is registered.
    pub fn is_registered(&self, slug: &str) -> bool {
        self.collections.contains_key(slug)
    }

    /// Returns the registered collection for `slug`.
    pub fn get_registered(&self, slug: &str) -> Option<&IconCollection> {
        self.collections.get(slug)
    }

    /// Returns all registered collections.
    pub fn get_all_registered(&self) -> Vec<&IconCollection> {
        self.collections.values().collect()
    }
}

/// Registry of inline SVG icons (`WP_Icons_Registry`).
#[derive(Debug, Clone)]
pub struct IconsRegistry {
    collections: IconCollectionsRegistry,
    icons: BTreeMap<String, IconDefinition>,
    dashicon_replacements: BTreeMap<String, String>,
}

impl Default for IconsRegistry {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl IconsRegistry {
    /// Creates an empty registry with only the given collections registry.
    pub fn with_collections(collections: IconCollectionsRegistry) -> Self {
        Self {
            collections,
            icons: BTreeMap::new(),
            dashicon_replacements: BTreeMap::new(),
        }
    }

    /// Creates a registry populated with WordPress 7.2's default `core` and
    /// `core-admin` collections, all 135 built-in SVG icons, and all Dashicon
    /// replacement mappings.
    pub fn with_defaults() -> Self {
        let mut reg = Self::with_collections(IconCollectionsRegistry::with_defaults());
        for spec in BUILTIN_ICONS {
            let keywords: Vec<String> = spec.keywords.iter().map(|s| (*s).to_owned()).collect();
            for &collection in spec.collections {
                let qualified = format!("{collection}/{}", spec.slug);
                reg.icons.insert(
                    qualified.clone(),
                    IconDefinition {
                        name: qualified,
                        collection: collection.to_owned(),
                        label: spec.label.to_owned(),
                        content: spec.svg.to_owned(),
                        keywords: keywords.clone(),
                    },
                );
                if collection == "core-admin" {
                    for &dashicon in spec.dashicons {
                        reg.dashicon_replacements
                            .insert(dashicon.to_owned(), format!("core-admin/{}", spec.slug));
                    }
                }
            }
        }
        reg
    }

    /// Registers a new icon collection on this registry.
    pub fn register_collection(
        &mut self,
        slug: &str,
        label: &str,
        description: &str,
        public: bool,
    ) -> bool {
        self.collections.register(slug, label, description, public)
    }

    /// Unregisters an icon collection and every icon registered under it.
    pub fn unregister_collection(&mut self, slug: &str) -> bool {
        if !self.collections.unregister(slug) {
            return false;
        }
        self.icons.retain(|_, icon| icon.collection != slug);
        if slug == "core-admin" {
            self.dashicon_replacements.clear();
        }
        true
    }

    /// Lists all registered icon collections.
    pub fn list_icon_collections(&self) -> Vec<&IconCollection> {
        self.collections.get_all_registered()
    }

    /// Returns a registered icon collection by slug.
    pub fn get_icon_collection(&self, slug: &str) -> Option<&IconCollection> {
        self.collections.get_registered(slug)
    }

    /// Registers a new namespaced icon (`"collection/icon-name"`).
    ///
    /// Third-party SVG content is sanitized to WordPress 7.2's allowlisted SVG tags
    /// and attributes before storing.
    pub fn register(
        &mut self,
        icon_name: &str,
        label: &str,
        content: &str,
        keywords: Vec<String>,
    ) -> bool {
        if !wp_is_valid_icon_name(icon_name) || label.is_empty() || self.is_registered(icon_name) {
            return false;
        }
        let Some((collection, _)) = icon_name.split_once('/') else {
            return false;
        };
        if !self.collections.is_registered(collection) {
            return false;
        }
        let sanitized = sanitize_icon_content(content);
        if sanitized.is_empty() {
            return false;
        }
        self.icons.insert(
            icon_name.to_owned(),
            IconDefinition {
                name: icon_name.to_owned(),
                collection: collection.to_owned(),
                label: label.to_owned(),
                content: sanitized,
                keywords,
            },
        );
        true
    }

    /// Unregisters a registered icon.
    pub fn unregister(&mut self, icon_name: &str) -> bool {
        self.icons.remove(icon_name).is_some()
    }

    /// Returns whether an icon is registered.
    pub fn is_registered(&self, icon_name: &str) -> bool {
        self.icons.contains_key(icon_name)
    }

    /// Returns the registered icon definition for `icon_name`.
    pub fn get_registered_icon(&self, icon_name: &str) -> Option<&IconDefinition> {
        self.icons.get(icon_name)
    }

    /// Returns all registered icons, optionally filtered case-insensitively by
    /// `search` against each icon's name, label, and keywords.
    pub fn get_registered_icons(&self, search: &str) -> Vec<&IconDefinition> {
        let needle = search.trim().to_ascii_lowercase();
        self.icons
            .values()
            .filter(|icon| {
                if needle.is_empty() {
                    return true;
                }
                icon.name.to_ascii_lowercase().contains(&needle)
                    || icon.label.to_ascii_lowercase().contains(&needle)
                    || icon
                        .keywords
                        .iter()
                        .any(|kw| kw.to_ascii_lowercase().contains(&needle))
            })
            .collect()
    }

    /// Lists all registered icons.
    pub fn list_icons(&self) -> Vec<&IconDefinition> {
        self.icons.values().collect()
    }

    /// Lists icons in a specific collection (e.g. `"core-admin"` or `"core"`).
    pub fn list_collection_icons(&self, collection: &str) -> Vec<&IconDefinition> {
        self.icons
            .values()
            .filter(|icon| icon.collection == collection)
            .collect()
    }

    /// `WP_Icons_Registry::get_admin_icon_name_for_dashicon( $dashicon )` (`@since 7.2.0`).
    ///
    /// Returns the `core-admin/<name>` icon that replaces `dashicon` (e.g.
    /// `"dashicons-admin-post"` -> `Some("core-admin/pin")`), or `None` if no
    /// registered replacement exists.
    pub fn get_admin_icon_name_for_dashicon(&self, dashicon: &str) -> Option<&str> {
        let replacement = self.dashicon_replacements.get(dashicon)?;
        if self.is_registered(replacement) {
            Some(replacement.as_str())
        } else {
            None
        }
    }

    /// Renders inline SVG markup for a registered icon (`wp_get_icon()`).
    pub fn render_icon(&self, name: &str, args: &IconRenderArgs) -> String {
        let Some(icon) = self.get_registered_icon(name) else {
            return String::new();
        };
        if icon.content.is_empty() {
            return String::new();
        }
        apply_svg_attributes(&icon.content, args)
    }

    /// Renders an admin bar icon wrapper (`_wp_admin_bar_icon()`).
    pub fn render_admin_bar_icon(&self, icon_name: &str) -> String {
        let svg = self.render_icon(icon_name, &IconRenderArgs::default());
        if svg.is_empty() {
            return String::new();
        }
        format!("<span class=\"ab-icon svg-icon\" aria-hidden=\"true\">{svg}</span>")
    }

    /// Resolves a WordPress admin menu `$item[6]` icon value into HTML markup,
    /// inline style, and CSS class, matching WordPress 7.2's `wp-admin/menu-header.php`.
    pub fn resolve_menu_icon(&self, icon_url: &str) -> MenuIconRendered {
        if icon_url.is_empty() {
            return MenuIconRendered {
                img: String::new(),
                img_style: String::new(),
                img_class: " dashicons-before".to_owned(),
            };
        }
        if icon_url == "none" || icon_url == "div" {
            return MenuIconRendered {
                img: "<br />".to_owned(),
                img_style: String::new(),
                img_class: " dashicons-before".to_owned(),
            };
        }
        if icon_url.starts_with("data:image/svg+xml;base64,") {
            return MenuIconRendered {
                img: "<br />".to_owned(),
                img_style: format!(
                    " style=\"background-image:url('{}')\"",
                    escape_attr(icon_url)
                ),
                img_class: " svg".to_owned(),
            };
        }

        let resolved_name = self
            .get_admin_icon_name_for_dashicon(icon_url)
            .unwrap_or(icon_url);
        if wp_is_valid_icon_name(resolved_name) {
            let svg = self.render_icon(resolved_name, &IconRenderArgs::default());
            if !svg.is_empty() {
                return MenuIconRendered {
                    img: svg,
                    img_style: String::new(),
                    img_class: " dashicons-before svg-icon".to_owned(),
                };
            }
            return MenuIconRendered {
                img: "<br />".to_owned(),
                img_style: String::new(),
                img_class: " dashicons-before".to_owned(),
            };
        }

        if icon_url.starts_with("dashicons-") {
            return MenuIconRendered {
                img: "<br />".to_owned(),
                img_style: String::new(),
                img_class: format!(" dashicons-before {}", sanitize_html_class_simple(icon_url)),
            };
        }

        MenuIconRendered {
            img: format!("<img src=\"{}\" alt=\"\" />", escape_attr(icon_url)),
            img_style: String::new(),
            img_class: " dashicons-before".to_owned(),
        }
    }
}

/// Returns the process-wide default WordPress 7.2 [`IconsRegistry`].
pub fn default_icons_registry() -> &'static IconsRegistry {
    static REGISTRY: OnceLock<IconsRegistry> = OnceLock::new();
    REGISTRY.get_or_init(IconsRegistry::with_defaults)
}

/// Lists all built-in registered icons (`core` and `core-admin`).
pub fn list_icons() -> Vec<&'static IconDefinition> {
    default_icons_registry().list_icons()
}

/// Lists all built-in icon collections (`core` and `core-admin`).
pub fn list_icon_collections() -> Vec<&'static IconCollection> {
    default_icons_registry().list_icon_collections()
}

/// Looks up a built-in icon definition by namespaced name (e.g. `"core-admin/dashboard"`).
pub fn get_icon(name: &str) -> Option<&'static IconDefinition> {
    default_icons_registry().get_registered_icon(name)
}

/// `wp_get_icon( $name, $args )` using the default WordPress 7.2 icon registry.
pub fn wp_get_icon(name: &str, args: &IconRenderArgs) -> String {
    default_icons_registry().render_icon(name, args)
}

/// `wp_get_icon( $name )` with default arguments (`size = 24`, `aria-hidden="true"`, `focusable="false"`).
pub fn wp_get_icon_default(name: &str) -> String {
    default_icons_registry().render_icon(name, &IconRenderArgs::default())
}

/// `_wp_admin_bar_icon( $icon_name )` (`@since 7.2.0`).
pub fn wp_admin_bar_icon(icon_name: &str) -> String {
    default_icons_registry().render_admin_bar_icon(icon_name)
}

/// Resolves an admin menu icon (`core-admin/*`, Dashicon replacement, fallback Dashicon,
/// `data:image/svg+xml;base64,`, `none`/`div`, or image URL) using the default registry.
pub fn resolve_menu_icon(icon_url: &str) -> MenuIconRendered {
    default_icons_registry().resolve_menu_icon(icon_url)
}

/// `WP_Icons_Registry::get_admin_icon_name_for_dashicon( $dashicon )` on the default registry.
pub fn get_admin_icon_name_for_dashicon(dashicon: &str) -> Option<&'static str> {
    default_icons_registry().get_admin_icon_name_for_dashicon(dashicon)
}

/// Sanitizes third-party SVG icon markup to WordPress 7.2's allowed SVG tags and attributes.
pub fn sanitize_icon_content(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(trimmed.len());
    let mut rest = trimmed;
    let mut has_svg = false;

    while let Some(lt) = rest.find('<') {
        rest = &rest[lt..];
        let Some(gt) = rest.find('>') else {
            break;
        };
        let tag_body = &rest[1..gt];
        rest = &rest[gt + 1..];

        let trimmed_tag = tag_body.trim();
        if trimmed_tag.is_empty() || trimmed_tag.starts_with('!') || trimmed_tag.starts_with('?') {
            continue;
        }

        if let Some(closing) = trimmed_tag.strip_prefix('/') {
            let tag_name = closing
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if is_allowed_svg_tag(&tag_name) {
                out.push_str("</");
                out.push_str(&tag_name);
                out.push('>');
            }
            continue;
        }

        let self_closing = trimmed_tag.ends_with('/');
        let inner = if self_closing {
            trimmed_tag[..trimmed_tag.len() - 1].trim()
        } else {
            trimmed_tag
        };

        let (raw_name, attr_str) = split_tag_name(inner);
        let tag_name = raw_name.to_ascii_lowercase();
        if !is_allowed_svg_tag(&tag_name) {
            // Skip entire disallowed container contents for script/style blocks.
            if matches!(tag_name.as_str(), "script" | "style" | "foreignobject") {
                let close_pat = format!("</{tag_name}");
                if let Some(idx) = rest.to_ascii_lowercase().find(&close_pat) {
                    let after = &rest[idx..];
                    if let Some(end_gt) = after.find('>') {
                        rest = &after[end_gt + 1..];
                    }
                }
            }
            continue;
        }

        if tag_name == "svg" {
            has_svg = true;
        }

        out.push('<');
        out.push_str(&tag_name);
        for (attr_name, attr_val) in parse_attributes(attr_str) {
            let attr_lower = attr_name.to_ascii_lowercase();
            if is_allowed_svg_attr(&tag_name, &attr_lower)
                && is_safe_attr_value(&attr_lower, &attr_val)
            {
                let canonical = if attr_lower == "viewbox" {
                    "viewBox"
                } else {
                    attr_name.as_str()
                };
                out.push(' ');
                out.push_str(canonical);
                out.push_str("=\"");
                out.push_str(&escape_attr(&attr_val));
                out.push('"');
            }
        }
        if self_closing {
            out.push_str(" />");
        } else {
            out.push('>');
        }
    }

    if has_svg { out } else { String::new() }
}

fn is_allowed_svg_tag(tag: &str) -> bool {
    matches!(tag, "svg" | "path" | "polygon" | "rect" | "circle")
}

fn is_allowed_svg_attr(tag: &str, attr_lower: &str) -> bool {
    let is_stroke = matches!(
        attr_lower,
        "style"
            | "stroke"
            | "stroke-width"
            | "stroke-linecap"
            | "stroke-linejoin"
            | "stroke-miterlimit"
            | "vector-effect"
    );
    if is_stroke {
        return true;
    }
    match tag {
        "svg" => matches!(
            attr_lower,
            "class"
                | "xmlns"
                | "width"
                | "height"
                | "viewbox"
                | "aria-hidden"
                | "role"
                | "focusable"
                | "fill"
                | "fill-rule"
                | "clip-rule"
        ),
        "path" => matches!(
            attr_lower,
            "fill" | "fill-rule" | "clip-rule" | "d" | "opacity" | "transform"
        ),
        "polygon" => matches!(
            attr_lower,
            "fill" | "fill-rule" | "clip-rule" | "points" | "transform" | "focusable"
        ),
        "rect" => matches!(
            attr_lower,
            "fill"
                | "fill-rule"
                | "clip-rule"
                | "x"
                | "y"
                | "width"
                | "height"
                | "rx"
                | "ry"
                | "transform"
        ),
        "circle" => matches!(
            attr_lower,
            "fill" | "fill-rule" | "clip-rule" | "cx" | "cy" | "r" | "transform"
        ),
        _ => false,
    }
}

fn is_safe_attr_value(attr_lower: &str, val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    if lower.contains("javascript:") || lower.contains("expression(") {
        return false;
    }
    if attr_lower == "style" && lower.contains("url(") {
        return false;
    }
    true
}

fn split_tag_name(s: &str) -> (&str, &str) {
    match s.find(|c: char| c.is_ascii_whitespace()) {
        Some(idx) => (&s[..idx], s[idx..].trim()),
        None => (s, ""),
    }
}

fn parse_attributes(mut s: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    while !s.is_empty() {
        s = s.trim_start();
        if s.is_empty() {
            break;
        }
        let name_end = s
            .find(|c: char| c == '=' || c.is_ascii_whitespace())
            .unwrap_or(s.len());
        let name = &s[..name_end];
        s = s[name_end..].trim_start();
        if name.is_empty() {
            break;
        }
        if let Some(after_eq) = s.strip_prefix('=') {
            s = after_eq.trim_start();
            let (val, rest) = if let Some(inner) = s.strip_prefix('"') {
                match inner.find('"') {
                    Some(end) => (&inner[..end], &inner[end + 1..]),
                    None => (inner, ""),
                }
            } else if let Some(inner) = s.strip_prefix('\'') {
                match inner.find('\'') {
                    Some(end) => (&inner[..end], &inner[end + 1..]),
                    None => (inner, ""),
                }
            } else {
                let end = s.find(|c: char| c.is_ascii_whitespace()).unwrap_or(s.len());
                (&s[..end], &s[end..])
            };
            attrs.push((name.to_owned(), val.to_owned()));
            s = rest;
        } else {
            attrs.push((name.to_owned(), String::new()));
        }
    }
    attrs
}

fn apply_svg_attributes(svg: &str, args: &IconRenderArgs) -> String {
    let lower = svg.to_ascii_lowercase();
    let Some(svg_start) = lower.find("<svg") else {
        return String::new();
    };
    let after_start = &svg[svg_start..];
    let Some(gt_rel) = after_start.find('>') else {
        return String::new();
    };
    let open_tag = &after_start[..gt_rel];
    let rest = &after_start[gt_rel..];

    let self_closing = open_tag.ends_with('/');
    let inner = if self_closing {
        &open_tag[4..open_tag.len() - 1]
    } else {
        &open_tag[4..]
    };

    let mut attrs = parse_attributes(inner);

    let set_attr = |attrs: &mut Vec<(String, String)>, key: &str, val: String| {
        if let Some(existing) = attrs.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            existing.1 = val;
        } else {
            attrs.push((key.to_owned(), val));
        }
    };
    let remove_attr = |attrs: &mut Vec<(String, String)>, key: &str| {
        attrs.retain(|(k, _)| !k.eq_ignore_ascii_case(key));
    };

    if let Some(size) = args.size {
        set_attr(&mut attrs, "width", size.to_string());
        set_attr(&mut attrs, "height", size.to_string());
    }

    if !args.class.trim().is_empty() {
        let mut classes: Vec<String> = attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("class"))
            .map(|(_, v)| v.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default();
        for cls in args.class.split_whitespace() {
            if !classes.iter().any(|c| c == cls) {
                classes.push(cls.to_owned());
            }
        }
        set_attr(&mut attrs, "class", classes.join(" "));
    }

    if !args.label.is_empty() {
        set_attr(&mut attrs, "role", "img".to_owned());
        set_attr(&mut attrs, "aria-label", args.label.clone());
        remove_attr(&mut attrs, "aria-hidden");
        remove_attr(&mut attrs, "focusable");
    } else {
        set_attr(&mut attrs, "aria-hidden", "true".to_owned());
        set_attr(&mut attrs, "focusable", "false".to_owned());
        remove_attr(&mut attrs, "role");
        remove_attr(&mut attrs, "aria-label");
    }

    let mut out = String::with_capacity(svg.len() + 64);
    out.push_str(&svg[..svg_start]);
    out.push_str("<svg");
    for (k, v) in attrs {
        out.push(' ');
        out.push_str(&k);
        out.push_str("=\"");
        out.push_str(&escape_attr(&v));
        out.push('"');
    }
    if self_closing {
        out.push('/');
    }
    out.push_str(rest);
    out
}

fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn sanitize_html_class_simple(class: &str) -> String {
    class
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_collections_match_wp_7_2() {
        let collections = list_icon_collections();
        assert_eq!(collections.len(), 2);

        let core = default_icons_registry()
            .get_icon_collection("core")
            .unwrap();
        assert_eq!(core.label, "WordPress");
        assert!(core.public);

        let core_admin = default_icons_registry()
            .get_icon_collection("core-admin")
            .unwrap();
        assert_eq!(core_admin.label, "WordPress Admin");
        assert!(!core_admin.public);
    }

    #[test]
    fn core_admin_icons_present_with_real_svg_paths() {
        let required = [
            "core-admin/dashboard",
            "core-admin/pin",
            "core-admin/media",
            "core-admin/page",
            "core-admin/comment",
            "core-admin/brush",
            "core-admin/plugins",
            "core-admin/people",
            "core-admin/tool",
            "core-admin/settings",
            "core-admin/home",
            "core-admin/globe",
            "core-admin/sites",
            "core-admin/pencil",
            "core-admin/plus",
            "core-admin/wordpress",
            "core-admin/update",
            "core-admin/menu",
            "core-admin/chevron-left",
            "core-admin/reaction",
        ];
        for name in required {
            let icon = get_icon(name).unwrap_or_else(|| panic!("missing icon {name}"));
            assert_eq!(icon.collection, "core-admin");
            assert!(
                icon.content.starts_with("<svg"),
                "{name} should start with <svg"
            );
            assert!(
                icon.content.contains("<path")
                    || icon.content.contains("<rect")
                    || icon.content.contains("<circle")
                    || icon.content.contains("<polygon"),
                "{name} should contain SVG geometry"
            );

            let rendered = wp_get_icon_default(name);
            assert!(rendered.contains("width=\"24\""));
            assert!(rendered.contains("height=\"24\""));
            assert!(rendered.contains("aria-hidden=\"true\""));
            assert!(rendered.contains("focusable=\"false\""));
        }
    }

    #[test]
    fn wp_get_icon_supports_size_class_and_accessible_label() {
        let rendered = wp_get_icon(
            "core-admin/wordpress",
            &IconRenderArgs {
                size: Some(16),
                class: "my-icon extra".to_owned(),
                label: "WordPress Logo".to_owned(),
            },
        );
        assert!(rendered.contains("width=\"16\""));
        assert!(rendered.contains("height=\"16\""));
        assert!(rendered.contains("class=\"my-icon extra\""));
        assert!(rendered.contains("role=\"img\""));
        assert!(rendered.contains("aria-label=\"WordPress Logo\""));
        assert!(!rendered.contains("aria-hidden"));
        assert!(!rendered.contains("focusable"));

        // Passing size: None preserves intrinsic SVG without width/height added.
        let intrinsic = wp_get_icon(
            "core-admin/dashboard",
            &IconRenderArgs {
                size: None,
                ..Default::default()
            },
        );
        assert!(!intrinsic.contains("width=\"24\""));
        assert!(intrinsic.contains("aria-hidden=\"true\""));
    }

    #[test]
    fn dashicon_to_core_admin_mapping_and_menu_resolution() {
        assert_eq!(
            get_admin_icon_name_for_dashicon("dashicons-dashboard"),
            Some("core-admin/dashboard")
        );
        assert_eq!(
            get_admin_icon_name_for_dashicon("dashicons-admin-post"),
            Some("core-admin/pin")
        );
        assert_eq!(
            get_admin_icon_name_for_dashicon("dashicons-admin-settings"),
            Some("core-admin/settings")
        );
        assert_eq!(
            get_admin_icon_name_for_dashicon("dashicons-wordpress"),
            Some("core-admin/wordpress")
        );

        // Mapped core dashicon renders inline SVG
        let mapped = resolve_menu_icon("dashicons-admin-plugins");
        assert_eq!(mapped.img_class, " dashicons-before svg-icon");
        assert!(mapped.img.starts_with("<svg"));
        assert!(mapped.img.contains("aria-hidden=\"true\""));

        // Direct core-admin/* icon renders inline SVG
        let direct = resolve_menu_icon("core-admin/dashboard");
        assert_eq!(direct.img_class, " dashicons-before svg-icon");
        assert!(direct.img.starts_with("<svg"));

        // Unmapped plugin dashicon falls back to dashicons font class
        let plugin_dash = resolve_menu_icon("dashicons-custom-plugin-glyph");
        assert_eq!(plugin_dash.img, "<br />");
        assert_eq!(
            plugin_dash.img_class,
            " dashicons-before dashicons-custom-plugin-glyph"
        );

        // Base64 data URI renders background-image style
        let data_uri = resolve_menu_icon("data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=");
        assert_eq!(data_uri.img, "<br />");
        assert_eq!(data_uri.img_class, " svg");
        assert!(
            data_uri
                .img_style
                .contains("background-image:url('data:image/svg+xml;base64,")
        );

        // Custom URL renders <img>
        let url_icon = resolve_menu_icon("https://example.com/icon.png");
        assert_eq!(
            url_icon.img,
            "<img src=\"https://example.com/icon.png\" alt=\"\" />"
        );
        assert_eq!(url_icon.img_class, " dashicons-before");

        // 'none' / 'div' renders <br />
        let none_icon = resolve_menu_icon("none");
        assert_eq!(none_icon.img, "<br />");
        assert_eq!(none_icon.img_class, " dashicons-before");
    }

    #[test]
    fn custom_collection_registration_search_and_sanitization() {
        let mut reg = IconsRegistry::with_defaults();
        assert!(reg.register_collection("my-plugin", "My Plugin", "Custom icons", true));
        assert!(!reg.register_collection("My-Plugin", "Bad", "", true));

        let dirty_svg = r#"<svg viewBox="0 0 24 24" onclick="alert(1)"><script>alert(1)</script><path d="M0 0h24v24H0z" onload="bad()" /></svg>"#;
        assert!(reg.register(
            "my-plugin/bolt",
            "Lightning",
            dirty_svg,
            vec!["fast".to_owned(), "energy".to_owned()],
        ));
        let icon = reg.get_registered_icon("my-plugin/bolt").unwrap();
        assert!(!icon.content.contains("<script"));
        assert!(!icon.content.contains("onclick"));
        assert!(!icon.content.contains("onload"));
        assert!(icon.content.contains("d=\"M0 0h24v24H0z\""));

        // Search matches name, label, and keywords case-insensitively
        assert!(
            reg.get_registered_icons("ENERGY")
                .iter()
                .any(|i| i.name == "my-plugin/bolt")
        );
        assert!(
            reg.get_registered_icons("lightning")
                .iter()
                .any(|i| i.name == "my-plugin/bolt")
        );

        // Unregistering collection removes its icons
        assert!(reg.unregister_collection("my-plugin"));
        assert!(!reg.is_registered("my-plugin/bolt"));
    }

    #[test]
    fn admin_bar_icon_wraps_svg_in_ab_icon_span() {
        let markup = wp_admin_bar_icon("core-admin/wordpress");
        assert!(markup.starts_with("<span class=\"ab-icon svg-icon\" aria-hidden=\"true\"><svg"));
        assert!(markup.ends_with("</svg></span>"));
        assert_eq!(wp_admin_bar_icon("core-admin/does-not-exist"), "");
    }

    #[test]
    fn valid_icon_name_rules() {
        assert!(wp_is_valid_icon_name("core-admin/dashboard"));
        assert!(wp_is_valid_icon_name("core/plus"));
        assert!(wp_is_valid_icon_name("a/b"));
        assert!(!wp_is_valid_icon_name("dashicons-admin-post"));
        assert!(!wp_is_valid_icon_name("Core/Plus"));
        assert!(!wp_is_valid_icon_name("-bad/icon"));
        assert!(!wp_is_valid_icon_name("core/bad-"));
        assert!(!wp_is_valid_icon_name("core/a/b"));
    }
}
