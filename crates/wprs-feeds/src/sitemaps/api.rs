//! Public Sitemaps API (`wp-includes/sitemaps.php`) and core classes:
//! `WP_Sitemaps`, `WP_Sitemaps_Index`, `WP_Sitemaps_Provider`,
//! `WP_Sitemaps_Registry`, `WP_Sitemaps_Renderer`, and `WP_Sitemaps_Stylesheet`.
use super::providers::{WpSitemapsPosts, WpSitemapsUsers};
use super::{
    Entry, INDEX_XSL, Provider, SITEMAP_XSL, STYLESHEET_CSS, entry, esc_xml, filtered_entry,
    home_url, interpolate, key, language_attributes, option_bytes, require_english, simplexml_text,
    string, text, truthy, unsupported, urlencode, xml_response,
};
use crate::{FeedContext, FeedError, Response, content, robots};
use wprs_hooks::{apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value};

/// Rewrite tags registered by `WP_Sitemaps::register_rewrites()`.
pub const SITEMAP_REWRITE_TAGS: [(&str, &str); 3] = [
    ("%sitemap%", "([^?]+)"),
    ("%sitemap-subtype%", "([^?]+)"),
    ("%sitemap-stylesheet%", "([^?]+)"),
];

/// Top-priority rewrite rules registered by `WP_Sitemaps::register_rewrites()`.
pub const SITEMAP_REWRITE_RULES: [(&str, &str); 5] = [
    ("^wp-sitemap\\.xml$", "index.php?sitemap=index"),
    ("^wp-sitemap\\.xsl$", "index.php?sitemap-stylesheet=sitemap"),
    (
        "^wp-sitemap-index\\.xsl$",
        "index.php?sitemap-stylesheet=index",
    ),
    (
        "^wp-sitemap-([a-z]+?)-([a-z\\d_-]+?)-(\\d+?)\\.xml$",
        "index.php?sitemap=$matches[1]&sitemap-subtype=$matches[2]&paged=$matches[3]",
    ),
    (
        "^wp-sitemap-([a-z]+?)-(\\d+?)\\.xml$",
        "index.php?sitemap=$matches[1]&paged=$matches[2]",
    ),
];

/// Rewrite specification returned by `WP_Sitemaps::register_rewrites()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SitemapRewriteSpec {
    pub tags: Vec<(String, String)>,
    pub rules: Vec<(String, String)>,
}

/// Custom `WP_Sitemaps_Provider` subclass data for programmatic registration.
#[derive(Debug, Clone, Default)]
pub struct CustomSitemapProvider {
    pub name: String,
    pub object_type: String,
    pub subtypes: Vec<String>,
    pub pages_by_subtype: Vec<(String, i64)>,
    pub urls_by_subtype_page: Vec<(String, i64, Vec<Entry>)>,
}

/// A `WP_Sitemaps_Provider` instance (core or custom).
#[derive(Debug, Clone)]
pub enum SitemapProvider {
    Posts,
    Taxonomies,
    Users,
    Custom(CustomSitemapProvider),
}

/// Entry returned by `WP_Sitemaps_Provider::get_sitemap_type_data()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SitemapTypeData {
    pub name: String,
    pub pages: i64,
}

impl SitemapProvider {
    /// Provider name (public-facing slug in URLs).
    pub fn name(&self) -> &str {
        match self {
            Self::Posts => "posts",
            Self::Taxonomies => "taxonomies",
            Self::Users => "users",
            Self::Custom(c) => &c.name,
        }
    }

    /// Object type name (`post`, `term`, `user`, or custom).
    pub fn object_type(&self) -> &str {
        match self {
            Self::Posts => "post",
            Self::Taxonomies => "term",
            Self::Users => "user",
            Self::Custom(c) => &c.object_type,
        }
    }

    /// PHP class name for hook arguments.
    pub fn class_name(&self) -> &'static str {
        match self {
            Self::Posts => "WP_Sitemaps_Posts",
            Self::Taxonomies => "WP_Sitemaps_Taxonomies",
            Self::Users => "WP_Sitemaps_Users",
            Self::Custom(_) => "WP_Sitemaps_Provider",
        }
    }

    /// Convert to a `WP_Sitemaps_Provider` PHP object value for hooks.
    pub fn to_value(&self) -> Value {
        let mut props = PhpArray::new();
        props.insert(key("name"), text(self.name().as_bytes()));
        props.insert(key("object_type"), text(self.object_type().as_bytes()));
        Value::Object {
            class: self.class_name().into(),
            properties: props,
        }
    }

    /// `WP_Sitemaps_Provider::get_object_subtypes()`.
    pub fn get_object_subtypes<C: FeedContext>(
        &self,
        ctx: &mut C,
    ) -> Result<Vec<String>, FeedError> {
        match self {
            Self::Posts => WpSitemapsPosts::new().get_object_subtype_names(ctx),
            Self::Taxonomies => Ok(Provider::Taxonomies
                .subtypes(ctx)?
                .into_iter()
                .map(str::to_owned)
                .collect()),
            Self::Users => Ok(Vec::new()),
            Self::Custom(c) => Ok(c.subtypes.clone()),
        }
    }

    /// `WP_Sitemaps_Provider::get_max_num_pages( $object_subtype = '' )`.
    pub fn get_max_num_pages<C: FeedContext>(
        &self,
        ctx: &mut C,
        object_subtype: &str,
    ) -> Result<i64, FeedError> {
        match self {
            Self::Posts => WpSitemapsPosts::new().get_max_num_pages(ctx, object_subtype),
            Self::Taxonomies => Provider::Taxonomies.max_num_pages(ctx, object_subtype),
            Self::Users => WpSitemapsUsers::new().get_max_num_pages(ctx, object_subtype),
            Self::Custom(c) => Ok(c
                .pages_by_subtype
                .iter()
                .find(|(st, _)| st == object_subtype)
                .map_or(0, |(_, pages)| *pages)),
        }
    }

    /// `WP_Sitemaps_Provider::get_url_list( $page_num, $object_subtype = '' )`.
    pub fn get_url_list<C: FeedContext>(
        &self,
        ctx: &mut C,
        page_num: i64,
        object_subtype: &[u8],
    ) -> Result<Vec<Entry>, FeedError> {
        match self {
            Self::Posts => {
                let st = String::from_utf8_lossy(object_subtype);
                WpSitemapsPosts::new().get_url_list(ctx, page_num, &st)
            }
            Self::Taxonomies => Provider::Taxonomies.url_list(ctx, page_num, object_subtype),
            Self::Users => {
                let st = String::from_utf8_lossy(object_subtype);
                WpSitemapsUsers::new().get_url_list(ctx, page_num, &st)
            }
            Self::Custom(c) => {
                let st = String::from_utf8_lossy(object_subtype);
                Ok(c.urls_by_subtype_page
                    .iter()
                    .find(|(s, p, _)| s.as_str() == st.as_ref() && *p == page_num)
                    .map_or_else(Vec::new, |(_, _, urls)| urls.clone()))
            }
        }
    }

    /// `WP_Sitemaps_Provider::get_sitemap_type_data()`.
    pub fn get_sitemap_type_data<C: FeedContext>(
        &self,
        ctx: &mut C,
    ) -> Result<Vec<SitemapTypeData>, FeedError> {
        let subtypes = self.get_object_subtypes(ctx)?;
        if subtypes.is_empty() {
            return Ok(vec![SitemapTypeData {
                name: String::new(),
                pages: self.get_max_num_pages(ctx, "")?,
            }]);
        }
        let mut data = Vec::with_capacity(subtypes.len());
        for subtype in subtypes {
            let pages = self.get_max_num_pages(ctx, &subtype)?;
            data.push(SitemapTypeData {
                name: subtype,
                pages,
            });
        }
        Ok(data)
    }

    /// `WP_Sitemaps_Provider::get_sitemap_url( $name, $page )`.
    pub fn get_sitemap_url<C: FeedContext>(
        &self,
        ctx: &mut C,
        subtype: &str,
        page: i64,
    ) -> Result<Vec<u8>, FeedError> {
        if !option_bytes(ctx, "permalink_structure")?.is_empty() {
            let mut params = Vec::new();
            if truthy(self.name().as_bytes()) {
                params.push(self.name().to_owned());
            }
            if truthy(subtype.as_bytes()) {
                params.push(subtype.to_owned());
            }
            if page != 0 {
                params.push(page.to_string());
            }
            return home_url(
                ctx,
                format!("/wp-sitemap-{}.xml", params.join("-")).as_bytes(),
            );
        }
        let mut pairs: Vec<Vec<u8>> = Vec::new();
        if truthy(self.name().as_bytes()) {
            let mut p = b"sitemap=".to_vec();
            p.extend(urlencode(self.name().as_bytes()));
            pairs.push(p);
        }
        if truthy(subtype.as_bytes()) {
            let mut p = b"sitemap-subtype=".to_vec();
            p.extend(urlencode(subtype.as_bytes()));
            pairs.push(p);
        }
        if page != 0 {
            pairs.push(format!("paged={page}").into_bytes());
        }
        let mut query = b"/?".to_vec();
        for (i, pair) in pairs.iter().enumerate() {
            if i > 0 {
                query.push(b'&');
            }
            query.extend(pair);
        }
        home_url(ctx, &query)
    }

    /// `WP_Sitemaps_Provider::get_sitemap_entries()`.
    pub fn get_sitemap_entries<C: FeedContext>(
        &self,
        ctx: &mut C,
    ) -> Result<Vec<Entry>, FeedError> {
        let mut sitemaps = Vec::new();
        for kind in self.get_sitemap_type_data(ctx)? {
            for page in 1..=kind.pages {
                let loc = self.get_sitemap_url(ctx, &kind.name, page)?;
                let item = apply_filters(
                    ctx,
                    "wp_sitemaps_index_entry",
                    Value::Array(entry(loc)),
                    &[
                        text(self.object_type().as_bytes()),
                        text(kind.name.as_bytes()),
                        Value::Int(page),
                    ],
                );
                sitemaps.push(filtered_entry(item, "wp_sitemaps_index_entry")?);
            }
        }
        Ok(sitemaps)
    }
}

/// `WP_Sitemaps_Registry` (`wp-includes/sitemaps/class-wp-sitemaps-registry.php`).
#[derive(Debug, Default, Clone)]
pub struct WpSitemapsRegistry {
    providers: Vec<(String, SitemapProvider)>,
}

impl WpSitemapsRegistry {
    pub fn new() -> Self {
        Self {
            providers: Vec::new(),
        }
    }

    /// `WP_Sitemaps_Registry::add_provider( $name, WP_Sitemaps_Provider $provider )`.
    pub fn add_provider<C: FeedContext>(
        &mut self,
        ctx: &mut C,
        name: &str,
        provider: SitemapProvider,
    ) -> bool {
        if self.providers.iter().any(|(k, _)| k == name) {
            return false;
        }
        let filtered = apply_filters(
            ctx,
            "wp_sitemaps_add_provider",
            provider.to_value(),
            &[text(name.as_bytes())],
        );
        let is_provider = match &filtered {
            Value::Object { class, .. } => {
                class == "WP_Sitemaps_Provider" || class.starts_with("WP_Sitemaps_")
            }
            _ => false,
        };
        if !is_provider {
            return false;
        }
        self.providers.push((name.to_owned(), provider));
        true
    }

    /// `WP_Sitemaps_Registry::get_provider( $name )`.
    pub fn get_provider(&self, name: &str) -> Option<&SitemapProvider> {
        self.providers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, p)| p)
    }

    /// `WP_Sitemaps_Registry::get_providers()`.
    pub fn get_providers(&self) -> &[(String, SitemapProvider)] {
        &self.providers
    }
}

/// `WP_Sitemaps_Index` (`wp-includes/sitemaps/class-wp-sitemaps-index.php`).
#[derive(Debug, Clone)]
pub struct WpSitemapsIndex {
    pub max_sitemaps: usize,
}

impl WpSitemapsIndex {
    /// `WP_Sitemaps_Index::__construct( WP_Sitemaps_Registry $registry )`.
    pub fn new() -> Self {
        Self {
            max_sitemaps: 50_000,
        }
    }

    /// `WP_Sitemaps_Index::get_index_url()`.
    pub fn get_index_url<C: FeedContext>(&self, ctx: &mut C) -> Result<Vec<u8>, FeedError> {
        robots::index_url(ctx)
    }

    /// `WP_Sitemaps_Index::get_sitemap_list()`.
    pub fn get_sitemap_list<C: FeedContext>(
        &self,
        ctx: &mut C,
        registry: &WpSitemapsRegistry,
    ) -> Result<Vec<Entry>, FeedError> {
        let mut sitemaps = Vec::new();
        for (_, provider) in registry.get_providers() {
            let entries = provider.get_sitemap_entries(ctx)?;
            if entries.is_empty() {
                continue;
            }
            sitemaps.extend(entries);
            if sitemaps.len() >= self.max_sitemaps {
                break;
            }
        }
        sitemaps.truncate(self.max_sitemaps);
        Ok(sitemaps)
    }
}

impl Default for WpSitemapsIndex {
    fn default() -> Self {
        Self::new()
    }
}

/// `WP_Sitemaps_Renderer` (`wp-includes/sitemaps/class-wp-sitemaps-renderer.php`).
#[derive(Debug, Clone)]
pub struct WpSitemapsRenderer {
    pub stylesheet: Vec<u8>,
    pub stylesheet_index: Vec<u8>,
    pub simplexml_available: bool,
}

impl WpSitemapsRenderer {
    /// `WP_Sitemaps_Renderer::__construct()` (WordPress 7.2: no longer sets up stylesheets).
    pub fn new<C: wprs_hooks::HookContext>(_ctx: &mut C) -> Result<Self, FeedError> {
        Ok(Self {
            stylesheet: Vec::new(),
            stylesheet_index: Vec::new(),
            simplexml_available: true,
        })
    }

    /// `WP_Sitemaps_Renderer::get_sitemap_stylesheet_url()` (deprecated 7.2.0: returns empty string).
    pub fn get_sitemap_stylesheet_url<C: wprs_hooks::HookContext>(
        ctx: &mut C,
    ) -> Result<Vec<u8>, FeedError> {
        let _ = apply_filters(ctx, "wp_sitemaps_stylesheet_url", text(b""), &[]);
        Ok(Vec::new())
    }

    /// `WP_Sitemaps_Renderer::get_sitemap_index_stylesheet_url()` (deprecated 7.2.0: returns empty string).
    pub fn get_sitemap_index_stylesheet_url<C: wprs_hooks::HookContext>(
        ctx: &mut C,
    ) -> Result<Vec<u8>, FeedError> {
        let _ = apply_filters(ctx, "wp_sitemaps_stylesheet_index_url", text(b""), &[]);
        Ok(Vec::new())
    }

    /// `WP_Sitemaps_Renderer::check_for_simple_xml_availability()`.
    ///
    /// Returns `Ok(None)` when XML support is available (the default), or
    /// `Ok(Some(Response))` with HTTP 501 and the WordPress XML error payload
    /// when `simplexml_available` is false.
    pub fn check_for_simple_xml_availability<C: FeedContext>(
        &self,
        ctx: &mut C,
    ) -> Result<Option<Response>, FeedError> {
        if self.simplexml_available {
            return Ok(None);
        }
        let msg = esc_xml(
            ctx,
            b"Could not generate XML sitemap due to missing SimpleXML extension",
        )?;
        let title = esc_xml(ctx, b"WordPress &rsaquo; Error")?;
        let body = [
            b"<error><title>".as_slice(),
            &title,
            b"</title><message>",
            &msg,
            b"</message></error>",
        ]
        .concat();
        Ok(Some(Response {
            status: 501,
            headers: vec![(
                "Content-Type".into(),
                "application/xml; charset=UTF-8".into(),
            )],
            body,
        }))
    }

    fn build_xml<C: FeedContext>(
        &self,
        ctx: &mut C,
        entries: &[Entry],
        index: bool,
    ) -> Result<Vec<u8>, FeedError> {
        let pi = if index {
            &self.stylesheet_index
        } else {
            &self.stylesheet
        };
        let (root, child) = if index {
            ("sitemapindex", "sitemap")
        } else {
            ("urlset", "url")
        };
        let mut body = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n".to_vec();
        if !pi.is_empty() {
            body.extend_from_slice(pi);
            body.push(b'\n');
        }
        body.extend(
            format!("<{root} xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\"").as_bytes(),
        );
        if entries.is_empty() {
            body.extend_from_slice(b"/>\n");
        } else {
            body.push(b'>');
            for item in entries {
                body.extend(format!("<{child}>").as_bytes());
                for (name, value) in item.iter() {
                    let name = match name {
                        Key::String(name) => name.clone(),
                        Key::Int(n) => n.to_string().into_bytes(),
                    };
                    let value = string(value.clone(), "sitemap entry value")?;
                    let escaped = match name.as_slice() {
                        b"loc" => content::esc_url(ctx, &value)?,
                        b"lastmod" => esc_xml(ctx, &value)?,
                        b"changefreq" | b"priority" if !index => esc_xml(ctx, &value)?,
                        _ => {
                            return unsupported(
                                "unsupported sitemap entry fields (_doing_it_wrong)",
                            );
                        }
                    };
                    body.push(b'<');
                    body.extend(&name);
                    body.push(b'>');
                    body.extend(simplexml_text(&escaped)?);
                    body.extend_from_slice(b"</");
                    body.extend(&name);
                    body.push(b'>');
                }
                body.extend(format!("</{child}>").as_bytes());
            }
            body.extend(format!("</{root}>\n").as_bytes());
        }
        Ok(body)
    }

    /// `WP_Sitemaps_Renderer::get_sitemap_index_xml( $sitemaps )`.
    pub fn get_sitemap_index_xml<C: FeedContext>(
        &self,
        ctx: &mut C,
        sitemaps: &[Entry],
    ) -> Result<Vec<u8>, FeedError> {
        self.build_xml(ctx, sitemaps, true)
    }

    /// `WP_Sitemaps_Renderer::get_sitemap_xml( $url_list )`.
    pub fn get_sitemap_xml<C: FeedContext>(
        &self,
        ctx: &mut C,
        url_list: &[Entry],
    ) -> Result<Vec<u8>, FeedError> {
        self.build_xml(ctx, url_list, false)
    }

    /// `WP_Sitemaps_Renderer::render_index( $sitemaps )`.
    pub fn render_index<C: FeedContext>(
        &self,
        ctx: &mut C,
        sitemaps: &[Entry],
    ) -> Result<Response, FeedError> {
        if let Some(err) = self.check_for_simple_xml_availability(ctx)? {
            return Ok(err);
        }
        let body = self.get_sitemap_index_xml(ctx, sitemaps)?;
        Ok(xml_response(body))
    }

    /// `WP_Sitemaps_Renderer::render_sitemap( $url_list )`.
    pub fn render_sitemap<C: FeedContext>(
        &self,
        ctx: &mut C,
        url_list: &[Entry],
    ) -> Result<Response, FeedError> {
        if let Some(err) = self.check_for_simple_xml_availability(ctx)? {
            return Ok(err);
        }
        let body = self.get_sitemap_xml(ctx, url_list)?;
        Ok(xml_response(body))
    }
}

/// `WP_Sitemaps_Stylesheet` (`wp-includes/sitemaps/class-wp-sitemaps-stylesheet.php`).
#[derive(Debug, Default, Clone, Copy)]
pub struct WpSitemapsStylesheet;

impl WpSitemapsStylesheet {
    /// `WP_Sitemaps_Stylesheet::get_stylesheet_css()`.
    pub fn get_stylesheet_css<C: FeedContext>(&self, ctx: &mut C) -> Result<Vec<u8>, FeedError> {
        require_english(ctx)?;
        string(
            apply_filters(
                ctx,
                "wp_sitemaps_stylesheet_css",
                Value::String(interpolate(
                    STYLESHEET_CSS.as_bytes(),
                    &[("{$text_align}", b"left".to_vec())],
                )),
                &[],
            ),
            "sitemap stylesheet CSS",
        )
    }

    fn build_stylesheet<C: FeedContext>(
        &self,
        ctx: &mut C,
        index: bool,
    ) -> Result<Vec<u8>, FeedError> {
        let css = self.get_stylesheet_css(ctx)?;
        let title = esc_xml(ctx, b"XML Sitemap")?;
        let description = esc_xml(
            ctx,
            b"This XML Sitemap is generated by WordPress to make your content more visible for search engines.",
        )?;
        let learn_url = content::esc_url(ctx, b"https://www.sitemaps.org/")?;
        let learn_text = esc_xml(ctx, b"Learn more about XML sitemaps.")?;
        let learn_more = [
            b"<a href=\"".as_slice(),
            &learn_url,
            b"\">",
            &learn_text,
            b"</a>",
        ]
        .concat();
        let count_format = esc_xml(ctx, b"Number of URLs in this XML Sitemap: %s.")?;
        let select: &[u8] = if index {
            b"<xsl:value-of select=\"count( sitemap:sitemapindex/sitemap:sitemap )\" />"
        } else {
            b"<xsl:value-of select=\"count( sitemap:urlset/sitemap:url )\" />"
        };
        let Some(at) = count_format.windows(2).position(|w| w == b"%s") else {
            return unsupported("sitemap count format");
        };
        let count_text = [&count_format[..at], select, &count_format[at + 2..]].concat();
        let lang = language_attributes(ctx)?;
        let url = esc_xml(ctx, b"URL")?;
        let lastmod = esc_xml(ctx, b"Last Modified")?;
        let mut values: Vec<(&str, Vec<u8>)> = vec![
            ("{$lang}", lang),
            ("{$title}", title),
            ("{$css}", css),
            ("{$description}", description),
            ("{$learn_more}", learn_more),
            ("{$text}", count_text),
            ("{$url}", url),
            ("{$lastmod}", lastmod),
        ];
        if !index {
            values.push(("{$changefreq}", esc_xml(ctx, b"Change Frequency")?));
            values.push(("{$priority}", esc_xml(ctx, b"Priority")?));
        }
        let template = if index { INDEX_XSL } else { SITEMAP_XSL };
        let content = interpolate(template.as_bytes(), &values);
        let hook = if index {
            "wp_sitemaps_stylesheet_index_content"
        } else {
            "wp_sitemaps_stylesheet_content"
        };
        string(apply_filters(ctx, hook, Value::String(content), &[]), hook)
    }

    /// `WP_Sitemaps_Stylesheet::get_sitemap_stylesheet()`.
    pub fn get_sitemap_stylesheet<C: FeedContext>(
        &self,
        ctx: &mut C,
    ) -> Result<Vec<u8>, FeedError> {
        self.build_stylesheet(ctx, false)
    }

    /// `WP_Sitemaps_Stylesheet::get_sitemap_index_stylesheet()`.
    pub fn get_sitemap_index_stylesheet<C: FeedContext>(
        &self,
        ctx: &mut C,
    ) -> Result<Vec<u8>, FeedError> {
        self.build_stylesheet(ctx, true)
    }

    /// `WP_Sitemaps_Stylesheet::render_stylesheet( $type )`.
    pub fn render_stylesheet<C: FeedContext>(
        &self,
        ctx: &mut C,
        kind: &str,
    ) -> Result<Response, FeedError> {
        let body = match kind {
            "sitemap" => self.get_sitemap_stylesheet(ctx)?,
            "index" => self.get_sitemap_index_stylesheet(ctx)?,
            _ => Vec::new(),
        };
        Ok(xml_response(body))
    }
}

/// Result of `WP_Sitemaps::redirect_sitemapxml()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SitemapRedirect {
    /// No redirect performed; returns the `$bypass` boolean.
    PassThrough(bool),
    /// Redirect target URL (from `WP_Sitemaps_Index::get_index_url()`).
    Redirect(Vec<u8>),
}

/// `WP_Sitemaps` (`wp-includes/sitemaps/class-wp-sitemaps.php`).
#[derive(Debug, Clone)]
pub struct WpSitemaps {
    pub registry: WpSitemapsRegistry,
    pub renderer: WpSitemapsRenderer,
    pub index: WpSitemapsIndex,
    pub rewrites_registered: bool,
}

impl WpSitemaps {
    /// `WP_Sitemaps::__construct()`.
    pub fn new<C: FeedContext>(ctx: &mut C) -> Result<Self, FeedError> {
        let registry = WpSitemapsRegistry::new();
        let renderer = WpSitemapsRenderer::new(ctx)?;
        let index = WpSitemapsIndex::new();
        Ok(Self {
            registry,
            renderer,
            index,
            rewrites_registered: false,
        })
    }

    /// `WP_Sitemaps::init()`.
    pub fn init<C: FeedContext + 'static>(&mut self, ctx: &mut C) -> Result<(), FeedError> {
        self.register_rewrites();
        if !self.sitemaps_enabled(ctx)? {
            return Ok(());
        }
        self.register_sitemaps(ctx);
        robots::init(ctx)?;
        Ok(())
    }

    /// `WP_Sitemaps::sitemaps_enabled()`.
    pub fn sitemaps_enabled<C: FeedContext>(&self, ctx: &mut C) -> Result<bool, FeedError> {
        robots::sitemaps_enabled(ctx)
    }

    /// `WP_Sitemaps::register_sitemaps()`.
    pub fn register_sitemaps<C: FeedContext>(&mut self, ctx: &mut C) {
        self.registry
            .add_provider(ctx, "posts", SitemapProvider::Posts);
        self.registry
            .add_provider(ctx, "taxonomies", SitemapProvider::Taxonomies);
        self.registry
            .add_provider(ctx, "users", SitemapProvider::Users);
    }

    /// `WP_Sitemaps::register_rewrites()`.
    pub fn register_rewrites(&mut self) -> SitemapRewriteSpec {
        self.rewrites_registered = true;
        SitemapRewriteSpec {
            tags: SITEMAP_REWRITE_TAGS
                .iter()
                .map(|(t, r)| ((*t).to_owned(), (*r).to_owned()))
                .collect(),
            rules: SITEMAP_REWRITE_RULES
                .iter()
                .map(|(pat, q)| ((*pat).to_owned(), (*q).to_owned()))
                .collect(),
        }
    }

    /// `WP_Sitemaps::redirect_sitemapxml( $bypass, $query )` (deprecated 6.7.0).
    pub fn redirect_sitemapxml<C: FeedContext>(
        &self,
        ctx: &mut C,
        bypass: bool,
        pagename: &str,
        name: &str,
    ) -> Result<SitemapRedirect, FeedError> {
        if bypass {
            return Ok(SitemapRedirect::PassThrough(true));
        }
        if pagename == "sitemap-xml" || name == "sitemap-xml" {
            return Ok(SitemapRedirect::Redirect(self.index.get_index_url(ctx)?));
        }
        Ok(SitemapRedirect::PassThrough(false))
    }

    /// `WP_Sitemaps::add_robots( $output, $is_public )`.
    pub fn add_robots<C: FeedContext>(
        &self,
        ctx: &mut C,
        output: Vec<u8>,
        is_public: bool,
    ) -> Result<Vec<u8>, FeedError> {
        robots::add_robots(ctx, output, is_public)
    }

    /// Convert to a `WP_Sitemaps` PHP object value for `wp_sitemaps_init`.
    pub fn to_value(&self) -> Value {
        let mut props = PhpArray::new();
        let mut prov_names = PhpArray::new();
        for (i, (name, _)) in self.registry.get_providers().iter().enumerate() {
            prov_names.insert(Key::Int(i as i64), text(name.as_bytes()));
        }
        props.insert(key("providers"), Value::Array(prov_names));
        props.insert(
            key("rewrites_registered"),
            Value::Bool(self.rewrites_registered),
        );
        Value::Object {
            class: "WP_Sitemaps".into(),
            properties: props,
        }
    }
}

/// `wp-includes/sitemaps.php::wp_sitemaps_get_server()`.
pub fn wp_sitemaps_get_server<C: FeedContext + 'static>(
    ctx: &mut C,
) -> Result<WpSitemaps, FeedError> {
    if ctx.feed_state().sitemaps_server.is_none() {
        let mut server = WpSitemaps::new(ctx)?;
        server.init(ctx)?;
        let val = server.to_value();
        ctx.feed_state().sitemaps_server = Some(server);
        do_action(ctx, "wp_sitemaps_init", &[val]);
    }
    Ok(ctx
        .feed_state()
        .sitemaps_server
        .clone()
        .expect("sitemaps_server initialized"))
}

/// `wp-includes/sitemaps.php::wp_get_sitemap_providers()`.
pub fn wp_get_sitemap_providers<C: FeedContext + 'static>(
    ctx: &mut C,
) -> Result<Vec<(String, SitemapProvider)>, FeedError> {
    let server = wp_sitemaps_get_server(ctx)?;
    Ok(server.registry.get_providers().to_vec())
}

/// `wp-includes/sitemaps.php::wp_register_sitemap_provider( $name, $provider )`.
pub fn wp_register_sitemap_provider<C: FeedContext + 'static>(
    ctx: &mut C,
    name: &str,
    provider: SitemapProvider,
) -> Result<bool, FeedError> {
    let _ = wp_sitemaps_get_server(ctx)?;
    let mut server = ctx
        .feed_state()
        .sitemaps_server
        .take()
        .expect("sitemaps_server initialized");
    let added = server.registry.add_provider(ctx, name, provider);
    ctx.feed_state().sitemaps_server = Some(server);
    Ok(added)
}

/// `wp-includes/sitemaps.php::wp_sitemaps_get_max_urls( $object_type )`.
pub fn wp_sitemaps_get_max_urls<C: FeedContext>(ctx: &mut C, object_type: &str) -> Value {
    apply_filters(
        ctx,
        "wp_sitemaps_max_urls",
        Value::Int(2000),
        &[text(object_type.as_bytes())],
    )
}

/// `wp-includes/sitemaps.php::get_sitemap_url( $name, $subtype_name = '', $page = 1 )`
/// backed by `wp_sitemaps_get_server()`.
pub fn get_sitemap_url_from_server<C: FeedContext + 'static>(
    ctx: &mut C,
    name: &[u8],
    subtype_name: &[u8],
    page: &Value,
) -> Result<Option<Vec<u8>>, FeedError> {
    let server = wp_sitemaps_get_server(ctx)?;
    if name == b"index" {
        return server.index.get_index_url(ctx).map(Some);
    }
    let name_str = String::from_utf8_lossy(name);
    let Some(provider) = server.registry.get_provider(&name_str) else {
        return Ok(None);
    };
    let subtype = String::from_utf8_lossy(subtype_name).into_owned();
    if truthy(subtype.as_bytes()) && !provider.get_object_subtypes(ctx)?.contains(&subtype) {
        return Ok(None);
    }
    let page = page.to_int().unsigned_abs().min(i64::MAX as u64) as i64;
    let page = if page <= 0 { 1 } else { page };
    provider.get_sitemap_url(ctx, &subtype, page).map(Some)
}
