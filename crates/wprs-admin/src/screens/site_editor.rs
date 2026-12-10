//! wp-admin/site-editor.php: the Site Editor screen (Appearance > Editor),
//! from its capability check and legacy-URL redirects through the editor
//! settings, REST preload data and enqueues to the page markup.
use super::block_editor_settings::{EditorContext, get_block_editor_settings};
use super::edit_form_blocks::{
    add_query_arg, block_categories, block_categories_script, block_editor_rest_api_preload,
    editor_registry_scripts, enqueue_block_editor_assets, json, template_part_areas,
    user_global_styles_post_id,
};
use super::page::{self, Admin, lossy, option};
use super::routes::Screen;
use super::{Result, menu, require_unhooked, text, unsupported};
use crate::{Ctx, login};
use std::sync::Arc;
use wprs_cache::{SharedGroup, SqlDepMask};
use wprs_feeds::Response;
use wprs_hooks::HookContext as _;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{QueryContext as _, Row};
use wprs_theme::ThemeContext as _;

fn assoc(pairs: Vec<(&str, Value)>) -> Value {
    let mut array = PhpArray::new();
    for (name, value) in pairs {
        array.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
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

/// The `$_GET` arguments the screen reads.
struct Request {
    get: PhpArray,
}

impl Request {
    fn string(&self, name: &str) -> Option<&[u8]> {
        match self.get.get(&Key::from_bytes(name.as_bytes().to_vec())) {
            Some(Value::String(s)) => Some(s),
            _ => None,
        }
    }
    fn isset(&self, name: &str) -> bool {
        self.get
            .get(&Key::from_bytes(name.as_bytes().to_vec()))
            .is_some()
    }
    /// PHP empty() of the argument.
    fn empty(&self, name: &str) -> bool {
        self.string(name).is_none_or(|s| s.is_empty() || s == b"0")
    }
}

/// _wp_get_site_editor_redirection_url(): the new location, or None.
fn redirection(ctx: &mut Ctx, request: &Request, query: &str) -> Result<Option<Vec<u8>>> {
    if request.isset("p") || query.is_empty() {
        return Ok(None);
    }
    let uri = ctx.request_uri.clone();
    let post_type = request.string("postType");
    let path = request.string("path");
    let is = |value: Option<&[u8]>, expected: &str| value == Some(expected.as_bytes());
    let post_id = request
        .string("postId")
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    let new_p = |prefix: &str| {
        let mut p = prefix.as_bytes().to_vec();
        p.extend_from_slice(&post_id);
        Value::String(p)
    };
    let f = Value::Bool(false);
    // ( $add, $remove ) pairs per rule, in the pinned order.
    let (add, remove): (Vec<(&str, Value)>, Vec<&str>) = if is(post_type, "wp_navigation")
        && !request.empty("postId")
    {
        (
            vec![("p", new_p("/wp_navigation/"))],
            vec!["postType", "postId"],
        )
    } else if is(post_type, "wp_navigation") {
        (vec![("p", text(b"/navigation"))], vec!["postType"])
    } else if is(path, "/wp_global_styles") {
        (vec![("p", text(b"/styles"))], vec!["path"])
    } else if is(post_type, "page") && (request.empty("canvas") || request.empty("postId")) {
        (vec![("p", text(b"/page"))], vec!["postType"])
    } else if is(post_type, "page") && !request.empty("postId") {
        (vec![("p", new_p("/page/"))], vec!["postType", "postId"])
    } else if is(post_type, "wp_template") && (request.empty("canvas") || request.empty("postId")) {
        (vec![("p", text(b"/template"))], vec!["postType"])
    } else if is(post_type, "wp_template") && !request.empty("postId") {
        (
            vec![("p", new_p("/wp_template/"))],
            vec!["postType", "postId"],
        )
    } else if is(post_type, "wp_block") && (request.empty("canvas") || request.empty("postId")) {
        (vec![("p", text(b"/pattern"))], vec!["postType"])
    } else if is(post_type, "wp_block") && !request.empty("postId") {
        (vec![("p", new_p("/wp_block/"))], vec!["postType", "postId"])
    } else if is(post_type, "wp_template_part")
        && (request.empty("canvas") || request.empty("postId"))
    {
        (vec![("p", text(b"/pattern"))], vec![])
    } else if is(post_type, "wp_template_part") && !request.empty("postId") {
        (
            vec![("p", new_p("/wp_template_part/"))],
            vec!["postType", "postId"],
        )
    } else if is(path, "/wp_template_part/all") {
        (
            vec![
                ("p", text(b"/pattern")),
                ("postType", text(b"wp_template_part")),
            ],
            vec!["path"],
        )
    } else if is(path, "/page") {
        (vec![("p", text(b"/page"))], vec!["path"])
    } else if is(path, "/wp_template") {
        (vec![("p", text(b"/template"))], vec!["path"])
    } else if is(path, "/patterns") {
        (vec![("p", text(b"/pattern"))], vec!["path"])
    } else if is(path, "/navigation") {
        (vec![("p", text(b"/navigation"))], vec!["path"])
    } else {
        (vec![("p", text(b"/"))], vec![])
    };
    // remove_query_arg( $keys ) on the request URI, then add_query_arg().
    let removals: Vec<(&str, Value)> = remove.iter().map(|k| (*k, f.clone())).collect();
    let base = if removals.is_empty() {
        uri
    } else {
        login::add_query_arg(ctx, &removals, &uri)?
    };
    Ok(Some(login::add_query_arg(ctx, &add, &base)?))
}

fn load_post(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    if id <= 0 {
        return Ok(None);
    }
    let p = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!("SELECT * FROM {p}posts WHERE ID = {id} LIMIT 1"))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

/// The screens this module serves.
pub(crate) const SCREENS: &[Screen] = &[Screen::get("site-editor.php", |ctx, _, query| {
    serve(ctx, query)
})];

pub(crate) fn serve(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let get = wprs_php::functions::parse_str(query.as_bytes())
        .ok_or("site-editor.php with array arguments")?;
    if get.iter().any(|(_, v)| !matches!(v, Value::String(_))) {
        return unsupported("site-editor.php with array arguments");
    }
    let request = Request { get };
    let mut admin = match super::screens::bootstrap(ctx, "site-editor.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if !admin.can(ctx, "edit_theme_options")? {
        return super::screens::die(
            ctx,
            &admin,
            "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to edit theme options on this site.</p>",
            None,
            403,
        );
    }
    if let Some(location) = redirection(ctx, &request, query)? {
        // wp_safe_redirect(): the location is a path on this site.
        require_unhooked(ctx, "wp_safe_redirect_fallback")?;
        let headers = page::response_headers(ctx, &admin)?;
        return login::redirect(ctx, headers, location, 302);
    }
    // wp_initialize_theme_preview_hooks() (wp-includes/theme-previews.php):
    // when ?wp_theme_preview=<slug> is present and the user can switch themes,
    // preview the requested bundled block theme for this request.
    let previewing_theme = if let Some(preview_raw) = request.string("wp_theme_preview")
        && !preview_raw.is_empty()
        && admin.can(ctx, "switch_themes")?
        && let Ok(preview_slug) = std::str::from_utf8(preview_raw)
        && let Some(preview_theme) = wprs_theme::bundled::by_stylesheet(preview_slug)
    {
        ctx.theme_state().dropin_stylesheet = None;
        ctx.theme_state().global_data = None;
        let slug_bytes = preview_theme.stylesheet.as_bytes().to_vec();
        for hook in ["pre_option_stylesheet", "pre_option_template"] {
            let bytes = slug_bytes.clone();
            ctx.hooks().add(
                hook,
                "wp_get_theme_preview_path",
                10,
                wprs_hooks::Callback {
                    function: Arc::new(move |_ctx: &mut Ctx, _args: &[Value]| {
                        Value::String(bytes.clone())
                    }),
                    accepted_args: 1,
                },
            );
        }
        true
    } else {
        false
    };
    admin.title = "Editor".into();
    admin.parent_file = "themes.php".into();
    admin.screen.set_block_editor(true);
    admin.admin_body_class.push_str(" is-fullscreen-mode");
    let content = prepare(ctx, &mut admin, &request, previewing_theme)?;
    let content = match content {
        Ok(content) => content,
        Err(message) => return super::screens::die(ctx, &admin, &message, None, 500),
    };
    let menu_html = menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    body.extend(content.into_bytes());
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// site-editor.php between the redirect and admin-header.php; Err for the
/// wp_die() of an invalid post type.
fn prepare(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
    previewing_theme: bool,
) -> Result<std::result::Result<String, String>> {
    for hook in ["default_template_types", "default_wp_template_part_areas"] {
        require_unhooked(ctx, hook)?;
    }
    let template_types = list(
        wprs_theme::block_templates::default_template_types()
            .into_iter()
            .map(|(slug, title, description)| {
                assoc(vec![
                    ("title", text(title.as_bytes())),
                    ("description", text(description.as_bytes())),
                    ("slug", text(slug.as_bytes())),
                ])
            })
            .collect(),
    );
    // The context's post: a numeric postId, or p=/page/<id>.
    let mut post = None;
    if !request.empty("postId")
        && let Some(id) = request.string("postId")
    {
        let id = lossy(id);
        if !id.bytes().all(|b| b.is_ascii_digit()) {
            return unsupported("non-integer numeric postId arguments");
        }
        post = load_post(ctx, id.parse().unwrap_or(0))?;
    } else if let Some(p) = request.string("p")
        && let Some(id) = p.strip_prefix(b"/page/")
        && !id.is_empty()
        && id.iter().all(u8::is_ascii_digit)
    {
        post = load_post(ctx, lossy(id).parse().unwrap_or(0))?;
    }
    let (stylesheet, bundled) = wprs_theme::bundled::current(ctx).map_err(|e| e.to_string())?;
    let classic = wprs_theme::classic::loaded(ctx).is_some();
    let settings_mask = SqlDepMask::single(SharedGroup::Options)
        .with(SharedGroup::Posts)
        .with(SharedGroup::PostMeta)
        .with(SharedGroup::Terms)
        .with(SharedGroup::ObjectTerms)
        .with(SharedGroup::Users)
        .with(SharedGroup::UserMeta);
    let can_cache_init = post.is_none()
        && !classic
        && !previewing_theme
        && bundled.is_some()
        && ctx.cache.shared_active()
        && !ctx.connection.is_dirty_session()
        && admin.styles.text_direction == "ltr"
        && [
            "allowed_block_types_all",
            "allowed_block_types",
            "block_editor_settings_all",
            "block_editor_settings",
            "should_load_block_editor_scripts_and_styles",
            "image_size_names_choose",
            "upload_size_limit",
            "intermediate_image_sizes",
            "mime_types",
            "upload_mimes",
            "wp_theme_json_get_style_nodes",
            "wp_theme_json_data_default",
            "wp_theme_json_data_blocks",
            "wp_theme_json_data_theme",
            "wp_theme_json_data_user",
            "wp_get_custom_css",
            "wp_print_styles",
            "wp_print_scripts",
            "wp_print_footer_scripts",
            "style_loader_tag",
            "script_loader_tag",
            "enqueue_block_assets",
            "style_loader_src",
            "script_loader_src",
            "print_styles_array",
            "print_scripts_array",
            "wp_script_attributes",
            "wp_inline_script_attributes",
            "attribute_escape",
            "site_url",
        ]
        .iter()
        .all(|h| !ctx.hooks().has(h, None, None).to_bool());

    let cached_init_key = if can_cache_init {
        let concat = wprs_scripts::script_concat_settings(ctx, true).map_err(|e| e.to_string())?;
        let prefix = ctx.table_prefix();
        let host = String::from_utf8_lossy(&ctx.request_host);
        Some(format!(
            "site_editor_init_js:{prefix}:{}:{host}:{}:{}",
            admin.user_id,
            usize::from(concat.concatenate_scripts),
            usize::from(concat.compress_scripts),
        ))
    } else {
        None
    };

    let (init_js, custom_categories): (Arc<str>, Option<Value>) = if let Some(key) =
        &cached_init_key
        && let Some(hit) = ctx.cache.get_dep_derived::<Arc<str>>(key, settings_mask)
    {
        super::iframe_assets::enqueue_block_styles_assets(ctx, &mut admin.styles)?;
        ((*hit).clone(), None)
    } else {
        let init_stamp = cached_init_key
            .as_ref()
            .and_then(|_| ctx.cache.dep_stamp(settings_mask));
        let site_url = login::site_url(ctx, "", None)?;
        let posts_per_page = option(ctx, "posts_per_page")?;
        let styles = super::block_editor_settings::theme_styles(ctx)?;
        let custom = vec![
            ("siteUrl".to_string(), Value::String(site_url)),
            ("postsPerPage".to_string(), posts_per_page),
            ("styles".to_string(), list(styles)),
            ("defaultTemplateTypes".to_string(), template_types),
            (
                "defaultTemplatePartAreas".to_string(),
                template_part_areas(),
            ),
            ("supportsLayout".to_string(), Value::Bool(bundled.is_some())),
            ("supportsTemplatePartsMode".to_string(), Value::Bool(false)),
            (
                "__experimentalAdditionalBlockPatterns".to_string(),
                Value::Array(PhpArray::new()),
            ),
            (
                "__experimentalAdditionalBlockPatternCategories".to_string(),
                Value::Array(PhpArray::new()),
            ),
        ];
        let context = EditorContext {
            name: "core/edit-site",
            post: post.as_ref(),
            post_id: None,
        };
        let settings = get_block_editor_settings(ctx, admin, &context, custom)?;
        let script: Arc<str> = format!(
            "wp.domReady( function() {{\n\t\t\twp.editSite.initializeEditor( \"site-editor\", {} );\n\t\t}} );",
            json(&settings)?
        )
        .into();
        if let (Some(key), Some(expected)) = (cached_init_key, init_stamp)
            && !ctx.connection.is_dirty_session()
        {
            ctx.cache
                .set_dep_derived(key, Arc::new(Arc::clone(&script)), expected);
        }
        let cats = match &settings {
            Value::Array(s) => s
                .get(&Key::from_bytes(b"blockCategories".to_vec()))
                .cloned(),
            _ => None,
        };
        (script, cats)
    };
    if request.isset("postType") && !request.isset("postId") {
        let name = request.string("postType").unwrap_or_default();
        if wprs_model::registry::post_type(name).is_none() {
            return Ok(Err("Invalid post type.".into()));
        }
    }
    let styles_id = user_global_styles_post_id(ctx)?;
    let mut paths: Vec<(String, &str)> = vec![
        ("/wp/v2/media".into(), "OPTIONS"),
        ("/wp/v2/pages".into(), "OPTIONS"),
        ("/wp/v2/types?context=view".into(), "GET"),
        ("/wp/v2/types/wp_template?context=edit".into(), "GET"),
        ("/wp/v2/types/wp_template_part?context=edit".into(), "GET"),
        ("/wp/v2/templates?context=edit&per_page=-1".into(), "GET"),
        ("/wp/v2/template-parts?context=edit&per_page=-1".into(), "GET"),
        ("/wp/v2/themes?context=edit&status=active".into(), "GET"),
        (format!("/wp/v2/global-styles/{styles_id}?context=edit"), "GET"),
        (format!("/wp/v2/global-styles/{styles_id}"), "OPTIONS"),
        (format!("/wp/v2/global-styles/themes/{stylesheet}?context=view"), "GET"),
        (
            format!("/wp/v2/global-styles/themes/{stylesheet}/variations?context=view"),
            "GET",
        ),
        ("/wp/v2/navigation".into(), "OPTIONS"),
        (
            "/wp/v2/navigation?context=edit&per_page=100&order=desc&orderby=date&status[0]=publish&status[1]=draft".into(),
            "GET",
        ),
        ("/wp/v2/settings".into(), "GET"),
        ("/wp/v2/settings".into(), "OPTIONS"),
        ("/wp/v2/block-patterns/categories".into(), "GET"),
        ("/?_fields=description,gmt_offset,home,image_max_bit_depth,image_sizes,image_size_threshold,image_strip_meta,name,site_icon,site_icon_url,site_logo,timezone_string,url,page_for_posts,page_on_front,show_on_front".into(), "GET"),
    ];
    match &post {
        Some(post) => {
            let id = wprs_query::wp_query::post_id(post);
            let post_type = lossy(&wprs_feeds::content::field(post, "post_type"));
            let base = match post_type.as_str() {
                "post" => "posts",
                "page" => "pages",
                _ => return unsupported("site editor contexts of other post types"),
            };
            paths.push((format!("/wp/v2/{base}/{id}?context=edit"), "GET"));
            if post_type == "page" {
                let name = lossy(&wprs_feeds::content::field(post, "post_name"));
                let slug = if name.is_empty() || name == "0" {
                    "page".to_string()
                } else {
                    format!("page-{name}")
                };
                paths.push((
                    add_query_arg(ctx, "slug", &slug, "/wp/v2/templates/lookup")?,
                    "GET",
                ));
            }
        }
        None => {
            paths.push(("/wp/v2/templates/lookup?slug=front-page".into(), "GET"));
            paths.push(("/wp/v2/templates/lookup?slug=home".into(), "GET"));
        }
    }
    block_editor_rest_api_preload(ctx, admin, &paths)?;
    admin
        .scripts
        .add_inline_script("wp-edit-site", &init_js, true);
    // Preload server-registered block schemas.
    let (definitions_js, sources_js) = editor_registry_scripts(ctx)?;
    for hook in [
        "block_categories_all",
        "register_block_type_args",
        "block_type_metadata",
        "block_type_metadata_settings",
        "get_block_type_variations",
        "block_bindings_supported_attributes",
    ] {
        require_unhooked(ctx, hook)?;
    }
    admin
        .scripts
        .add_inline_script("wp-blocks", &definitions_js, true);
    if let Some(sources_js) = sources_js {
        admin
            .scripts
            .add_inline_script("wp-blocks", &sources_js, true);
    }
    if let Some(cats) = custom_categories {
        admin.scripts.add_inline_script(
            "wp-blocks",
            &format!("wp.blocks.setCategories( {} );", json(&cats)?),
            true,
        );
    } else {
        let _ = block_categories;
        admin
            .scripts
            .add_inline_script("wp-blocks", block_categories_script(), true);
    }
    admin.enqueue_script("wp-edit-site")?;
    admin.enqueue_script("wp-format-library")?;
    admin.enqueue_style("wp-edit-site")?;
    admin.enqueue_style("wp-format-library")?;
    super::media_enqueue::wp_enqueue_media(ctx, admin, None)?;
    if wprs_theme::classic::supports::current_theme_supports(ctx, "wp-block-styles", &[])
        .map_err(|e| e.to_string())?
        && ctx.theme_state().classic.editor_styles.is_empty()
    {
        admin.enqueue_style("wp-block-library-theme")?;
    }
    enqueue_block_editor_assets(ctx, admin)?;
    require_unhooked(ctx, "site_editor_no_javascript_message")?;
    Ok(Ok("\n<div class=\"edit-site\" id=\"site-editor\">\n\t\t<div class=\"wrap hide-if-js site-editor-no-js\">\n\t\t<h1 class=\"wp-heading-inline\">Edit Site</h1>\n\t\t<div class=\"notice notice-error hide-if-js\"><p>The site editor requires JavaScript. Please enable JavaScript in your browser settings.</p></div>\t</div>\n</div>\n\n".into()))
}
