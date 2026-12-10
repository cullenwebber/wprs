//! block-template-utils.php: WP_Block_Template objects for the active
//! bundled block theme, from its compiled template files and from stored
//! wp_template / wp_template_part posts (get_block_templates,
//! get_block_template, get_block_file_template and the
//! _build_block_template_result_from_* builders).
//!
//! No plugin registers templates (WP_Block_Templates_Registry is empty) and
//! no hooked blocks exist; filters that would change either refuse.
use crate::{ThemeError, bundled::Bundled, files};
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{
    QueryContext, Row,
    wp_query::{WpQuery, post_field},
};

/// A WP_Block_Template.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockTemplate {
    pub id: String,
    pub theme: String,
    pub slug: String,
    /// `type`: wp_template or wp_template_part.
    pub kind: String,
    pub source: String,
    pub origin: Option<String>,
    pub content: String,
    pub title: String,
    pub description: String,
    pub status: String,
    pub wp_id: Option<i64>,
    pub has_theme_file: bool,
    pub is_custom: bool,
    pub author: Option<i64>,
    pub plugin: Option<String>,
    pub post_types: Option<Vec<String>>,
    pub area: Option<String>,
    pub modified: Option<String>,
    pub date: Option<String>,
}

impl Default for BlockTemplate {
    fn default() -> Self {
        Self {
            id: String::new(),
            theme: String::new(),
            slug: String::new(),
            kind: String::new(),
            source: "theme".into(),
            origin: None,
            content: String::new(),
            title: String::new(),
            description: String::new(),
            status: String::new(),
            wp_id: None,
            has_theme_file: false,
            is_custom: true,
            author: None,
            plugin: None,
            post_types: None,
            area: None,
            modified: None,
            date: None,
        }
    }
}

/// The get_block_templates() query arguments the core callers use.
#[derive(Debug, Clone, Default)]
pub struct TemplateQuery {
    pub wp_id: Option<i64>,
    pub area: Option<String>,
    pub post_type: Option<String>,
    pub slug_in: Vec<String>,
}

fn unsupported<T>(part: impl Into<String>) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}
fn field(row: &Row, name: &str) -> String {
    String::from_utf8_lossy(post_field(row, name).unwrap_or_default()).into_owned()
}
fn literal(value: &str) -> String {
    use std::fmt::Write;
    let mut out = String::from("X'");
    for byte in value.bytes() {
        write!(out, "{byte:02x}").expect("String write");
    }
    out.push('\'');
    out
}

/// get_default_block_template_types() without filters: (slug, title,
/// description), the post format archives last.
pub fn default_template_types() -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = [
        ("index", "Index", "Used as a fallback template for all pages when a more specific template is not defined."),
        ("home", "Blog Home", "Displays the latest posts as either the site homepage or as the \"Posts page\" as defined under reading settings. If it exists, the Front Page template overrides this template when posts are shown on the homepage."),
        ("front-page", "Front Page", "Displays your site's homepage, whether it is set to display latest posts or a static page. The Front Page template takes precedence over all templates."),
        ("singular", "Single Entries", "Displays any single entry, such as a post or a page. This template will serve as a fallback when a more specific template (e.g. Single Post, Page, or Attachment) cannot be found."),
        ("single", "Single Posts", "Displays a single post on your website unless a custom template has been applied to that post or a dedicated template exists."),
        ("page", "Pages", "Displays a static page unless a custom template has been applied to that page or a dedicated template exists."),
        ("archive", "All Archives", "Displays any archive, including posts by a single author, category, tag, taxonomy, custom post type, and date. This template will serve as a fallback when more specific templates (e.g. Category or Tag) cannot be found."),
        ("author", "Author Archives", "Displays a single author's post archive. This template will serve as a fallback when a more specific template (e.g. Author: Admin) cannot be found."),
        ("category", "Category Archives", "Displays a post category archive. This template will serve as a fallback when a more specific template (e.g. Category: Recipes) cannot be found."),
        ("taxonomy", "Taxonomy", "Displays a custom taxonomy archive. Like categories and tags, taxonomies have terms which you use to classify things. For example: a taxonomy named \"Art\" can have multiple terms, such as \"Modern\" and \"18th Century.\" This template will serve as a fallback when a more specific template (e.g. Taxonomy: Art) cannot be found."),
        ("date", "Date Archives", "Displays a post archive when a specific date is visited (e.g., example.com/2023/)."),
        ("tag", "Tag Archives", "Displays a post tag archive. This template will serve as a fallback when a more specific template (e.g. Tag: Pizza) cannot be found."),
        ("attachment", "Attachment Pages", "Displays when a visitor views the dedicated page that exists for any media attachment."),
        ("search", "Search Results", "Displays when a visitor performs a search on your website."),
        ("privacy-policy", "Privacy Policy", "Displays your site's Privacy Policy page."),
        ("404", "Page: 404", "Displays when a visitor views a non-existent page, such as a dead link or a mistyped URL."),
    ]
    .into_iter()
    .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
    .collect();
    for (slug, name) in [
        ("standard", "Standard"),
        ("aside", "Aside"),
        ("chat", "Chat"),
        ("gallery", "Gallery"),
        ("link", "Link"),
        ("image", "Image"),
        ("quote", "Quote"),
        ("status", "Status"),
        ("video", "Video"),
        ("audio", "Audio"),
    ] {
        out.push((
            format!("taxonomy-post_format-post-format-{slug}"),
            format!("Post Format: {name}"),
            format!("Displays the {name} post format archive."),
        ));
    }
    out
}

fn default_type(slug: &str) -> Option<(String, String)> {
    default_template_types()
        .into_iter()
        .find(|(s, _, _)| s == slug)
        .map(|(_, title, description)| (title, description))
}

/// get_allowed_block_template_part_areas() without filters: (area, label,
/// description, icon, area_tag).
pub const TEMPLATE_PART_AREAS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "uncategorized",
        "General",
        "General templates often perform a specific role like displaying post content, and are not tied to any particular area.",
        "layout",
        "div",
    ),
    (
        "header",
        "Header",
        "The Header template defines a page area that typically contains a title, logo, and main navigation.",
        "header",
        "header",
    ),
    (
        "footer",
        "Footer",
        "The Footer template defines a page area that typically contains site credits, social links, or any other combination of blocks.",
        "footer",
        "footer",
    ),
    (
        "navigation-overlay",
        "Navigation Overlay",
        "The Navigation Overlay template defines an overlay area that typically contains navigation links and can be toggled open and closed.",
        "navigation-overlay",
        "div",
    ),
];

/// `block-template-utils.php::get_default_block_template_types()`.
pub fn get_default_block_template_types<C: QueryContext>(ctx: &mut C) -> wprs_php::PhpArray {
    use wprs_php::{Key, PhpArray};
    let mut map = PhpArray::new();
    for (slug, title, description) in default_template_types() {
        let mut entry = PhpArray::new();
        entry.insert(
            Key::from_bytes(b"title".to_vec()),
            Value::String(title.into_bytes()),
        );
        entry.insert(
            Key::from_bytes(b"description".to_vec()),
            Value::String(description.into_bytes()),
        );
        map.insert(Key::from_bytes(slug.into_bytes()), Value::Array(entry));
    }
    match apply_filters(
        ctx,
        "default_template_types",
        Value::Array(map.clone()),
        &[],
    ) {
        Value::Array(a) => a,
        _ => map,
    }
}

/// `block-template-utils.php::get_template_hierarchy( $slug, $is_custom = false, $template_prefix = '' )`.
pub fn get_template_hierarchy<C: QueryContext>(
    ctx: &mut C,
    slug: &str,
    is_custom: bool,
    template_prefix: &str,
) -> Vec<String> {
    use wprs_php::{Key, PhpArray};
    let apply_hier = |ctx: &mut C, hook: &str, items: Vec<String>| -> Vec<String> {
        let mut arr = PhpArray::new();
        for (i, s) in items.iter().enumerate() {
            arr.insert(Key::Int(i as i64), Value::String(s.as_bytes().to_vec()));
        }
        match apply_filters(ctx, hook, Value::Array(arr), &[]) {
            Value::Array(a) => a
                .iter()
                .map(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .collect(),
            _ => items,
        }
    };
    if slug == "index" {
        return apply_hier(ctx, "index_template_hierarchy", vec!["index".into()]);
    }
    if is_custom {
        return apply_hier(
            ctx,
            "page_template_hierarchy",
            vec!["page".into(), "singular".into(), "index".into()],
        );
    }
    if slug == "front-page" {
        return apply_hier(
            ctx,
            "frontpage_template_hierarchy",
            vec!["front-page".into(), "home".into(), "index".into()],
        );
    }
    let mut hierarchy = vec![slug.to_string()];
    let template_type = if !template_prefix.is_empty() {
        template_prefix.to_string()
    } else {
        slug.split('-').next().unwrap_or(slug).to_string()
    };
    if slug != template_type {
        hierarchy.push(template_type.clone());
    }
    if matches!(template_type.as_str(), "single" | "page" | "attachment") {
        hierarchy.push("singular".into());
    } else if matches!(
        template_type.as_str(),
        "author" | "category" | "date" | "tag" | "taxonomy"
    ) {
        hierarchy.push("archive".into());
    }
    hierarchy.push("index".into());
    const VALID: &[&str] = &[
        "404",
        "archive",
        "attachment",
        "author",
        "category",
        "date",
        "embed",
        "frontpage",
        "home",
        "index",
        "page",
        "paged",
        "privacypolicy",
        "search",
        "single",
        "singular",
        "tag",
        "taxonomy",
    ];
    if VALID.contains(&template_type.as_str()) {
        apply_hier(
            ctx,
            &format!("{template_type}_template_hierarchy"),
            hierarchy,
        )
    } else {
        hierarchy
    }
}

fn template_to_value(t: &BlockTemplate) -> Value {
    use wprs_php::{Key, PhpArray};
    let mut props = PhpArray::new();
    props.insert(
        Key::from_bytes(b"id".to_vec()),
        Value::String(t.id.as_bytes().to_vec()),
    );
    props.insert(
        Key::from_bytes(b"theme".to_vec()),
        Value::String(t.theme.as_bytes().to_vec()),
    );
    props.insert(
        Key::from_bytes(b"slug".to_vec()),
        Value::String(t.slug.as_bytes().to_vec()),
    );
    props.insert(
        Key::from_bytes(b"type".to_vec()),
        Value::String(t.kind.as_bytes().to_vec()),
    );
    props.insert(
        Key::from_bytes(b"title".to_vec()),
        Value::String(t.title.as_bytes().to_vec()),
    );
    props.insert(
        Key::from_bytes(b"content".to_vec()),
        Value::String(t.content.as_bytes().to_vec()),
    );
    props.insert(
        Key::from_bytes(b"source".to_vec()),
        Value::String(t.source.as_bytes().to_vec()),
    );
    Value::Object {
        class: "WP_Block_Template".into(),
        properties: props,
    }
}

fn apply_template_value_patch(mut base: BlockTemplate, val: &Value) -> BlockTemplate {
    if let Value::Object { properties, .. } = val {
        let get = |k: &[u8]| {
            properties
                .get(&wprs_php::Key::from_bytes(k.to_vec()))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        };
        if let Some(t) = get(b"title") {
            base.title = t;
        }
        if let Some(c) = get(b"content") {
            base.content = c;
        }
    }
    base
}

fn query_to_value(query: &TemplateQuery) -> Value {
    use wprs_php::{Key, PhpArray};
    let mut a = PhpArray::new();
    if !query.slug_in.is_empty() {
        let mut s = PhpArray::new();
        for (i, slug) in query.slug_in.iter().enumerate() {
            s.insert(Key::Int(i as i64), Value::String(slug.as_bytes().to_vec()));
        }
        a.insert(Key::from_bytes(b"slug__in".to_vec()), Value::Array(s));
    }
    if let Some(id) = query.wp_id {
        a.insert(Key::from_bytes(b"wp_id".to_vec()), Value::Int(id));
    }
    if let Some(ref area) = query.area {
        a.insert(
            Key::from_bytes(b"area".to_vec()),
            Value::String(area.as_bytes().to_vec()),
        );
    }
    if let Some(ref pt) = query.post_type {
        a.insert(
            Key::from_bytes(b"post_type".to_vec()),
            Value::String(pt.as_bytes().to_vec()),
        );
    }
    Value::Array(a)
}

/// Filters the block templates and areas read here.
pub fn require_unfiltered<C: QueryContext>(ctx: &mut C) -> Result<(), ThemeError> {
    for hook in [
        "default_wp_template_part_areas",
        "hooked_block_types",
        "theme_file_path",
        "stylesheet_directory",
        "template_directory",
    ] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return unsupported(format!("{hook} callbacks for block templates"));
        }
    }
    Ok(())
}

/// _filter_block_template_part_area.
pub fn filter_area(area: &str) -> String {
    if TEMPLATE_PART_AREAS.iter().any(|(a, ..)| *a == area) {
        area.to_string()
    } else {
        "uncategorized".to_string()
    }
}

/// A theme file entry (_get_block_template_file / _get_block_templates_files).
struct FileEntry {
    slug: String,
    title: Option<String>,
    area: Option<String>,
    post_types: Option<Vec<String>>,
}

fn theme_json(theme: &Bundled) -> Result<std::sync::Arc<serde_json::Value>, ThemeError> {
    use std::collections::HashMap;
    use std::sync::{Arc, OnceLock, RwLock};
    type Cache = RwLock<HashMap<&'static str, Arc<serde_json::Value>>>;
    static PARSED: OnceLock<Cache> = OnceLock::new();
    let cache = PARSED.get_or_init(Default::default);
    if let Some(hit) = cache
        .read()
        .expect("theme.json cache")
        .get(theme.stylesheet)
    {
        return Ok(Arc::clone(hit));
    }
    let parsed: serde_json::Value = serde_json::from_str(theme.theme_json)
        .map_err(|_| ThemeError::Unsupported("theme.json".into()))?;
    let arc = Arc::new(parsed);
    let mut guard = cache.write().expect("theme.json cache");
    Ok(Arc::clone(
        guard.entry(theme.stylesheet).or_insert_with(|| arc),
    ))
}

/// _add_block_template_info / _add_block_template_part_area_info.
fn file_entry(theme: &Bundled, kind: &str, slug: &str) -> Result<FileEntry, ThemeError> {
    let data = theme_json(theme)?;
    let mut entry = FileEntry {
        slug: slug.to_string(),
        title: None,
        area: None,
        post_types: None,
    };
    if kind == "wp_template_part" {
        // wp_get_theme_data_template_parts: the last templateParts entry
        // with the name wins.
        let found = data["templateParts"]
            .as_array()
            .into_iter()
            .flatten()
            .rfind(|part| part["name"] == slug);
        match found {
            Some(part) if part.get("area").is_some_and(|a| !a.is_null()) => {
                entry.title = Some(part["title"].as_str().unwrap_or(slug).to_string());
                let area = part["area"].as_str().ok_or_else(|| {
                    ThemeError::Unsupported("non-string template part area".into())
                })?;
                entry.area = Some(filter_area(area));
            }
            _ => entry.area = Some("uncategorized".into()),
        }
    } else {
        // wp_get_theme_data_custom_templates: title defaults to the name,
        // postTypes to array( 'page' ).
        let found = data["customTemplates"]
            .as_array()
            .into_iter()
            .flatten()
            .rfind(|t| t["name"] == slug);
        if let Some(custom) = found {
            entry.title = Some(custom["title"].as_str().unwrap_or(slug).to_string());
            entry.post_types = Some(match custom["postTypes"].as_array() {
                Some(types) => types
                    .iter()
                    .map(|t| t.as_str().unwrap_or_default().to_string())
                    .collect(),
                None => vec!["page".to_string()],
            });
        }
    }
    Ok(entry)
}

/// _get_block_template_file for the active theme.
fn template_file(theme: &Bundled, kind: &str, slug: &str) -> Result<Option<FileEntry>, ThemeError> {
    if files::file(theme.stylesheet, kind, slug).is_none() {
        return Ok(None);
    }
    file_entry(theme, kind, slug).map(Some)
}

/// apply_block_hooks_to_content with no hooked blocks: the theme attribute
/// injected into template-part blocks, re-serialized.
fn hooked_content(content: &str, stylesheet: &str) -> Result<String, ThemeError> {
    crate::template::inject_theme_attribute(content, stylesheet)
}

/// _build_block_template_result_from_file.
fn from_file(theme: &Bundled, entry: &FileEntry, kind: &str) -> Result<BlockTemplate, ThemeError> {
    let Some(raw) = files::file(theme.stylesheet, kind, &entry.slug) else {
        return unsupported("a vanished template file");
    };
    let mut template = BlockTemplate {
        id: format!("{}//{}", theme.stylesheet, entry.slug),
        theme: theme.stylesheet.to_string(),
        slug: entry.slug.clone(),
        kind: kind.to_string(),
        source: "theme".into(),
        origin: None,
        content: hooked_content(raw, theme.stylesheet)?,
        title: entry
            .title
            .clone()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| entry.slug.clone()),
        description: String::new(),
        status: "publish".into(),
        wp_id: None,
        has_theme_file: true,
        is_custom: true,
        author: None,
        plugin: None,
        post_types: None,
        area: None,
        modified: None,
        date: None,
    };
    if kind == "wp_template" {
        if let Some((title, description)) = default_type(&entry.slug) {
            template.description = description;
            template.title = title;
            template.is_custom = false;
        }
        template.post_types = entry.post_types.clone();
    } else {
        template.area = entry.area.clone();
    }
    Ok(template)
}

fn term_names<C: QueryContext>(
    ctx: &mut C,
    id: i64,
    taxonomy: &str,
) -> Result<Vec<String>, ThemeError> {
    let p = ctx.table_prefix();
    // get_the_terms: wp_get_object_terms ordered by name ASC.
    Ok(ctx
        .query_column(&format!(
            "SELECT t.name FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id INNER JOIN {p}term_relationships AS tr ON tr.term_taxonomy_id = tt.term_taxonomy_id WHERE tt.taxonomy IN ({}) AND tr.object_id IN ({id}) ORDER BY t.name ASC",
            literal(taxonomy)
        ))?
        .into_iter()
        .map(|name| String::from_utf8_lossy(&name).into_owned())
        .collect())
}

/// get_post_meta( $id, $key, true ).
pub fn single_meta<C: QueryContext>(ctx: &mut C, id: i64, key: &str) -> Result<String, ThemeError> {
    Ok(wprs_query::cache::get_meta_single(
        ctx,
        wprs_query::cache::MetaGroup::Post,
        id,
        key.as_bytes(),
    )?
    .map(|v| String::from_utf8_lossy(&v).into_owned())
    .unwrap_or_default())
}

fn php_empty(value: &str) -> bool {
    value.is_empty() || value == "0"
}

/// _build_block_template_result_from_post for a stored (non-revision)
/// template post. None for the WP_Error of a post without a theme term.
pub fn from_post<C: crate::ThemeContext>(
    ctx: &mut C,
    post: &Row,
) -> Result<Option<BlockTemplate>, ThemeError> {
    let (stylesheet, theme) = crate::bundled::current(ctx)?;
    let id: i64 = field(post, "ID")
        .parse()
        .map_err(|_| ThemeError::Unsupported("non-numeric template ID".into()))?;
    // A revision takes its parent's post_name and post_type, and the
    // parent's terms and meta.
    let mut kind = field(post, "post_type");
    let mut slug = field(post, "post_name");
    let mut source = id;
    if kind == "revision" {
        let parent: i64 = field(post, "post_parent").parse().unwrap_or(0);
        let p = ctx.table_prefix();
        let Some(parent_row) = ctx
            .query_rows(&format!(
                "SELECT {POST_COLUMNS} FROM {p}posts WHERE ID = {parent} LIMIT 1"
            ))?
            .into_iter()
            .next()
        else {
            return unsupported("template revisions without a parent");
        };
        kind = field(&parent_row, "post_type");
        slug = field(&parent_row, "post_name");
        source = parent;
    }
    if kind != "wp_template" && kind != "wp_template_part" {
        return unsupported("other post types as block templates");
    }
    let Some(theme_term) = term_names(ctx, source, "wp_theme")?.into_iter().next() else {
        return Ok(None);
    };
    let area = if kind == "wp_template_part" {
        term_names(ctx, source, "wp_template_part_area")?
            .into_iter()
            .next()
    } else {
        None
    };
    let origin = single_meta(ctx, source, "origin")?;
    let suggestion = single_meta(ctx, source, "is_wp_suggestion")?;
    let theme_file = match theme {
        Some(theme) if stylesheet == theme_term => template_file(theme, &kind, &slug)?,
        _ => None,
    };
    let has_theme_file = theme_file.is_some();
    let mut template = BlockTemplate {
        id: format!("{theme_term}//{slug}"),
        theme: theme_term,
        slug: slug.clone(),
        kind: kind.clone(),
        source: "custom".into(),
        origin: (!php_empty(&origin)).then_some(origin),
        content: field(post, "post_content"),
        title: field(post, "post_title"),
        description: field(post, "post_excerpt"),
        status: field(post, "post_status"),
        wp_id: Some(id),
        has_theme_file,
        is_custom: php_empty(&suggestion),
        author: Some(field(post, "post_author").parse().unwrap_or(0)),
        plugin: None,
        post_types: None,
        area: None,
        modified: Some(field(post, "post_modified")),
        date: Some(field(post, "post_date")),
    };
    if kind == "wp_template" {
        if has_theme_file {
            template.post_types = theme_file.and_then(|f| f.post_types);
        }
        if default_type(&slug).is_some() {
            template.is_custom = false;
        }
        if template.description.is_empty()
            && (template.title.is_empty() || template.title == template.slug)
            && [
                "author-",
                "page-",
                "single-",
                "tag-",
                "category-",
                "taxonomy-",
            ]
            .iter()
            .any(|prefix| {
                slug.find(prefix)
                    .is_some_and(|at| slug.len() > at + prefix.len())
            })
        {
            return unsupported("titles of stored post- and term-specific templates");
        }
    } else {
        template.area = area;
    }
    if kind == "wp_template_part"
        && !single_meta(ctx, source, "_wp_ignored_hooked_blocks")?.is_empty()
    {
        return unsupported("template parts with ignored hooked blocks metadata");
    }
    template.content = hooked_content(&template.content, stylesheet)?;
    Ok(Some(template))
}

const POST_COLUMNS: &str = "ID, post_author, post_date, post_date_gmt, post_content, post_title, post_excerpt, post_status, comment_status, ping_status, post_password, post_name, to_ping, pinged, post_modified, post_modified_gmt, post_content_filtered, post_parent, guid, menu_order, post_type, post_mime_type, comment_count";

fn tax_clause(taxonomy: &str, name: &str) -> Value {
    let mut clause = PhpArray::new();
    clause.insert(
        Key::from_bytes(b"taxonomy".to_vec()),
        Value::String(taxonomy.as_bytes().to_vec()),
    );
    clause.insert(
        Key::from_bytes(b"field".to_vec()),
        Value::String(b"name".to_vec()),
    );
    clause.insert(
        Key::from_bytes(b"terms".to_vec()),
        Value::String(name.as_bytes().to_vec()),
    );
    Value::Array(clause)
}

fn string_list(items: &[&str]) -> Value {
    let mut list = PhpArray::new();
    for (i, item) in items.iter().enumerate() {
        list.insert(Key::Int(i as i64), Value::String(item.as_bytes().to_vec()));
    }
    Value::Array(list)
}

/// get_block_templates( $query, $template_type ).
pub fn get_block_templates<C: crate::ThemeContext>(
    ctx: &mut C,
    query: &TemplateQuery,
    kind: &str,
) -> Result<Vec<BlockTemplate>, ThemeError> {
    if kind != "wp_template" && kind != "wp_template_part" {
        return unsupported("block templates of another post type");
    }
    require_unfiltered(ctx)?;
    let query_val = query_to_value(query);
    let kind_val = Value::String(kind.as_bytes().to_vec());
    let pre = apply_filters(
        ctx,
        "pre_get_block_templates",
        Value::Null,
        &[query_val.clone(), kind_val.clone()],
    );
    if !matches!(pre, Value::Null) {
        if let Value::Array(arr) = pre
            && arr.iter().next().is_none()
        {
            return Ok(Vec::new());
        }
        return unsupported("pre_get_block_templates non-empty override");
    }
    let (stylesheet, theme) = crate::bundled::current(ctx)?;
    let mut tax_query = PhpArray::new();
    tax_query.insert(Key::Int(0), tax_clause("wp_theme", stylesheet));
    if kind == "wp_template_part"
        && let Some(area) = &query.area
    {
        tax_query.insert(Key::Int(1), tax_clause("wp_template_part_area", area));
        tax_query.insert(
            Key::from_bytes(b"relation".to_vec()),
            Value::String(b"AND".to_vec()),
        );
    }
    let mut wp_query_args = PhpArray::new();
    wp_query_args.insert(
        Key::from_bytes(b"post_status".to_vec()),
        string_list(&["auto-draft", "draft", "publish"]),
    );
    wp_query_args.insert(
        Key::from_bytes(b"post_type".to_vec()),
        Value::String(kind.as_bytes().to_vec()),
    );
    wp_query_args.insert(Key::from_bytes(b"posts_per_page".to_vec()), Value::Int(-1));
    wp_query_args.insert(
        Key::from_bytes(b"no_found_rows".to_vec()),
        Value::Bool(true),
    );
    wp_query_args.insert(
        Key::from_bytes(b"lazy_load_term_meta".to_vec()),
        Value::Bool(false),
    );
    wp_query_args.insert(
        Key::from_bytes(b"tax_query".to_vec()),
        Value::Array(tax_query),
    );
    if !query.slug_in.is_empty() {
        let mut names = PhpArray::new();
        for (i, slug) in query.slug_in.iter().enumerate() {
            names.insert(Key::Int(i as i64), Value::String(slug.as_bytes().to_vec()));
        }
        wp_query_args.insert(
            Key::from_bytes(b"post_name__in".to_vec()),
            Value::Array(names),
        );
        let mut unique = query.slug_in.clone();
        unique.sort();
        unique.dedup();
        wp_query_args.insert(
            Key::from_bytes(b"posts_per_page".to_vec()),
            Value::Int(unique.len() as i64),
        );
    }
    match query.wp_id {
        Some(id) => {
            wp_query_args.insert(Key::from_bytes(b"p".to_vec()), Value::Int(id));
        }
        None => {
            wp_query_args.insert(
                Key::from_bytes(b"post_status".to_vec()),
                Value::String(b"publish".to_vec()),
            );
        }
    }
    let mut wp_query = WpQuery::default();
    wp_query.query(ctx, wp_query_args)?;
    let rows = wp_query.posts;
    let post_type = query.post_type.as_deref().unwrap_or("");
    let mut result = Vec::new();
    for row in &rows {
        let Some(template) = from_post(ctx, row)? else {
            continue;
        };
        if !post_type.is_empty() && !template.is_custom {
            continue;
        }
        if !post_type.is_empty()
            && let Some(types) = &template.post_types
            && !types.iter().any(|t| t == post_type)
        {
            continue;
        }
        result.push(template);
    }
    // A classic theme has no block template files.
    if query.wp_id.is_none()
        && let Some(theme) = theme
    {
        let skip: Vec<String> = result.iter().map(|t| t.slug.clone()).collect();
        let defaults: Vec<String> = default_template_types()
            .into_iter()
            .map(|(s, ..)| s)
            .collect();
        for slug in files::slugs(theme.stylesheet, kind) {
            if !query.slug_in.is_empty() && !query.slug_in.iter().any(|s| s == slug) {
                continue;
            }
            if skip.iter().any(|s| s == slug) {
                continue;
            }
            let entry = file_entry(theme, kind, slug)?;
            if kind == "wp_template_part"
                && query
                    .area
                    .as_ref()
                    .is_some_and(|area| entry.area.as_ref() != Some(area))
            {
                continue;
            }
            match (&query.post_type, &entry.post_types) {
                (None, _) => result.push(from_file(theme, &entry, kind)?),
                (Some(pt), Some(types)) if types.iter().any(|t| t == pt) => {
                    result.push(from_file(theme, &entry, kind)?)
                }
                (Some(_), None) if !defaults.iter().any(|d| d == slug) => {
                    result.push(from_file(theme, &entry, kind)?);
                }
                _ => {}
            }
        }
    }
    let mut list_arr = wprs_php::PhpArray::new();
    for (i, t) in result.iter().enumerate() {
        list_arr.insert(wprs_php::Key::Int(i as i64), template_to_value(t));
    }
    let filtered = apply_filters(
        ctx,
        "get_block_templates",
        Value::Array(list_arr),
        &[query_val, kind_val],
    );
    if let Value::Array(arr) = filtered {
        let mut out = Vec::new();
        for (i, (_, v)) in arr.iter().enumerate() {
            if let Some(orig) = result.get(i) {
                out.push(apply_template_value_patch(orig.clone(), v));
            }
        }
        if arr.iter().count() <= result.len() {
            return Ok(out);
        }
    }
    Ok(result)
}

/// get_block_file_template( $id, $template_type ).
pub fn get_block_file_template<C: crate::ThemeContext>(
    ctx: &mut C,
    id: &str,
    kind: &str,
) -> Result<Option<BlockTemplate>, ThemeError> {
    require_unfiltered(ctx)?;
    let id_val = Value::String(id.as_bytes().to_vec());
    let kind_val = Value::String(kind.as_bytes().to_vec());
    let pre = apply_filters(
        ctx,
        "pre_get_block_file_template",
        Value::Null,
        &[id_val.clone(), kind_val.clone()],
    );
    if !matches!(pre, Value::Null) {
        return unsupported("pre_get_block_file_template object override");
    }
    let mut found = None;
    if let Some((theme_name, slug)) = id.split_once("//")
        && let (_, Some(theme)) = crate::bundled::current(ctx)?
        && theme.stylesheet == theme_name
        && let Some(entry) = template_file(theme, kind, slug)?
    {
        found = Some(from_file(theme, &entry, kind)?);
    }
    let initial = found.as_ref().map_or(Value::Null, template_to_value);
    let filtered = apply_filters(ctx, "get_block_file_template", initial, &[id_val, kind_val]);
    Ok(match (found, filtered) {
        (_, Value::Null) => None,
        (Some(orig), v) => Some(apply_template_value_patch(orig, &v)),
        (None, _) => None,
    })
}

/// get_block_template( $id, $template_type ): stored posts of any editing
/// status (including trash) take precedence over the theme file.
pub fn get_block_template<C: crate::ThemeContext>(
    ctx: &mut C,
    id: &str,
    kind: &str,
) -> Result<Option<BlockTemplate>, ThemeError> {
    require_unfiltered(ctx)?;
    let id_val = Value::String(id.as_bytes().to_vec());
    let kind_val = Value::String(kind.as_bytes().to_vec());
    if !matches!(
        apply_filters(
            ctx,
            "pre_get_block_template",
            Value::Null,
            &[id_val.clone(), kind_val.clone()]
        ),
        Value::Null
    ) {
        return unsupported("pre_get_block_template object override");
    }
    let Some((theme_name, slug)) = id.split_once("//") else {
        let _ = apply_filters(ctx, "get_block_template", Value::Null, &[id_val, kind_val]);
        return Ok(None);
    };
    let mut tax_query = PhpArray::new();
    tax_query.insert(Key::Int(0), tax_clause("wp_theme", theme_name));
    let mut wp_query_args = PhpArray::new();
    wp_query_args.insert(
        Key::from_bytes(b"post_name__in".to_vec()),
        string_list(&[slug]),
    );
    wp_query_args.insert(
        Key::from_bytes(b"post_type".to_vec()),
        Value::String(kind.as_bytes().to_vec()),
    );
    wp_query_args.insert(
        Key::from_bytes(b"post_status".to_vec()),
        string_list(&["auto-draft", "draft", "publish", "trash"]),
    );
    wp_query_args.insert(Key::from_bytes(b"posts_per_page".to_vec()), Value::Int(1));
    wp_query_args.insert(
        Key::from_bytes(b"no_found_rows".to_vec()),
        Value::Bool(true),
    );
    wp_query_args.insert(
        Key::from_bytes(b"tax_query".to_vec()),
        Value::Array(tax_query),
    );
    let mut wp_query = WpQuery::default();
    wp_query.query(ctx, wp_query_args)?;
    let rows = wp_query.posts;
    let found = if let Some(row) = rows.first()
        && let Some(template) = from_post(ctx, row)?
    {
        Some(template)
    } else {
        get_block_file_template(ctx, id, kind)?
    };
    let initial = found.as_ref().map_or(Value::Null, template_to_value);
    let filtered = apply_filters(ctx, "get_block_template", initial, &[id_val, kind_val]);
    Ok(match (found, filtered) {
        (_, Value::Null) => None,
        (Some(orig), v) => Some(apply_template_value_patch(orig, &v)),
        (None, _) => None,
    })
}

/// blocks/template-part.php::build_template_part_block_variations(): the
/// area variations followed by one instance variation per template part
/// get_block_templates( array( 'post_type' => 'wp_template_part' ) ) lists.
pub fn build_template_part_block_variations<C: crate::ThemeContext>(
    ctx: &mut C,
) -> Result<serde_json::Value, ThemeError> {
    use serde_json::json;
    let parts = get_block_templates(
        ctx,
        &TemplateQuery {
            post_type: Some("wp_template_part".into()),
            ..TemplateQuery::default()
        },
        "wp_template_part",
    )?;
    let icon = |area: &Option<String>| {
        area.as_ref()
            .and_then(|area| TEMPLATE_PART_AREAS.iter().find(|(a, ..)| a == area))
            .map_or(serde_json::Value::Null, |(.., icon, _)| json!(icon))
    };
    let mut instances = Vec::new();
    for part in &parts {
        if !part
            .slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return unsupported("sanitize_title of template part slugs outside the plain subset");
        }
        let scope = if part.area.as_deref() == Some("navigation-overlay") {
            json!([])
        } else {
            json!(["inserter"])
        };
        let attributes = json!({"slug": part.slug, "theme": part.theme, "area": part.area});
        instances.push(json!({
            "name": format!("instance_{}", part.slug),
            "title": part.title,
            // `$template_part->description || '&nbsp;'` is always true.
            "description": true,
            "attributes": attributes,
            "scope": scope,
            "icon": icon(&part.area),
            "example": {"attributes": attributes},
        }));
    }
    let mut variations = Vec::new();
    for (area, label, description, icon, _) in TEMPLATE_PART_AREAS {
        if *area == "uncategorized" || *area == "navigation-overlay" {
            continue;
        }
        let has = instances.iter().any(|v| v["attributes"]["area"] == *area);
        variations.push(json!({
            "name": format!("area_{area}"),
            "title": label,
            "description": description,
            "attributes": {"area": area},
            "scope": if has { json!([]) } else { json!(["inserter"]) },
            "icon": icon,
        }));
    }
    variations.extend(instances);
    Ok(serde_json::Value::Array(variations))
}

// ============================================================================
// WP_Block_Templates_Registry (wp-includes/class-wp-block-templates-registry.php)
// and wp-includes/block-template.php helpers
// ============================================================================

/// Error returned by WP_Block_Templates_Registry::register / unregister.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateRegistryError {
    pub code: &'static str,
    pub message: String,
}

/// Optional arguments for `WP_Block_Templates_Registry::register`.
#[derive(Debug, Clone, Default)]
pub struct RegisterTemplateArgs {
    pub title: Option<String>,
    pub description: Option<String>,
    pub content: Option<String>,
    pub post_types: Option<Vec<String>>,
}

/// Query arguments for `WP_Block_Templates_Registry::get_by_query`.
#[derive(Debug, Clone, Default)]
pub struct RegistryQuery {
    pub slug_in: Vec<String>,
    pub slug_not_in: Vec<String>,
    pub post_type: String,
}

/// `WP_Block_Templates_Registry`: stores plugin-registered block templates
/// in insertion order, matching PHP's associative array `$registered_templates`.
#[derive(Debug, Clone, Default)]
pub struct BlockTemplatesRegistry {
    registered_templates: Vec<(String, BlockTemplate)>,
}

fn is_valid_template_name_segment(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn is_valid_namespaced_template_name(name: &str) -> bool {
    let Some((ns, slug)) = name.split_once("//") else {
        return false;
    };
    !slug.contains("//")
        && is_valid_template_name_segment(ns)
        && is_valid_template_name_segment(slug)
}

impl BlockTemplatesRegistry {
    /// Creates an empty registry instance (mirrors `WP_Block_Templates_Registry::get_instance()`
    /// for per-request state via `ctx.theme_state().features.get_mut::<BlockTemplatesRegistry>()`).
    pub fn new() -> Self {
        Self::default()
    }

    /// `WP_Block_Templates_Registry::get_instance()` backed by the request's `ThemeState`.
    pub fn get_instance<C: crate::ThemeContext>(ctx: &mut C) -> &mut Self {
        ctx.theme_state().features.get_mut::<Self>()
    }

    /// `WP_Block_Templates_Registry::is_registered( $template_name )`.
    pub fn is_registered(&self, template_name: Option<&str>) -> bool {
        let Some(name) = template_name else {
            return false;
        };
        self.registered_templates.iter().any(|(k, _)| k == name)
    }

    /// `WP_Block_Templates_Registry::register( $template_name, $args = array() )`.
    pub fn register(
        &mut self,
        template_name: Option<&str>,
        args: RegisterTemplateArgs,
        theme_name: &str,
    ) -> Result<BlockTemplate, TemplateRegistryError> {
        let Some(name) = template_name else {
            return Err(TemplateRegistryError {
                code: "template_name_no_string",
                message: "Template names must be strings.".into(),
            });
        };
        if name.bytes().any(|b| b.is_ascii_uppercase()) {
            return Err(TemplateRegistryError {
                code: "template_name_no_uppercase",
                message: "Template names must not contain uppercase characters.".into(),
            });
        }
        if !is_valid_namespaced_template_name(name) {
            return Err(TemplateRegistryError {
                code: "template_no_prefix",
                message: "Template names must contain a namespace prefix. Example: my-plugin//my-custom-template".into(),
            });
        }
        if self.is_registered(Some(name)) {
            return Err(TemplateRegistryError {
                code: "template_already_registered",
                message: format!("Template \"{name}\" is already registered."),
            });
        }

        let (plugin, slug) = name.split_once("//").expect("validated above");
        let defaults = default_template_types();
        let is_custom = !defaults.iter().any(|(s, _, _)| s == name);

        let template = BlockTemplate {
            id: format!("{theme_name}//{slug}"),
            theme: theme_name.to_string(),
            plugin: Some(plugin.to_string()),
            author: None,
            content: args.content.unwrap_or_default(),
            source: "plugin".into(),
            slug: slug.to_string(),
            kind: "wp_template".into(),
            title: args.title.unwrap_or_else(|| name.to_string()),
            description: args.description.unwrap_or_default(),
            status: "publish".into(),
            origin: Some("plugin".into()),
            is_custom,
            post_types: Some(args.post_types.unwrap_or_default()),
            ..BlockTemplate::default()
        };

        self.registered_templates
            .push((name.to_string(), template.clone()));
        Ok(template)
    }

    /// `WP_Block_Templates_Registry::get_all_registered()`.
    pub fn get_all_registered(&self) -> &[(String, BlockTemplate)] {
        &self.registered_templates
    }

    /// `WP_Block_Templates_Registry::get_registered( $template_name )`.
    pub fn get_registered(&self, template_name: Option<&str>) -> Option<&BlockTemplate> {
        let name = template_name?;
        self.registered_templates
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, t)| t)
    }

    /// `WP_Block_Templates_Registry::get_by_slug( $template_slug )`.
    pub fn get_by_slug(&self, template_slug: &str) -> Option<&BlockTemplate> {
        self.registered_templates
            .iter()
            .find(|(_, t)| t.slug == template_slug)
            .map(|(_, t)| t)
    }

    /// `WP_Block_Templates_Registry::get_by_query( $query = array() )`.
    pub fn get_by_query(&self, query: &RegistryQuery) -> Vec<(String, BlockTemplate)> {
        if self.registered_templates.is_empty() {
            return Vec::new();
        }
        let mut matching = Vec::new();
        for (name, template) in &self.registered_templates {
            if !query.slug_in.is_empty() && !query.slug_in.iter().any(|s| s == &template.slug) {
                continue;
            }
            if !query.slug_not_in.is_empty()
                && query.slug_not_in.iter().any(|s| s == &template.slug)
            {
                continue;
            }
            if !query.post_type.is_empty()
                && !template
                    .post_types
                    .as_ref()
                    .is_some_and(|pts| pts.iter().any(|pt| pt == &query.post_type))
            {
                continue;
            }
            matching.push((name.clone(), template.clone()));
        }
        matching
    }

    /// `WP_Block_Templates_Registry::unregister( $template_name )`.
    pub fn unregister(
        &mut self,
        template_name: Option<&str>,
    ) -> Result<BlockTemplate, TemplateRegistryError> {
        let name = template_name.unwrap_or("");
        let Some(pos) = self
            .registered_templates
            .iter()
            .position(|(k, _)| k == name)
        else {
            return Err(TemplateRegistryError {
                code: "template_not_registered",
                message: format!("Template \"{name}\" is not registered."),
            });
        };
        Ok(self.registered_templates.remove(pos).1)
    }
}

/// `register_block_template( $template_name, $args = array() )`.
pub fn register_block_template(
    registry: &mut BlockTemplatesRegistry,
    template_name: Option<&str>,
    args: RegisterTemplateArgs,
    theme_name: &str,
) -> Result<BlockTemplate, TemplateRegistryError> {
    registry.register(template_name, args, theme_name)
}

/// `unregister_block_template( $template_name )`.
pub fn unregister_block_template(
    registry: &mut BlockTemplatesRegistry,
    template_name: Option<&str>,
) -> Result<BlockTemplate, TemplateRegistryError> {
    registry.unregister(template_name)
}

/// `_strip_template_file_suffix( $template_file )`: strips trailing `.php` or `.html`.
pub fn strip_template_file_suffix(template_file: &str) -> String {
    if let Some(stripped) = template_file.strip_suffix(".php") {
        stripped.to_string()
    } else if let Some(stripped) = template_file.strip_suffix(".html") {
        stripped.to_string()
    } else {
        template_file.to_string()
    }
}

/// `_block_template_viewport_meta_tag()`.
pub fn block_template_viewport_meta_tag() -> &'static str {
    "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" />\n"
}

/// `_block_template_render_title_tag()`.
pub fn block_template_render_title_tag(document_title: &str) -> String {
    format!("<title>{document_title}</title>\n")
}

/// Minimal HTML escaping matching `esc_html()` for `wp_render_empty_block_template_warning()`.
fn esc_html_str(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

/// `wp_render_empty_block_template_warning( $block_template )`.
pub fn render_empty_block_template_warning(
    block_template: &BlockTemplate,
    edit_post_link: &str,
) -> String {
    format!(
        "<div id=\"wp-empty-template-alert\">\n\t\t\t<h2>{}</h2>\n\t\t\t<p>This page is blank because the template is empty. You can reset or customize it in the Site Editor.</p>\n\t\t\t<a href=\"{}\" class=\"wp-element-button\">\n\t\t\t\tEdit template\n\t\t\t</a>\n\t\t</div>",
        esc_html_str(&block_template.title),
        edit_post_link,
    )
}

/// `_add_template_loader_filters()`: returns true when `_resolve_template_for_new_post`
/// should be hooked onto `pre_get_posts`.
pub fn add_template_loader_filters(
    has_find_template: bool,
    supports_block_templates: bool,
) -> bool {
    has_find_template && supports_block_templates
}

/// `_resolve_template_for_new_post( $wp_query )`: returns `Some("auto-draft")`
/// when `post_status` should be set on the main query.
pub fn resolve_template_for_new_post(
    is_main_query: bool,
    page_id: Option<i64>,
    p: Option<i64>,
    post_status: Option<&str>,
    can_edit_post: bool,
) -> Option<&'static str> {
    if !is_main_query {
        return None;
    }
    let post_id = page_id
        .filter(|&id| id != 0)
        .or_else(|| p.filter(|&id| id != 0));
    if post_id.is_some() && post_status == Some("auto-draft") && can_edit_post {
        Some("auto-draft")
    } else {
        None
    }
}

/// `resolve_block_template( $template_type, $template_hierarchy, $fallback_template )`
/// over a caller-supplied list of matching candidate `BlockTemplate`s (and optional
/// parent-theme file check for child-theme PHP fallback precedence).
#[allow(clippy::too_many_arguments)]
pub fn resolve_block_template_from_candidates(
    template_type: &str,
    template_hierarchy: &[String],
    fallback_template: &str,
    stylesheet_dir: &str,
    template_dir: &str,
    parent_theme_slug: &str,
    candidates: Vec<BlockTemplate>,
    theme_file_owner: impl Fn(&str) -> Option<String>,
) -> Option<BlockTemplate> {
    if template_type.is_empty() {
        return None;
    }
    let hierarchy: Vec<String> = if template_hierarchy.is_empty() {
        vec![template_type.to_string()]
    } else {
        template_hierarchy.to_vec()
    };
    let slugs: Vec<String> = hierarchy
        .iter()
        .map(|f| strip_template_file_suffix(f))
        .collect();

    // PHP `array_flip( $slugs )`: maps each slug to its last index in `$slugs`.
    let mut slug_priorities = std::collections::HashMap::new();
    for (idx, slug) in slugs.iter().enumerate() {
        slug_priorities.insert(slug.as_str(), idx);
    }

    let mut templates: Vec<BlockTemplate> = candidates
        .into_iter()
        .filter(|t| slug_priorities.contains_key(t.slug.as_str()))
        .collect();
    templates.sort_by_key(|t| slug_priorities[t.slug.as_str()]);

    let theme_base_path = format!("{stylesheet_dir}/");
    let parent_theme_base_path = format!("{template_dir}/");

    if fallback_template.starts_with(&theme_base_path)
        && !fallback_template.contains(&parent_theme_base_path)
    {
        let start = theme_base_path.len();
        if fallback_template.len() >= start + 4 {
            let fallback_slug = &fallback_template[start..fallback_template.len() - 4];
            if let Some(first) = templates.first()
                && first.slug == fallback_slug
                && first.source == "theme"
                && theme_file_owner(fallback_slug).as_deref() == Some(parent_theme_slug)
            {
                templates.remove(0);
            }
        }
    }

    templates.into_iter().next()
}

/// Output of `locate_block_template()`.
#[derive(Debug, Clone, PartialEq)]
pub struct LocateBlockTemplateResult {
    pub returned_path: String,
    pub current_template_id: Option<String>,
    pub current_template_content: Option<String>,
    pub json_response: Option<String>,
}

/// `locate_block_template( $template, $type, $templates )`.
#[allow(clippy::too_many_arguments)]
pub fn locate_block_template_with(
    template: &str,
    template_type: &str,
    templates: &[String],
    supports_block_templates: bool,
    is_user_logged_in: bool,
    is_find_template: bool,
    stylesheet_dir: &str,
    template_dir: &str,
    parent_theme_slug: &str,
    template_canvas_path: &str,
    candidates: Vec<BlockTemplate>,
    theme_file_owner: impl Fn(&str) -> Option<String>,
    theme_file_content: impl Fn(&str) -> Option<String>,
    edit_link_for: impl Fn(Option<i64>) -> String,
) -> LocateBlockTemplateResult {
    if !supports_block_templates {
        return LocateBlockTemplateResult {
            returned_path: template.to_string(),
            current_template_id: None,
            current_template_content: None,
            json_response: None,
        };
    }

    let mut narrowed = templates.to_vec();
    if !template.is_empty() {
        let stylesheet_prefix = format!("{stylesheet_dir}/");
        let template_prefix = format!("{template_dir}/");
        let relative = template
            .replace(&stylesheet_prefix, "")
            .replace(&template_prefix, "");
        if let Some(index) = narrowed.iter().position(|t| t == &relative) {
            narrowed.truncate(index + 1);
        } else {
            // PHP `array_search` returns `false`, and `false + 1` is `1`.
            narrowed.truncate(1);
        }
    }

    let block_template = resolve_block_template_from_candidates(
        template_type,
        &narrowed,
        template,
        stylesheet_dir,
        template_dir,
        parent_theme_slug,
        candidates,
        theme_file_owner,
    );

    if let Some(bt) = block_template {
        let current_template_id = Some(bt.id.clone());
        let current_template_content = if bt.content.is_empty() {
            if is_user_logged_in {
                Some(render_empty_block_template_warning(
                    &bt,
                    &edit_link_for(bt.wp_id),
                ))
            } else if bt.has_theme_file {
                Some(theme_file_content(&bt.slug).unwrap_or_default())
            } else {
                Some(bt.content.clone())
            }
        } else {
            Some(bt.content.clone())
        };
        let json_response = is_find_template.then(|| "success".to_string());
        LocateBlockTemplateResult {
            returned_path: template_canvas_path.to_string(),
            current_template_id,
            current_template_content,
            json_response,
        }
    } else {
        if !template.is_empty() {
            return LocateBlockTemplateResult {
                returned_path: template.to_string(),
                current_template_id: None,
                current_template_content: None,
                json_response: None,
            };
        }
        if template_type == "index" {
            LocateBlockTemplateResult {
                returned_path: template_canvas_path.to_string(),
                current_template_id: None,
                current_template_content: None,
                json_response: is_find_template.then(|| "error".to_string()),
            }
        } else {
            LocateBlockTemplateResult {
                returned_path: String::new(),
                current_template_id: None,
                current_template_content: None,
                json_response: None,
            }
        }
    }
}

/// `_block_template_add_skip_link` (pure HTML transform using `TagProcessor`
/// and `insert_before` semantics).
pub fn block_template_add_skip_link(template_html: &str) -> String {
    use wprs_html::tag_processor::{Attribute, AttributeValue, Query, TagProcessor};
    let bytes = template_html.as_bytes().to_vec();
    let mut processor = TagProcessor::new(bytes.clone());
    let site = Query {
        tag_name: Some(b"DIV".to_vec()),
        class_name: Some(b"wp-site-blocks".to_vec()),
        match_offset: 1,
        visit_closers: false,
    };
    if !processor.next_tag(Some(&site)) {
        return template_html.to_string();
    }
    processor.set_bookmark(b"skip_link_insertion_point");
    let main = Query {
        tag_name: Some(b"MAIN".to_vec()),
        class_name: None,
        match_offset: 1,
        visit_closers: false,
    };
    if !processor.next_tag(Some(&main)) {
        return template_html.to_string();
    }
    let id = match processor.get_attribute(b"id") {
        Some(Attribute::Value(id)) if !id.is_empty() => String::from_utf8_lossy(&id).into_owned(),
        _ => {
            processor.set_attribute(
                b"id",
                AttributeValue::Text(b"wp--skip-link--target".to_vec()),
            );
            "wp--skip-link--target".to_string()
        }
    };
    processor.seek(b"skip_link_insertion_point");
    let href = format!("#{}", esc_html_str(&id));
    let skip_link = format!(
        "<a class=\"skip-link screen-reader-text\" id=\"wp-skip-link\" href=\"{href}\">Skip to content</a>"
    );
    if let Some((start, _)) = processor.bookmark_span(b"skip_link_insertion_point") {
        processor.replace_span(start, 0, skip_link.as_bytes());
    }
    String::from_utf8_lossy(&processor.get_updated_html()).into_owned()
}
