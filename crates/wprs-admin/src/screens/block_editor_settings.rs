//! get_block_editor_settings() (wp-includes/block-editor.php) for the post
//! editor context, with get_default_block_editor_settings(),
//! get_allowed_mime_types() and get_block_editor_theme_styles().
use super::page::{Admin, lossy, option, option_bytes};
use super::{Result, require_unhooked, text, unsupported};
use crate::{Ctx, login};
use std::sync::{Arc, OnceLock};
use wprs_cache::{SharedGroup, SqlDepMask};
use wprs_hooks::HookContext as _;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{QueryContext as _, Row};

/// wp_max_upload_size(): min( upload_max_filesize, post_max_size ) of the
/// PHP configuration. wprs has no php.ini; the PHP defaults (2M and 8M)
/// apply.
pub const MAX_UPLOAD_SIZE: i64 = 2 * 1024 * 1024;

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

/// An ordered settings map with PHP array_merge semantics for string keys.
pub struct Settings(Vec<(String, Value)>);
impl Settings {
    fn set(&mut self, name: &str, value: Value) {
        match self.0.iter_mut().find(|(k, _)| k == name) {
            Some((_, v)) => *v = value,
            None => self.0.push((name.into(), value)),
        }
    }
    fn get(&self, name: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }
    fn remove(&mut self, name: &str) {
        self.0.retain(|(k, _)| k != name);
    }
    fn into_value(self) -> Value {
        let mut array = PhpArray::new();
        for (name, value) in self.0 {
            array.insert(key(&name), value);
        }
        Value::Array(array)
    }
}

fn assoc(pairs: Vec<(&str, Value)>) -> Value {
    let mut array = PhpArray::new();
    for (name, value) in pairs {
        array.insert(key(name), value);
    }
    Value::Array(array)
}
fn list(items: Vec<Value>) -> Value {
    let mut array = PhpArray::new();
    for (i, item) in items.into_iter().enumerate() {
        array.insert(Key::Int(i as i64), item);
    }
    Value::Array(array)
}

include!("mime_types.rs");

/// get_allowed_mime_types() for the current user.
pub fn allowed_mime_types_value(ctx: &mut Ctx, admin: &mut Admin) -> Result<Value> {
    allowed_mime_types(ctx, admin)
}

fn allowed_mime_types(ctx: &mut Ctx, admin: &mut Admin) -> Result<Value> {
    require_unhooked(ctx, "mime_types")?;
    require_unhooked(ctx, "upload_mimes")?;
    let unfiltered = admin.can(ctx, "unfiltered_html")?;
    static CACHED: OnceLock<(Value, Value)> = OnceLock::new();
    let (filtered_val, unfiltered_val) = CACHED.get_or_init(|| {
        let build = |allow_unfiltered: bool| {
            let mut out = PhpArray::new();
            for (ext, mime) in MIME_TYPES {
                if matches!(*ext, "swf" | "exe")
                    || (!allow_unfiltered && matches!(*ext, "htm|html" | "js"))
                {
                    continue;
                }
                out.insert(key(ext), text(mime.as_bytes()));
            }
            Value::Array(out)
        };
        (build(false), build(true))
    });
    Ok(if unfiltered {
        unfiltered_val.clone()
    } else {
        filtered_val.clone()
    })
}

/// get_option() as an integer, as `(int)` reads it.
fn int_option(ctx: &mut Ctx, name: &str) -> Result<i64> {
    Ok(match option(ctx, name)? {
        Value::Int(n) => n,
        Value::String(s) => text(&s).to_int(),
        Value::Bool(b) => i64::from(b),
        _ => 0,
    })
}

/// get_default_block_editor_settings().
fn default_settings(ctx: &mut Ctx, admin: &mut Admin) -> Result<Settings> {
    for hook in [
        "image_size_names_choose",
        "upload_size_limit",
        "intermediate_image_sizes",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let max_upload_size = if admin.can(ctx, "upload_files")? {
        MAX_UPLOAD_SIZE
    } else {
        0
    };
    let names = [
        ("thumbnail", "Thumbnail"),
        ("medium", "Medium"),
        ("large", "Large"),
        ("full", "Full Size"),
    ];
    let default_size = match option(ctx, "image_default_size")? {
        Value::String(s) if !s.is_empty() || true => lossy(&s),
        Value::Bool(false) => "large".into(),
        _ => return unsupported("non-string image_default_size"),
    };
    let default_size = if names.iter().any(|(slug, _)| *slug == default_size) {
        default_size
    } else {
        "large".into()
    };
    // wp_get_registered_image_subsizes() for the sizes named above.
    let mut dimensions = PhpArray::new();
    for name in ["thumbnail", "medium", "large"] {
        let width = int_option(ctx, &format!("{name}_size_w"))?;
        let height = int_option(ctx, &format!("{name}_size_h"))?;
        if width == 0 && height == 0 {
            continue;
        }
        let crop = option(ctx, &format!("{name}_crop"))?;
        let crop = match crop {
            Value::Array(a) if !a.is_empty() => return unsupported("positional image crops"),
            other => Value::Bool(other.to_bool()),
        };
        dimensions.insert(
            key(name),
            assoc(vec![
                ("width", Value::Int(width)),
                ("height", Value::Int(height)),
                ("crop", crop),
            ]),
        );
    }
    let mut settings = Settings(Vec::new());
    settings.set("alignWide", Value::Bool(false));
    settings.set("allowedBlockTypes", Value::Bool(true));
    settings.set("allowedMimeTypes", allowed_mime_types(ctx, admin)?);
    static DEFAULT_EDITOR_STYLES: OnceLock<Value> = OnceLock::new();
    let default_styles = DEFAULT_EDITOR_STYLES
        .get_or_init(|| {
            list(vec![assoc(vec![(
                "css",
                text(
                    include_str!(
                        "../../../../assets/wp-includes/css/dist/block-editor/default-editor-styles.css"
                    )
                    .as_bytes(),
                ),
            )])])
        })
        .clone();
    settings.set("defaultEditorStyles", default_styles);
    settings.set("blockCategories", Value::Null);
    settings.set("isRTL", Value::Bool(false));
    settings.set("imageDefaultSize", text(default_size.as_bytes()));
    settings.set("imageDimensions", Value::Array(dimensions));
    settings.set("imageEditing", Value::Bool(true));
    settings.set(
        "imageSizes",
        list(
            names
                .iter()
                .map(|(slug, name)| {
                    assoc(vec![
                        ("slug", text(slug.as_bytes())),
                        ("name", text(name.as_bytes())),
                    ])
                })
                .collect(),
        ),
    );
    settings.set("maxUploadFileSize", Value::Int(max_upload_size));
    settings.set(
        "__experimentalDashboardLink",
        Value::String(login::admin_url(ctx, "/", "admin")?),
    );
    settings.set("__unstableGalleryWithImageBlocks", Value::Bool(true));
    // get_classic_theme_supports_block_editor_settings(): no bundled block
    // theme declares these supports.
    if wprs_theme::classic::loaded(ctx).is_none() {
        for name in [
            "disableCustomColors",
            "disableCustomFontSizes",
            "disableCustomGradients",
            "disableLayoutStyles",
            "enableCustomLineHeight",
            "enableCustomSpacing",
            "enableCustomUnits",
        ] {
            settings.set(name, Value::Bool(false));
        }
        return Ok(settings);
    }
    use wprs_theme::classic::supports::get_theme_support;
    settings.set("alignWide", get_theme_support(ctx, "align-wide", &[]));
    for (name, feature) in [
        ("disableCustomColors", "disable-custom-colors"),
        ("disableCustomFontSizes", "disable-custom-font-sizes"),
        ("disableCustomGradients", "disable-custom-gradients"),
        ("disableLayoutStyles", "disable-layout-styles"),
        ("enableCustomLineHeight", "custom-line-height"),
        ("enableCustomSpacing", "custom-spacing"),
        ("enableCustomUnits", "custom-units"),
    ] {
        let value = get_theme_support(ctx, feature, &[]);
        settings.set(name, value);
    }
    for (name, feature) in [
        ("colors", "editor-color-palette"),
        ("fontSizes", "editor-font-sizes"),
        ("gradients", "editor-gradient-presets"),
        ("spacingSizes", "editor-spacing-sizes"),
    ] {
        // current( (array) get_theme_support( $feature ) ).
        let first = match get_theme_support(ctx, feature, &[]) {
            Value::Array(values) => values
                .iter()
                .next()
                .map_or(Value::Bool(false), |(_, v)| v.clone()),
            Value::Null => Value::Bool(false),
            Value::Object { .. } => return unsupported("object theme supports"),
            scalar => scalar,
        };
        if !matches!(first, Value::Bool(false)) {
            settings.set(name, first);
        }
    }
    Ok(settings)
}

/// get_block_editor_settings( $custom_settings, $block_editor_context ).
/// A WP_Block_Editor_Context, with the `$post_ID` global the post editor
/// sets (wp_get_post_content_block_attributes reads it).
pub struct EditorContext<'a> {
    pub name: &'static str,
    pub post: Option<&'a Row>,
    pub post_id: Option<&'a Row>,
}

struct CachedThemeEditorBundle {
    styles: Value,
    entries: Vec<(&'static str, Value)>,
    features: Value,
}

fn compute_theme_editor_bundle(ctx: &mut Ctx) -> Result<Arc<CachedThemeEditorBundle>> {
    require_unhooked(ctx, "wp_theme_json_get_style_nodes")?;
    let classic = wprs_theme::classic::loaded(ctx).is_some();
    let mask = SqlDepMask::single(SharedGroup::Options)
        .with(SharedGroup::Posts)
        .with(SharedGroup::Terms)
        .with(SharedGroup::ObjectTerms);
    let cacheable = !classic
        && ctx.cache.shared_active()
        && !ctx.connection.is_dirty_session()
        && [
            "wp_theme_json_data_default",
            "wp_theme_json_data_blocks",
            "wp_theme_json_data_theme",
            "wp_theme_json_data_user",
            "wp_get_custom_css",
            "theme_file_uri",
            "stylesheet_directory_uri",
            "template_directory_uri",
            "theme_mod_custom_css_post_id",
        ]
        .iter()
        .all(|h| !ctx.hooks().has(h, None, None).to_bool());
    let cache_key = if cacheable {
        let prefix = ctx.table_prefix();
        let host = String::from_utf8_lossy(&ctx.request_host);
        let key = format!("editor_theme_bundle:{prefix}:{host}");
        if let Some(hit) = ctx
            .cache
            .get_dep_derived::<CachedThemeEditorBundle>(&key, mask)
        {
            return Ok(hit);
        }
        Some(key)
    } else {
        None
    };
    let stamp = cache_key.as_ref().and_then(|_| ctx.cache.dep_stamp(mask));
    let merged = wprs_theme::global_styles::merged(ctx).map_err(|e| e.to_string())?;
    let mut styles = Vec::new();
    for (css, kind) in [
        (wprs_theme::stylesheet::variables(&merged), "presets"),
        (wprs_theme::stylesheet::presets(&merged), "presets"),
        (wprs_theme::stylesheet::styles(&merged), "theme"),
    ] {
        let css = css.map_err(|e| e.to_string())?;
        if !css.is_empty() {
            styles.push(assoc(vec![
                ("css", text(css.as_bytes())),
                ("__unstableType", text(kind.as_bytes())),
                ("isGlobalStyles", Value::Bool(true)),
            ]));
        }
    }
    // wp_get_custom_css(): the Customizer's custom_css post.
    styles.push(assoc(vec![
        ("css", text(&custom_css(ctx)?)),
        ("__unstableType", text(b"user")),
        ("isGlobalStyles", Value::Bool(false)),
    ]));
    let custom_global = merged["styles"]["css"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    styles.push(assoc(vec![
        ("css", text(custom_global.as_bytes())),
        ("__unstableType", text(b"user")),
        ("isGlobalStyles", Value::Bool(true)),
    ]));
    styles.extend(theme_styles(ctx)?);
    // block_editor_settings_all: WP_Duotone::add_editor_settings (10).
    styles.extend(duotone_editor_styles(&merged)?);

    let mut features = merged["settings"].clone();
    let pick = |features: &serde_json::Value, path: &[&str]| -> Option<serde_json::Value> {
        let value = path.iter().fold(features, |v, k| &v[*k]);
        let value = value
            .get("custom")
            .or_else(|| value.get("theme"))
            .or_else(|| value.get("default"))?;
        Some(value.clone())
    };
    let isset = |features: &serde_json::Value, path: &[&str]| {
        !path.iter().fold(features, |v, k| &v[*k]).is_null()
    };
    let mut entries: Vec<(&'static str, Value)> = Vec::with_capacity(12);
    if isset(&features, &["color", "palette"]) {
        entries.push((
            "colors",
            pick(&features, &["color", "palette"]).map_or(Value::Null, Value::from_json),
        ));
    }
    if isset(&features, &["color", "gradients"]) {
        entries.push((
            "gradients",
            pick(&features, &["color", "gradients"]).map_or(Value::Null, Value::from_json),
        ));
    }
    if isset(&features, &["typography", "fontSizes"]) {
        entries.push((
            "fontSizes",
            pick(&features, &["typography", "fontSizes"]).map_or(Value::Null, Value::from_json),
        ));
    }
    let take = |features: &mut serde_json::Value, group: &str, name: &str| {
        let value = features[group].get(name).cloned()?;
        if value.is_null() {
            return None;
        }
        features[group].as_object_mut()?.shift_remove(name);
        Some(value)
    };
    let not = |v: serde_json::Value| Value::Bool(!Value::from_json(v).to_bool());
    if let Some(v) = take(&mut features, "color", "custom") {
        entries.push(("disableCustomColors", not(v)));
    }
    if let Some(v) = take(&mut features, "color", "customGradient") {
        entries.push(("disableCustomGradients", not(v)));
    }
    if let Some(v) = take(&mut features, "typography", "customFontSize") {
        entries.push(("disableCustomFontSizes", not(v)));
    }
    if let Some(v) = take(&mut features, "typography", "lineHeight") {
        entries.push(("enableCustomLineHeight", Value::from_json(v)));
    }
    if let Some(v) = take(&mut features, "spacing", "units") {
        entries.push(("enableCustomUnits", Value::from_json(v)));
    }
    if let Some(v) = take(&mut features, "spacing", "padding") {
        entries.push(("enableCustomSpacing", Value::from_json(v)));
    }
    if let Some(v) = take(&mut features, "spacing", "customSpacingSize") {
        entries.push(("disableCustomSpacingSizes", not(v)));
    }
    if isset(&features, &["spacing", "spacingSizes"]) {
        entries.push((
            "spacingSizes",
            pick(&features, &["spacing", "spacingSizes"]).map_or(Value::Null, Value::from_json),
        ));
    }
    let bundle = Arc::new(CachedThemeEditorBundle {
        styles: list(styles),
        entries,
        features: Value::from_json(features),
    });
    if let (Some(key), Some(expected)) = (cache_key, stamp)
        && !ctx.connection.is_dirty_session()
    {
        ctx.cache
            .set_dep_derived(key, Arc::clone(&bundle), expected);
    }
    Ok(bundle)
}

pub fn get_block_editor_settings(
    ctx: &mut Ctx,
    admin: &mut Admin,
    context: &EditorContext<'_>,
    custom: Vec<(String, Value)>,
) -> Result<Value> {
    for hook in [
        "allowed_block_types_all",
        "allowed_block_types",
        "block_editor_settings_all",
        "block_editor_settings",
        "should_load_block_editor_scripts_and_styles",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let mut settings = default_settings(ctx, admin)?;
    settings.set("allowedBlockTypes", Value::Bool(true));
    settings.set(
        "blockCategories",
        super::edit_form_blocks::block_categories(),
    );
    for (name, value) in custom {
        settings.set(&name, value);
    }
    static BINDINGS_ATTRS: OnceLock<Value> = OnceLock::new();
    let bindings_attrs = BINDINGS_ATTRS
        .get_or_init(|| {
            let data = wprs_blocks::editor_data::get();
            Value::from_json(data["bindings_supported_attributes"].clone())
        })
        .clone();
    settings.set(
        "__experimentalBlockBindingsSupportedAttributes",
        bindings_attrs,
    );
    let bundle = compute_theme_editor_bundle(ctx)?;
    settings.set("styles", bundle.styles.clone());
    // __experimentalFeatures takes its place here; its value is final below.
    settings.set("__experimentalFeatures", Value::Null);
    for (name, val) in &bundle.entries {
        settings.set(name, val.clone());
    }
    settings.set("__experimentalFeatures", bundle.features.clone());
    settings.set(
        "__unstableResolvedAssets",
        super::iframe_assets::iframed_editor_assets(ctx, admin)?,
    );
    let block_theme = wprs_theme::classic::loaded(ctx).is_none();
    settings.set("__unstableIsBlockBasedTheme", Value::Bool(block_theme));
    settings.set("localAutosaveInterval", Value::Int(15));
    settings.set(
        "disableLayoutStyles",
        Value::Bool(
            wprs_theme::theme_info::current_theme_supports(ctx, "disable-layout-styles")
                .map_err(|e| e.to_string())?,
        ),
    );
    settings.set(
        "__experimentalDiscussionSettings",
        discussion_settings(ctx)?,
    );
    // wp_get_post_content_block_attributes(): null unless a block theme.
    if block_theme
        && let Some(post) = context.post_id
        && let Some(attributes) = post_content_attributes(ctx, post)?
    {
        settings.set("postContentAttributes", attributes);
    }
    // edit_block_binding: edit_post for a post context, edit_theme_options
    // in the site editor, do_not_allow otherwise.
    let can_bind = match context.post {
        Some(post) => {
            let id = wprs_query::wp_query::post_id(post);
            wprs_auth::capabilities::current_user_can(ctx, b"edit_post", &[Value::Int(id)])
                .map_err(|e| e.to_string())?
        }
        None if context.name == "core/edit-site" => admin.can(ctx, "edit_theme_options")?,
        None => false,
    };
    settings.set("canUpdateBlockBindings", Value::Bool(can_bind));
    settings.set("canEditCSS", Value::Bool(admin.can(ctx, "edit_css")?));
    let _ = settings.get("styles");
    settings.remove("__unused");
    Ok(settings.into_value())
}

/// wp_get_custom_css(): the active theme's custom_css post content, through
/// wp_get_custom_css_post(), which caches the lookup in the
/// custom_css_post_id theme mod (-1 when no post exists).
fn custom_css(ctx: &mut Ctx) -> Result<Vec<u8>> {
    require_unhooked(ctx, "wp_get_custom_css")?;
    let stylesheet = option_bytes(ctx, "stylesheet")?;
    let p = wprs_query::QueryContext::table_prefix(ctx);
    let post_id = super::theme_switch::theme_mod(ctx, "custom_css_post_id")?;
    let mut content = None;
    if post_id.to_int() > 0 {
        let rows = wprs_query::QueryContext::query_column(
            ctx,
            &format!(
                "SELECT post_content FROM {p}posts WHERE ID = {} LIMIT 1",
                post_id.to_int()
            ),
        )
        .map_err(|e| e.to_string())?;
        content = rows.into_iter().next();
    }
    if content.is_none() && post_id != Value::Int(-1) {
        // The WP_Query: any registered status, name = sanitize_title(),
        // newest first.
        if lossy(&stylesheet)
            .bytes()
            .any(|b| !(b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'))
        {
            return unsupported("custom CSS lookups for stylesheets sanitize_title() changes");
        }
        let rows = wprs_query::QueryContext::query_rows(
            ctx,
            &format!(
                "SELECT ID, post_content FROM {p}posts WHERE post_type = 'custom_css' AND post_name = '{}' ORDER BY post_date DESC LIMIT 1",
                lossy(&stylesheet)
            ),
        )
        .map_err(|e| e.to_string())?;
        let found = rows.into_iter().next();
        let id = match &found {
            Some(row) => Value::Int(wprs_query::wp_query::post_id(row)),
            None => Value::Int(-1),
        };
        super::theme_switch::set_theme_mod(ctx, "custom_css_post_id", id)?;
        content = found.map(|row| wprs_feeds::content::field(&row, "post_content"));
    }
    if content.is_some_and(|c| !c.is_empty()) {
        return unsupported("Customizer custom CSS");
    }
    Ok(Vec::new())
}

/// get_block_editor_theme_styles(): the theme's add_editor_style() sheets.
pub fn theme_styles(ctx: &mut Ctx) -> Result<Vec<Value>> {
    if wprs_theme::classic::loaded(ctx).is_some() {
        let styles =
            wprs_theme::classic::block_editor_theme_styles(ctx).map_err(|e| e.to_string())?;
        return Ok(styles
            .into_iter()
            .map(|(css, base)| {
                assoc(vec![
                    ("css", text(css.as_bytes())),
                    ("baseURL", text(base.as_bytes())),
                    ("__unstableType", text(b"theme")),
                    ("isGlobalStyles", Value::Bool(false)),
                ])
            })
            .collect());
    }
    let (_, Some(theme)) = wprs_theme::bundled::current(ctx).map_err(|e| e.to_string())? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for path in theme.editor_styles {
        let css = match (theme.stylesheet, *path) {
            ("twentytwentyfive", "assets/css/editor-style.css") => {
                include_str!(
                    "../../../../wp-content/themes/twentytwentyfive/assets/css/editor-style.css"
                )
            }
            ("ipsum", "style.css") => {
                include_str!("../../../../wp-content/themes/ipsum/style.css")
            }
            ("ipsum", "assets/css/editor-style.css") => {
                include_str!("../../../../wp-content/themes/ipsum/assets/css/editor-style.css")
            }
            _ => return unsupported("this theme's editor styles"),
        };
        let uri = wprs_theme::patterns::template_directory_uri(ctx).map_err(|e| e.to_string())?;
        out.push(assoc(vec![
            ("css", text(css.as_bytes())),
            ("baseURL", text(format!("{uri}/{path}").as_bytes())),
            ("__unstableType", text(b"theme")),
            ("isGlobalStyles", Value::Bool(false)),
        ]));
    }
    Ok(out)
}

/// The __experimentalDiscussionSettings values (raw option values).
fn discussion_settings(ctx: &mut Ctx) -> Result<Value> {
    let mut pairs = Vec::new();
    for (name, option_name) in [
        ("commentOrder", "comment_order"),
        ("commentsPerPage", "comments_per_page"),
        ("defaultCommentsPage", "default_comments_page"),
        ("pageComments", "page_comments"),
        ("threadComments", "thread_comments"),
        ("threadCommentsDepth", "thread_comments_depth"),
        ("defaultCommentStatus", "default_comment_status"),
    ] {
        pairs.push((name, option(ctx, option_name)?));
    }
    // get_avatar_url( '', size 96, force_default, default avatar_default ).
    for hook in ["pre_get_avatar_data", "get_avatar_data", "get_avatar_url"] {
        require_unhooked(ctx, hook)?;
    }
    let default = lossy(&option_bytes(ctx, "avatar_default")?);
    let rating = lossy(&option_bytes(ctx, "avatar_rating")?);
    if !default
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || !rating.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return unsupported("avatar defaults that need URL encoding");
    }
    let default = match default.as_str() {
        "mystery" | "mm" | "mysteryman" => "mm".to_string(),
        "gravatar_default" => return unsupported("the gravatar_default avatar"),
        other => other.to_string(),
    };
    let url = format!(
        "https://secure.gravatar.com/avatar/?s=96&d={default}&f=y&r={}",
        rating.to_ascii_lowercase()
    );
    pairs.push(("avatarURL", text(url.as_bytes())));
    Ok(assoc(pairs))
}

/// wp_get_post_content_block_attributes(): the post-content block's
/// attributes in the post's template.
fn post_content_attributes(ctx: &mut Ctx, post: &Row) -> Result<Option<Value>> {
    let id = wprs_query::wp_query::post_id(post);
    let post_type = lossy(&wprs_feeds::content::field(post, "post_type"));
    // get_page_template_slug().
    let p = wprs_query::QueryContext::table_prefix(ctx);
    let meta = wprs_query::QueryContext::query_column(
        ctx,
        &format!("SELECT meta_value FROM {p}postmeta WHERE post_id = {id} AND meta_key = '_wp_page_template' ORDER BY meta_id LIMIT 1"),
    )
    .map_err(|e| e.to_string())?;
    let slug = match meta.first() {
        Some(slug) if !slug.is_empty() && slug != b"default" => {
            return unsupported("posts with a page template");
        }
        _ => {
            // The theme has single and page templates (get_block_templates()).
            if post_type == "page" {
                "page"
            } else {
                "single"
            }
        }
    };
    let (_, Some(theme)) = wprs_theme::bundled::current(ctx).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let Some(template) = wprs_theme::template::get_block_template(
        ctx,
        &format!("{}//{slug}", theme.stylesheet),
        "wp_template",
    )
    .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let blocks = wprs_blocks::Parser::new(template.content.as_bytes()).parse();
    fn first(blocks: &[wprs_blocks::Block]) -> Option<&wprs_blocks::Block> {
        for block in blocks {
            if block.name.as_deref() == Some(b"core/post-content") {
                return Some(block);
            }
            if let Some(found) = first(&block.inner_blocks) {
                return Some(found);
            }
        }
        None
    }
    Ok(first(&blocks).map(|block| block.attrs.clone()))
}

/// (string) of `$int / 255` (an int when divisible, else a float).
fn channel(value: i64) -> String {
    if value % 255 == 0 {
        (value / 255).to_string()
    } else {
        wprs_php::storage::php_float_string(value as f64 / 255.0)
    }
}

/// WP_Duotone::colord_parse_hex; other color syntaxes refuse.
fn parse_hex(color: &str) -> Result<[String; 4]> {
    let Some(hex) = color
        .strip_prefix('#')
        .filter(|h| (3..=8).contains(&h.len()) && h.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        return unsupported("duotone colors that are not hex strings");
    };
    let byte = |s: &str| i64::from_str_radix(s, 16).unwrap_or(0);
    let alpha = |v: i64| {
        let rounded = ((v as f64 / 255.0) * 100.0).round() / 100.0;
        wprs_php::storage::php_float_string(rounded)
    };
    let h: Vec<char> = hex.chars().collect();
    if h.len() <= 4 {
        let pair = |c: char| byte(&format!("{c}{c}"));
        let a = if h.len() == 4 {
            alpha(pair(h[3]))
        } else {
            "1".into()
        };
        return Ok([
            channel(pair(h[0])),
            channel(pair(h[1])),
            channel(pair(h[2])),
            a,
        ]);
    }
    if h.len() == 6 || h.len() == 8 {
        let a = if h.len() == 8 {
            alpha(byte(&hex[6..8]))
        } else {
            "1".into()
        };
        return Ok([
            channel(byte(&hex[0..2])),
            channel(byte(&hex[2..4])),
            channel(byte(&hex[4..6])),
            a,
        ]);
    }
    unsupported("duotone hex colors of 5 or 7 digits")
}

/// WP_Duotone::add_editor_settings: the duotone filter SVGs and their CSS
/// custom properties for every global styles duotone preset.
fn duotone_editor_styles(merged: &serde_json::Value) -> Result<Vec<Value>> {
    let mut presets: Vec<(String, serde_json::Value)> = Vec::new();
    if let Some(origins) = merged["settings"]["color"]["duotone"].as_object() {
        for presets_list in origins.values() {
            for preset in presets_list.as_array().into_iter().flatten() {
                let slug = preset["slug"].as_str().unwrap_or_default();
                let id = format!(
                    "wp-duotone-{}",
                    wprs_theme::stylesheet::kebab_case(slug).map_err(|e| e.to_string())?
                );
                match presets.iter_mut().find(|(k, _)| *k == id) {
                    Some((_, existing)) => *existing = preset.clone(),
                    None => presets.push((id, preset.clone())),
                }
            }
        }
    }
    if presets.is_empty() {
        return Ok(Vec::new());
    }
    let mut svgs = String::new();
    let mut css = String::from(":root{");
    for (id, preset) in &presets {
        let mut values: [Vec<String>; 4] = Default::default();
        let colors = &preset["colors"];
        if let Some(colors) = colors.as_array() {
            for color in colors {
                let parsed = parse_hex(color.as_str().unwrap_or_default())?;
                for (i, v) in parsed.into_iter().enumerate() {
                    values[i].push(v);
                }
            }
        }
        if id.contains(['"', '<', '>', '&', '\'']) {
            return unsupported("duotone slugs needing escaping");
        }
        svgs.push_str(&format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 0 0\" width=\"0\" height=\"0\" focusable=\"false\" role=\"none\" style=\"visibility: hidden; position: absolute; left: -9999px; overflow: hidden;\" ><defs><filter id=\"{id}\"><feColorMatrix color-interpolation-filters=\"sRGB\" type=\"matrix\" values=\" .299 .587 .114 0 0 .299 .587 .114 0 0 .299 .587 .114 0 0 .299 .587 .114 0 0 \" /><feComponentTransfer color-interpolation-filters=\"sRGB\" ><feFuncR type=\"table\" tableValues=\"{}\" /><feFuncG type=\"table\" tableValues=\"{}\" /><feFuncB type=\"table\" tableValues=\"{}\" /><feFuncA type=\"table\" tableValues=\"{}\" /></feComponentTransfer><feComposite in2=\"SourceGraphic\" operator=\"in\" /></filter></defs></svg>", values[0].join(" "), values[1].join(" "), values[2].join(" "), values[3].join(" ")));
        let slug = preset["slug"].as_str().unwrap_or_default();
        let property = format!(
            "--wp--preset--duotone--{}",
            wprs_theme::stylesheet::kebab_case(slug).map_err(|e| e.to_string())?
        );
        let value = match colors.as_str() {
            Some(s) => s.to_string(),
            None => format!("url(#{id})"),
        };
        css.push_str(&format!("{property}:{value};"));
    }
    css.push('}');
    Ok(vec![
        assoc(vec![
            ("assets", text(svgs.as_bytes())),
            ("__unstableType", text(b"svgs")),
            ("isGlobalStyles", Value::Bool(false)),
        ]),
        assoc(vec![
            ("css", text(css.as_bytes())),
            ("__unstableType", text(b"presets")),
            ("isGlobalStyles", Value::Bool(false)),
        ]),
    ])
}
