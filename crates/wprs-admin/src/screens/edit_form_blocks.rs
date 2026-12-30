//! wp-admin/edit-form-blocks.php: the block editor screen for a post or
//! page, from its enqueues, REST preload data and inline editor settings up
//! to the page markup between admin-header.php and admin-footer.php.
use super::editor::EditorType;
use super::page::{Admin, esc_attr, esc_html, esc_url, lossy, nonce, option, option_bytes};
use super::{Result, require_unhooked, text, unsupported};
use crate::{Ctx, login};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};
use wprs_cache::{SharedGroup, SqlDepMask};
use wprs_hooks::HookContext as _;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::{QueryContext as _, Row};
use wprs_rest::json::{Flags, encode_with};

fn field(row: &Row, name: &str) -> Vec<u8> {
    wprs_feeds::content::field(row, name)
}
fn int(bytes: &[u8]) -> i64 {
    text(bytes).to_int()
}
fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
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

/// wp_json_encode( $value, JSON_HEX_TAG | JSON_UNESCAPED_SLASHES ).
pub fn json(value: &Value) -> Result<String> {
    let bytes = encode_with(
        value,
        Flags {
            hex_tag: true,
            unescaped_slashes: true,
            ..Flags::default()
        },
    )
    .map_err(|e| format!("{e:?}"))?;
    Ok(lossy(&bytes))
}

/// The screen title admin-header.php builds for an existing post:
/// `Edit Post “Title”` when the post has a title.
pub fn post_title_for_admin_title(
    ctx: &mut Ctx,
    ty: &EditorType,
    post: &Row,
) -> Result<Option<String>> {
    let title = wprs_feeds::content::get_the_title(ctx, post).map_err(|e| e.to_string())?;
    if title.is_empty() || title == b"0" {
        return Ok(None);
    }
    Ok(Some(format!(
        "{} &#8220;{}&#8221;",
        ty.edit_item,
        lossy(&title)
    )))
}

/// edit-form-blocks.php before admin-header.php; returns the page markup.
pub fn build(
    ctx: &mut Ctx,
    admin: &mut Admin,
    ty: &'static EditorType,
    post: &Row,
) -> Result<String> {
    let id = wprs_query::wp_query::post_id(post);
    admin.enqueue_script("heartbeat")?;
    admin.enqueue_script("wp-edit-post")?;
    // rest_get_route_for_post( $post ).
    let rest_base = if ty.name == "page" { "pages" } else { "posts" };
    let rest_path = format!("/wp/v2/{rest_base}/{id}");
    // get_stylesheet().
    let stylesheet = wprs_theme::bundled::current(ctx)
        .map_err(|e| e.to_string())?
        .0;
    let global_styles_context = if admin.can(ctx, "edit_theme_options")? {
        "edit"
    } else {
        "view"
    };
    let mut template_lookup_slug = if ty.name == "page" {
        "page".to_string()
    } else {
        format!("single-{}", ty.name)
    };
    let post_name = field(post, "post_name");
    if !post_name.is_empty() && post_name != b"0" {
        template_lookup_slug.push('-');
        template_lookup_slug.push_str(&lossy(&post_name));
    }
    let styles_id = user_global_styles_post_id(ctx)?;
    let mut paths: Vec<(String, &str)> = vec![
        ("/wp/v2/types?context=view".into(), "GET"),
        ("/wp/v2/taxonomies?context=view".into(), "GET"),
        (format!("{rest_path}?context=edit"), "GET"),
        (format!("/wp/v2/types/{}?context=edit", ty.name), "GET"),
        ("/wp/v2/users/me".into(), "GET"),
        ("/wp/v2/media".into(), "OPTIONS"),
        ("/wp/v2/pages".into(), "OPTIONS"),
        ("/wp/v2/blocks".into(), "OPTIONS"),
        ("/wp/v2/templates".into(), "OPTIONS"),
        (format!("{rest_path}/autosaves?context=edit"), "GET"),
        ("/wp/v2/settings".into(), "GET"),
        ("/wp/v2/settings".into(), "OPTIONS"),
        (
            format!(
                "/wp/v2/global-styles/themes/{}?context=view",
                stylesheet
            ),
            "GET",
        ),
        (
            format!(
                "/wp/v2/global-styles/themes/{}/variations?context=view",
                stylesheet
            ),
            "GET",
        ),
        ("/wp/v2/themes?context=edit&status=active".into(), "GET"),
        (format!("/wp/v2/global-styles/{styles_id}"), "OPTIONS"),
        (
            format!("/wp/v2/global-styles/{styles_id}?context={global_styles_context}"),
            "GET",
        ),
        ("/wp/v2/block-patterns/categories".into(), "GET"),
        ("/?_fields=description,gmt_offset,home,image_max_bit_depth,image_sizes,image_size_threshold,image_strip_meta,name,site_icon,site_icon_url,site_logo,timezone_string,url,page_for_posts,page_on_front,show_on_front".into(), "GET"),
        (
            add_query_arg(ctx, "slug", &template_lookup_slug, "/wp/v2/templates/lookup")?,
            "GET",
        ),
        ("/wp/v2/templates/lookup?slug=front-page".into(), "GET"),
        ("/wp/v2/taxonomies?context=edit".into(), "GET"),
        (format!("/wp/v2/{rest_base}"), "OPTIONS"),
    ];
    // post_type_supports( $post_type, 'author' ).
    let author = int(&field(post, "post_author"));
    if author > 0 {
        paths.push((
            format!("/wp/v2/users/{author}?context=view&_fields=id,name"),
            "GET",
        ));
    }
    block_editor_rest_api_preload(ctx, admin, &paths)?;
    let bundled = wprs_theme::bundled::current(ctx)
        .map_err(|e| e.to_string())?
        .1;
    let (definitions_js, sources_js) = editor_registry_scripts(ctx)?;
    for hook in [
        "block_categories_all",
        "block_categories",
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
        .add_inline_script("wp-blocks", block_categories_script(), true);
    // Initial edits of a new post, by post_type_supports().
    let mut initial_edits = Vec::new();
    let is_new_post = field(post, "post_status") == b"auto-draft";
    if is_new_post {
        initial_edits.push(("title", text(&field(post, "post_title"))));
        initial_edits.push(("content", text(&field(post, "post_content"))));
        if ty.name == "post" {
            initial_edits.push(("excerpt", text(&field(post, "post_excerpt"))));
        }
    }
    admin
        .scripts
        .add_inline_script("wp-blocks", &definitions_js, true);
    if let Some(sources_js) = sources_js {
        admin
            .scripts
            .add_inline_script("wp-blocks", &sources_js, true);
    }
    // The meta box loader URL.
    let loader_nonce = nonce(ctx, "meta-box-loader")?;
    let meta_box_url = login::admin_url(ctx, "post.php", "admin")?;
    let meta_box_url = login::add_query_arg(
        ctx,
        &[
            ("post", Value::Int(id)),
            ("action", text(b"edit")),
            ("meta-box-loader", Value::Bool(true)),
            ("meta-box-loader-nonce", text(loader_nonce.as_bytes())),
        ],
        &meta_box_url,
    )?;
    admin.scripts.add_inline_script(
        "wp-editor",
        &format!(
            "var _wpMetaBoxUrl = {};",
            json(&Value::String(meta_box_url))?
        ),
        false,
    );
    admin.scripts.add_inline_script(
        "heartbeat",
        "jQuery( function() {\n\t\twp.heartbeat.interval( 10 );\n\t} );",
        true,
    );
    // wp_get_theme()->get_page_templates( $post ).
    require_unhooked(ctx, "theme_templates")?;
    require_unhooked(ctx, "default_page_template_title")?;
    let available_templates = match bundled {
        Some(_) => post_templates(ctx, ty.name)?,
        // A classic theme's Template Name headers.
        None if super::edit::classic_has_page_templates(ctx)? => {
            return unsupported("classic theme page templates");
        }
        None => Vec::new(),
    };
    let available_templates = if available_templates.is_empty() {
        Value::Array(PhpArray::new())
    } else {
        let mut templates = vec![("", text(b"Default template"))];
        templates.extend(
            available_templates
                .iter()
                .map(|(slug, title)| (slug.as_str(), text(title.as_bytes()))),
        );
        assoc(templates)
    };
    // Lock settings.
    let lock_details = match super::edit::check_post_lock(ctx, id, admin.user_id)? {
        Some(user_id) => {
            require_unhooked(ctx, "show_post_locked_dialog")?;
            let p = ctx.table_prefix();
            let name = ctx
                .query_column(&format!(
                    "SELECT display_name FROM {p}users WHERE ID = {user_id}"
                ))
                .map_err(|e| e.to_string())?
                .into_iter()
                .next()
                .unwrap_or_default();
            let mut user = vec![("name", text(&name))];
            if option(ctx, "show_avatars")?.to_bool() {
                let avatar = wprs_theme::comments::user_avatar_url(ctx, user_id, 128)
                    .map_err(|e| e.to_string())?;
                user.push(("avatar", Value::String(avatar)));
            }
            assoc(vec![("isLocked", Value::Bool(true)), ("user", assoc(user))])
        }
        None => {
            let lock = set_post_lock(ctx, id, admin.user_id)?;
            assoc(vec![
                ("isLocked", Value::Bool(false)),
                ("activePostLock", text(lock.as_bytes())),
            ])
        }
    };
    for hook in ["write_your_story", "enter_title_here"] {
        require_unhooked(ctx, hook)?;
    }
    let lock_nonce = nonce(ctx, &format!("lock-post_{id}"))?;
    let unlock_nonce = nonce(ctx, &format!("update-post_{id}"))?;
    let ajax_url = login::admin_url(ctx, "admin-ajax.php", "admin")?;
    let post_lock_utils = assoc(vec![
        ("nonce", text(lock_nonce.as_bytes())),
        ("unlockNonce", text(unlock_nonce.as_bytes())),
        ("ajaxUrl", Value::String(ajax_url)),
    ]);
    let rich_editing = user_can_richedit(ctx, admin)?;
    let custom_fields = super::page::user_meta(ctx, admin.user_id, "enable_custom_fields")?
        .is_some_and(|v| v.to_bool());
    let mut settings: Vec<(String, Value)> = vec![
        ("availableTemplates".into(), available_templates),
        (
            "disablePostFormats".into(),
            Value::Bool(match bundled {
                Some(theme) => theme.post_formats.is_none(),
                None => !wprs_theme::theme_info::current_theme_supports(ctx, "post-formats")
                    .map_err(|e| e.to_string())?,
            }),
        ),
        ("titlePlaceholder".into(), text(b"Add title")),
        ("bodyPlaceholder".into(), text(b"Type / to choose a block")),
        ("autosaveInterval".into(), ctx.autosave_interval()),
        ("richEditingEnabled".into(), Value::Bool(rich_editing)),
        ("postLock".into(), lock_details.clone()),
        ("postLockUtils".into(), post_lock_utils.clone()),
        // wp_theme_has_theme_json() and current_theme_supports( 'block-templates' ).
        ("supportsLayout".into(), Value::Bool(bundled.is_some())),
        (
            "supportsTemplateMode".into(),
            Value::Bool(
                wprs_theme::theme_info::current_theme_supports(ctx, "block-templates")
                    .map_err(|e| e.to_string())?,
            ),
        ),
        ("enableCustomFields".into(), Value::Bool(custom_fields)),
        // The registries' patterns and categories registered outside init.
        (
            "__experimentalAdditionalBlockPatterns".into(),
            Value::Array(PhpArray::new()),
        ),
        (
            "__experimentalAdditionalBlockPatternCategories".into(),
            Value::Array(PhpArray::new()),
        ),
    ];
    let mut has_autosave = false;
    // An autosave newer than the post links to it; an older one is deleted.
    if let Some(autosave) = post_autosave(ctx, id)? {
        let stamp = |row: &Row| -> Result<i64> {
            let date = lossy(&field(row, "post_modified_gmt"));
            if date == "0000-00-00 00:00:00" {
                return unsupported("autosaves without a modified GMT date");
            }
            chrono::NaiveDateTime::parse_from_str(&date, "%Y-%m-%d %H:%M:%S")
                .map(|d| d.and_utc().timestamp())
                .map_err(|_| format!("unparseable date {date}"))
        };
        if stamp(&autosave)? > stamp(post)? {
            has_autosave = true;
            // get_edit_post_link( $autosave->ID ) for a revision.
            require_unhooked(ctx, "get_edit_post_link")?;
            let autosave_id = wprs_query::wp_query::post_id(&autosave);
            if !wprs_auth::capabilities::current_user_can(
                ctx,
                b"edit_post",
                &[Value::Int(autosave_id)],
            )
            .map_err(|e| e.to_string())?
            {
                return unsupported("autosave edit links the user cannot follow");
            }
            let link = login::admin_url(
                ctx,
                &format!("revision.php?revision={autosave_id}"),
                "admin",
            )?;
            settings.push((
                "autosave".into(),
                assoc(vec![("editLink", Value::String(link))]),
            ));
        } else {
            delete_post_revision(ctx, wprs_query::wp_query::post_id(&autosave))?;
        }
    }
    // If there's no template set on a new post, use the post format, instead.
    if is_new_post && ty.name == "post" {
        let p = ctx.table_prefix();
        if let Some(slug) = ctx
            .query_column(&format!(
                "SELECT t.slug FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id INNER JOIN {p}term_relationships AS tr ON tr.term_taxonomy_id = tt.term_taxonomy_id WHERE tt.taxonomy = 'post_format' AND tr.object_id = {id} ORDER BY t.name ASC LIMIT 1"
            ))
            .map_err(|e| e.to_string())?
            .into_iter()
            .next()
        {
            let format = lossy(&slug);
            let format = format.strip_prefix("post-format-").unwrap_or(&format);
            if matches!(format, "audio" | "gallery" | "image" | "quote" | "video") {
                let mut block = PhpArray::new();
                block.insert(Key::Int(0), text(format!("core/{format}").as_bytes()));
                let mut template = PhpArray::new();
                template.insert(Key::Int(0), Value::Array(block));
                settings.push(("template".into(), Value::Array(template)));
            }
        }
    }
    // wp_is_block_theme() && supportsTemplateMode.
    if bundled.is_some() {
        require_unhooked(ctx, "default_wp_template_part_areas")?;
        settings.push(("defaultTemplatePartAreas".into(), template_part_areas()));
    }
    super::media_enqueue::wp_enqueue_media(ctx, admin, Some(id))?;
    tinymce_inline_scripts(ctx, admin)?;
    wp_enqueue_editor(ctx, admin)?;
    admin.enqueue_style("wp-edit-post")?;
    enqueue_block_editor_assets(ctx, admin)?;
    for hook in [
        "add_meta_boxes",
        &format!("add_meta_boxes_{}", ty.name),
        "do_meta_boxes",
        "filter_block_editor_meta_boxes",
        "edit_form_after_title",
        "edit_form_advanced",
        "block_editor_meta_box_hidden_fields",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let settings_mask = SqlDepMask::single(SharedGroup::Options)
        .with(SharedGroup::Posts)
        .with(SharedGroup::PostMeta)
        .with(SharedGroup::Terms)
        .with(SharedGroup::ObjectTerms)
        .with(SharedGroup::Users)
        .with(SharedGroup::UserMeta);
    let can_cache_settings = !is_new_post
        && !has_autosave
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

    let cached_settings_key = if can_cache_settings {
        let concat = wprs_scripts::script_concat_settings(ctx, true).map_err(|e| e.to_string())?;
        let prefix = ctx.table_prefix();
        let host = String::from_utf8_lossy(&ctx.request_host);
        let autosave_interval = ctx.autosave_interval().to_int();
        Some(format!(
            "post_editor_settings_json:{prefix}:{}:{id}:{}:{host}:{}:{}:{autosave_interval}:{}:{}",
            ty.name,
            admin.user_id,
            usize::from(rich_editing),
            usize::from(custom_fields),
            usize::from(concat.concatenate_scripts),
            usize::from(concat.compress_scripts),
        ))
    } else {
        None
    };

    let settings_json = if let Some(key) = cached_settings_key.as_deref()
        && let Some(cached) = ctx
            .cache
            .get_dep_derived::<(String, String)>(key, settings_mask)
    {
        // Preserve enqueue_block_styles_assets side effect on admin.styles.
        super::iframe_assets::enqueue_block_styles_assets(ctx, &mut admin.styles)?;
        let (before, after) = cached.as_ref();
        format!(
            "{before},\"postLock\":{},\"postLockUtils\":{},{}",
            json(&lock_details)?,
            json(&post_lock_utils)?,
            after
        )
    } else {
        let dep_stamp = cached_settings_key
            .as_ref()
            .and_then(|_| ctx.cache.dep_stamp(settings_mask));
        let context = super::block_editor_settings::EditorContext {
            name: "core/edit-post",
            post: Some(post),
            post_id: Some(post),
        };
        let settings = super::block_editor_settings::get_block_editor_settings(
            ctx, admin, &context, settings,
        )?;
        if let (Some(key), Some(stamp), Value::Array(arr)) =
            (cached_settings_key, dep_stamp, &settings)
            && !ctx.connection.is_dirty_session()
            && let Some((before, after)) = split_post_lock_settings_json(arr)?
        {
            let rendered = format!(
                "{before},\"postLock\":{},\"postLockUtils\":{},{}",
                json(&lock_details)?,
                json(&post_lock_utils)?,
                after
            );
            ctx.cache
                .set_dep_derived(key, Arc::new((before, after)), stamp);
            rendered
        } else {
            json(&settings)?
        }
    };
    let init = format!(
        "( function() {{\n\twindow._wpLoadBlockEditor = new Promise( function( resolve ) {{\n\t\twp.domReady( function() {{\n\t\t\tresolve( wp.editPost.initializeEditor( 'editor', \"{}\", {id}, {}, {} ) );\n\t\t}} );\n\t}} );\n}} )();",
        ty.name,
        settings_json,
        json(&if initial_edits.is_empty() {
            Value::Array(PhpArray::new())
        } else {
            assoc(initial_edits)
        })?
    );
    admin.scripts.add_inline_script("wp-edit-post", &init, true);
    if option_bytes(ctx, "page_for_posts")? == id.to_string().as_bytes() {
        // _wp_block_editor_posts_page_notice().
        admin.scripts.add_inline_script(
            "wp-notices",
            "wp.data.dispatch( \"core/notices\" ).createWarningNotice( \"You are currently editing the page that shows your latest posts.\", { isDismissible: false } )",
            true,
        );
    }
    body(ctx, admin, ty, post)
}

/// Split an associative settings `PhpArray` around its adjacent `postLock` and
/// `postLockUtils` keys and encode the static prefix/suffix JSON once.
fn split_post_lock_settings_json(arr: &PhpArray) -> Result<Option<(String, String)>> {
    let mut before = PhpArray::new();
    let mut after = PhpArray::new();
    let mut state = 0u8; // 0: before, 1: saw postLock, 2: after postLockUtils
    for (k, v) in arr.iter() {
        let is_lock = matches!(k, Key::String(s) if s.as_slice() == b"postLock");
        let is_utils = matches!(k, Key::String(s) if s.as_slice() == b"postLockUtils");
        match state {
            0 if is_lock => state = 1,
            0 => before.insert(k.clone(), v.clone()),
            1 if is_utils => state = 2,
            1 => return Ok(None),
            _ => after.insert(k.clone(), v.clone()),
        }
    }
    if state != 2 || before.is_empty() || after.is_empty() {
        return Ok(None);
    }
    let before_json = json(&Value::Array(before))?;
    let after_json = json(&Value::Array(after))?;
    let (Some(prefix), Some(suffix)) =
        (before_json.strip_suffix('}'), after_json.strip_prefix('{'))
    else {
        return Ok(None);
    };
    Ok(Some((prefix.to_owned(), suffix.to_owned())))
}

/// The default block categories (get_default_block_categories()).
pub fn block_categories() -> Value {
    static CACHED: OnceLock<Value> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            list(
                [
                    ("text", "Text"),
                    ("media", "Media"),
                    ("design", "Design"),
                    ("widgets", "Widgets"),
                    ("theme", "Theme"),
                    ("embed", "Embeds"),
                    ("reusable", "Patterns"),
                ]
                .iter()
                .map(|(slug, title)| {
                    assoc(vec![
                        ("slug", text(slug.as_bytes())),
                        ("title", text(title.as_bytes())),
                        ("icon", Value::Null),
                    ])
                })
                .collect(),
            )
        })
        .clone()
}

pub fn block_categories_script() -> &'static str {
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED.get_or_init(|| {
        format!(
            "wp.blocks.setCategories( {} );",
            json(&block_categories()).expect("default block categories JSON")
        )
    })
}

/// WP_Theme::get_post_templates() for a block theme: the custom block
/// templates of get_block_templates( array(), 'wp_template' ), in its order,
/// for each public post type the template allows.
fn post_templates(ctx: &mut Ctx, post_type: &str) -> Result<Vec<(String, String)>> {
    // get_post_types( array( 'public' => true ) ).
    if !matches!(post_type, "post" | "page" | "attachment") {
        return Ok(Vec::new());
    }
    let mask = SqlDepMask::single(SharedGroup::Options)
        .with(SharedGroup::Posts)
        .with(SharedGroup::Terms)
        .with(SharedGroup::ObjectTerms);
    let cacheable = ctx.cache.shared_active()
        && !ctx.connection.is_dirty_session()
        && !ctx.hooks().has("get_block_templates", None, None).to_bool()
        && !ctx
            .hooks()
            .has("pre_get_block_templates", None, None)
            .to_bool();
    let cache_key = if cacheable {
        let key = format!("post_templates:{}:{post_type}", ctx.table_prefix());
        if let Some(hit) = ctx
            .cache
            .get_dep_derived::<Vec<(String, String)>>(&key, mask)
        {
            return Ok((*hit).clone());
        }
        Some(key)
    } else {
        None
    };
    let stamp = cache_key.as_ref().and_then(|_| ctx.cache.dep_stamp(mask));
    let templates = wprs_theme::block_templates::get_block_templates(
        ctx,
        &wprs_theme::block_templates::TemplateQuery::default(),
        "wp_template",
    )
    .map_err(|e| e.to_string())?;
    let mut out: Vec<(String, String)> = Vec::new();
    for template in templates {
        if !template.is_custom
            || template
                .post_types
                .as_ref()
                .is_some_and(|types| !types.iter().any(|t| t == post_type))
        {
            continue;
        }
        match out.iter_mut().find(|(slug, _)| *slug == template.slug) {
            Some(entry) => entry.1 = template.title,
            None => out.push((template.slug, template.title)),
        }
    }
    if let (Some(key), Some(expected)) = (cache_key, stamp)
        && !ctx.connection.is_dirty_session()
    {
        ctx.cache
            .set_dep_derived(key, Arc::new(out.clone()), expected);
    }
    Ok(out)
}

/// wp_set_post_lock(): update_post_meta( '_edit_lock', "time:user" ).
pub fn set_post_lock(ctx: &mut Ctx, id: i64, uid: u64) -> Result<String> {
    for hook in [
        "update_post_metadata",
        "add_post_metadata",
        "update_post_meta",
        "updated_post_meta",
        "add_post_meta",
        "added_post_meta",
        "sanitize_post_meta__edit_lock",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let lock = format!("{now}:{uid}");
    let p = ctx.table_prefix();
    let existing = ctx
        .query_column(&format!(
            "SELECT meta_value FROM {p}postmeta WHERE meta_key = '_edit_lock' AND post_id = {id}"
        ))
        .map_err(|e| e.to_string())?;
    match existing.as_slice() {
        [] => {
            ctx.query_rows(&format!(
                "INSERT INTO {p}postmeta (post_id, meta_key, meta_value) VALUES ({id}, '_edit_lock', '{lock}')"
            ))
            .map_err(|e| e.to_string())?;
        }
        // WordPress update_metadata() skips the UPDATE when the single stored value is unchanged.
        [old] if old.as_slice() == lock.as_bytes() => {}
        _ => {
            ctx.query_rows(&format!(
                "UPDATE {p}postmeta SET meta_value = '{lock}' WHERE post_id = {id} AND meta_key = '_edit_lock'"
            ))
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(lock)
}

/// user_can_richedit() with vars.php's browser detection.
pub fn user_can_richedit(ctx: &mut Ctx, admin: &Admin) -> Result<bool> {
    user_can_richedit_for(ctx, admin.user_id)
}

/// user_can_richedit() for the current user `user_id`.
pub fn user_can_richedit_for(ctx: &mut Ctx, user_id: u64) -> Result<bool> {
    require_unhooked(ctx, "user_can_richedit")?;
    require_unhooked(ctx, "use_google_chrome_frame")?;
    let option = super::page::user_option(ctx, user_id, "rich_editing")?;
    // 'true' === get_user_option( 'rich_editing' ) || ! is_user_logged_in().
    if !matches!(&option, Value::String(s) if s == b"true") {
        return Ok(false);
    }
    let Some(ua) = ctx.user_agent.clone() else {
        return Ok(false);
    };
    let ua = lossy(&ua);
    let lower = ua.to_ascii_lowercase();
    let mobile = wprs_theme::ThemeContext::theme_state(ctx).mobile;
    let rich = if ua.contains("Lynx") {
        false
    } else if ua.contains("Edg") {
        true
    } else if ua.contains("Opera") || ua.contains("OPR/") {
        !mobile
    } else if lower.contains("chromeframe") {
        // Sends X-UA-Compatible from vars.php.
        return unsupported("Google Chrome Frame user agents");
    } else if lower.contains("chrome") {
        true
    } else if lower.contains("safari") {
        // ! wp_is_mobile() || AppleWebKit/534+.
        !mobile || {
            ua.find("AppleWebKit/").is_some_and(|at| {
                let digits: String = ua[at + 12..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                digits.parse::<i64>().is_ok_and(|v| v >= 534)
            })
        }
    } else if ((ua.contains("MSIE") || ua.contains("Trident")) && ua.contains("Win"))
        || (ua.contains("MSIE") && ua.contains("Mac"))
    {
        // $is_IE: only Trident 7 (IE 11) edits richly.
        ua.contains("Trident/7.0;")
    } else {
        ua.contains("Gecko")
    };
    Ok(rich)
}

/// wp_get_post_autosave( $post_id ): the user's or any autosave revision.
fn post_autosave(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    let p = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!(
            "SELECT * FROM {p}posts WHERE post_parent = {id} AND post_type = 'revision' AND post_status = 'inherit' AND post_name = '{id}-autosave-v1' ORDER BY post_date DESC LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

/// get_allowed_block_template_part_areas().
pub fn template_part_areas() -> Value {
    let area = |area: &str, label: &str, description: &str, icon: &str, tag: &str| {
        assoc(vec![
            ("area", text(area.as_bytes())),
            ("label", text(label.as_bytes())),
            ("description", text(description.as_bytes())),
            ("icon", text(icon.as_bytes())),
            ("area_tag", text(tag.as_bytes())),
        ])
    };
    list(vec![
        area(
            "uncategorized",
            "General",
            "General templates often perform a specific role like displaying post content, and are not tied to any particular area.",
            "layout",
            "div",
        ),
        area(
            "header",
            "Header",
            "The Header template defines a page area that typically contains a title, logo, and main navigation.",
            "header",
            "header",
        ),
        area(
            "footer",
            "Footer",
            "The Footer template defines a page area that typically contains site credits, social links, or any other combination of blocks.",
            "footer",
            "footer",
        ),
        area(
            "navigation-overlay",
            "Navigation Overlay",
            "The Navigation Overlay template defines an overlay area that typically contains navigation links and can be toggled open and closed.",
            "navigation-overlay",
            "div",
        ),
    ])
}

/// wp_tinymce_inline_scripts(): the classic block's TinyMCE settings.
fn tinymce_inline_scripts(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    for hook in [
        "wp_editor_settings",
        "tiny_mce_plugins",
        "disable_captions",
        "mce_buttons",
        "mce_buttons_2",
        "mce_buttons_3",
        "mce_buttons_4",
        "mce_external_plugins",
        "tiny_mce_before_init",
        "includes_url",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let base = json(&text(format!("{site}/wp-includes/js/tinymce").as_bytes()))?;
    let script = format!(
        "window.wpEditorL10n = {{\n\t\ttinymce: {{\n\t\t\tbaseURL: {base},\n\t\t\tsuffix: \".min\",\n\t\t\tsettings: {{plugins:\"charmap,colorpicker,hr,lists,media,paste,tabfocus,textcolor,fullscreen,wordpress,wpautoresize,wpeditimage,wpemoji,wpgallery,wplink,wpdialogs,wptextpattern,wpview\",toolbar1:\"formatselect,bold,italic,bullist,numlist,blockquote,alignleft,aligncenter,alignright,link,unlink,wp_more,spellchecker,wp_add_media,wp_adv\",toolbar2:\"strikethrough,hr,forecolor,pastetext,removeformat,charmap,outdent,indent,undo,redo,wp_help\",toolbar3:\"\",toolbar4:\"\",external_plugins:[],classic_block_editor:true}},\n\t\t}}\n\t}}"
    );
    admin
        .scripts
        .add_inline_script("wp-block-library", &script, false);
    Ok(())
}

/// wp_enqueue_editor(): _WP_Editors::enqueue_default_editor(), whose
/// default editor scripts print on admin_print_footer_scripts (45).
pub fn wp_enqueue_editor(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    require_unhooked(ctx, "wp_enqueue_editor")?;
    // enqueue_scripts( true ).
    admin.enqueue_script("editor")?;
    admin.enqueue_script("quicktags")?;
    admin.enqueue_style("buttons")?;
    admin.enqueue_script("wplink")?;
    admin.enqueue_script("jquery-ui-autocomplete")?;
    admin.enqueue_script("media-upload")?;
    admin.enqueue_style("editor-buttons")?;
    admin.default_editor = true;
    Ok(())
}

/// The enqueue_block_editor_assets core callbacks, in registration order.
pub fn enqueue_block_editor_assets(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    enqueue_block_editor_assets_with(ctx, admin, true)
}

/// enqueue_block_editor_assets; the Widgets screen removes
/// wp_enqueue_editor_block_directory_assets first.
pub fn enqueue_block_editor_assets_with(
    ctx: &mut Ctx,
    admin: &mut Admin,
    block_directory: bool,
) -> Result<()> {
    // wp_enqueue_registered_block_scripts_and_styles: the core block types'
    // style and editor style handles are not registered in the admin, and
    // they have no script handles.
    // enqueue_editor_block_styles_assets: register_block_style() calls.
    let block_styles_js = match wprs_theme::bundled::current(ctx).map_err(|e| e.to_string())? {
        (_, Some(theme)) => bundled_block_styles_script(theme)?,
        (_, None) => {
            let styles = wprs_theme::classic::registered_block_styles(ctx);
            build_block_styles_script(&styles)?
        }
    };
    admin.scripts.add(wprs_scripts::Dependency::new(
        "wp-block-styles",
        None,
        &["wp-blocks"],
        wprs_scripts::Ver::Null,
        true,
    ));
    admin
        .scripts
        .add_inline_script("wp-block-styles", &block_styles_js, true);
    admin.enqueue_script("wp-block-styles")?;
    // wp_enqueue_editor_block_directory_assets, wp_enqueue_editor_format_library_assets.
    if block_directory {
        admin.enqueue_script("wp-block-directory")?;
        admin.enqueue_style("wp-block-directory")?;
    }
    admin.enqueue_script("wp-format-library")?;
    admin.enqueue_style("wp-format-library")?;
    // wp_enqueue_block_editor_script_modules.
    admin
        .modules
        .enqueue("@wordpress/latex-to-mathml/loader")
        .map_err(|e| e.to_string())?;
    // wp_enqueue_global_styles_css_custom_properties.
    admin.styles.add(wprs_scripts::Dependency::new(
        "global-styles-css-custom-properties",
        None,
        &[],
        wprs_scripts::Ver::Default,
        false,
    ));
    let variables = global_styles_variables_cached(ctx)?;
    admin
        .styles
        .add_inline_style("global-styles-css-custom-properties", &variables);
    admin.enqueue_style("global-styles-css-custom-properties")?;
    // _wp_enqueue_auto_register_blocks: no core block declares autoRegister.
    // Enqueue compiled-in plugin block editor scripts when active.
    if ctx
        .loaded_plugin_files
        .iter()
        .any(|f| f == "wprs-commerce/wprs-commerce.php")
    {
        admin.scripts.add(wprs_scripts::Dependency::new(
            "wprs-commerce-blocks-editor",
            Some("/wp-content/plugins/wprs-commerce/assets/blocks-editor.js"),
            &[
                "wp-blocks",
                "wp-element",
                "wp-components",
                "wp-block-editor",
                "wp-server-side-render",
            ],
            wprs_scripts::Ver::Text("1.0.0".into()),
            true,
        ));
        admin.enqueue_script("wprs-commerce-blocks-editor")?;
    }
    // The theme's callbacks follow core's.
    let empty = |kind| wprs_scripts::Dependencies::new(kind, "", "", &[]);
    let (mut scripts, mut styles) = (
        std::mem::replace(&mut admin.scripts, empty(wprs_scripts::Kind::Scripts)),
        std::mem::replace(&mut admin.styles, empty(wprs_scripts::Kind::Styles)),
    );
    let result = super::iframe_assets::theme_asset_action(
        ctx,
        "enqueue_block_editor_assets",
        &mut scripts,
        &mut styles,
    );
    (admin.scripts, admin.styles) = (scripts, styles);
    result
}

fn global_styles_variables_cached(ctx: &mut Ctx) -> Result<String> {
    let mask = SqlDepMask::single(SharedGroup::Options)
        .with(SharedGroup::Posts)
        .with(SharedGroup::Terms)
        .with(SharedGroup::ObjectTerms);
    let cacheable = ctx.cache.shared_active()
        && !ctx.connection.is_dirty_session()
        && [
            "wp_theme_json_data_default",
            "wp_theme_json_data_blocks",
            "wp_theme_json_data_theme",
            "wp_theme_json_data_user",
        ]
        .iter()
        .all(|h| !ctx.hooks().has(h, None, None).to_bool());
    let cache_key = if cacheable {
        let classic = usize::from(wprs_theme::classic::loaded(ctx).is_some());
        let key = format!("global_styles_vars:{}:{classic}", ctx.table_prefix());
        if let Some(hit) = ctx.cache.get_dep_derived::<String>(&key, mask) {
            return Ok((*hit).clone());
        }
        Some(key)
    } else {
        None
    };
    let stamp = cache_key.as_ref().and_then(|_| ctx.cache.dep_stamp(mask));
    let merged = wprs_theme::global_styles::merged(ctx).map_err(|e| e.to_string())?;
    let variables = wprs_theme::stylesheet::variables(&merged).map_err(|e| e.to_string())?;
    if let (Some(key), Some(expected)) = (cache_key, stamp)
        && !ctx.connection.is_dirty_session()
    {
        ctx.cache
            .set_dep_derived(key, Arc::new(variables.clone()), expected);
    }
    Ok(variables)
}

/// Write-coherent cached pre-encoded inline scripts for
/// `wp.blocks.unstable__bootstrapServerSideBlockDefinitions(...)` and
/// `wp.blocks.registerBlockBindingsSource(...)`.
pub fn editor_registry_scripts(ctx: &mut Ctx) -> Result<(Arc<str>, Option<Arc<str>>)> {
    let mask = SqlDepMask::single(SharedGroup::Options)
        .with(SharedGroup::Posts)
        .with(SharedGroup::Terms)
        .with(SharedGroup::ObjectTerms);
    let cacheable = ctx.cache.shared_active()
        && !ctx.connection.is_dirty_session()
        && !ctx.hooks().has("get_block_templates", None, None).to_bool()
        && !ctx
            .hooks()
            .has("pre_get_block_templates", None, None)
            .to_bool();
    let cache_key = if cacheable {
        let classic = usize::from(wprs_theme::classic::loaded(ctx).is_some());
        let key = format!("editor_registry_scripts:{}:{classic}", ctx.table_prefix());
        if let Some(hit) = ctx
            .cache
            .get_dep_derived::<(Arc<str>, Option<Arc<str>>)>(&key, mask)
        {
            return Ok((Arc::clone(&hit.0), hit.1.clone()));
        }
        Some(key)
    } else {
        None
    };
    let stamp = cache_key.as_ref().and_then(|_| ctx.cache.dep_stamp(mask));
    let (definitions, sources) = editor_registry(ctx)?;
    let defs_js: Arc<str> = format!(
        "wp.blocks.unstable__bootstrapServerSideBlockDefinitions({});",
        json(&definitions)?
    )
    .into();
    let sources_js: Option<Arc<str>> = if matches!(&sources, Value::Array(a) if a.is_empty()) {
        None
    } else {
        Some(
            format!(
                "for ( const source of {} ) {{ wp.blocks.registerBlockBindingsSource( source ); }}",
                json(&sources)?
            )
            .into(),
        )
    };
    if let (Some(key), Some(expected)) = (cache_key, stamp)
        && !ctx.connection.is_dirty_session()
    {
        ctx.cache.set_dep_derived(
            key,
            Arc::new((Arc::clone(&defs_js), sources_js.clone())),
            expected,
        );
    }
    Ok((defs_js, sources_js))
}

/// The server-registered block definitions
/// (get_block_editor_server_block_settings()) and block bindings sources
/// for the active theme. The pinned data was generated under Twenty
/// Twenty-Five; the other bundled block themes differ from it only where
/// that theme's functions.php reaches the registries: its
/// `twentytwentyfive/format` bindings source, and post-formats support,
/// which makes the post_format taxonomy show_in_nav_menus and so a
/// core/navigation-link variation. The classic themes register no block
/// types of their own. The template-part variations depend on the stored
/// template parts.
pub fn editor_registry(ctx: &mut Ctx) -> Result<(Value, Value)> {
    let data = wprs_blocks::editor_data::get();
    let mut definitions = data["definitions"].clone();
    let mut sources = data["bindings_sources"].clone();
    let bundled = wprs_theme::bundled::current(ctx)
        .map_err(|e| e.to_string())?
        .1;
    if let Some(theme) = bundled
        && data["stylesheet"].as_str() != Some(theme.stylesheet)
    {
        if data["stylesheet"].as_str() != Some("twentytwentyfive")
            || !matches!(
                theme.stylesheet,
                "twentytwentyfour" | "twentytwentythree" | "ipsum"
            )
        {
            return unsupported("block editor definitions for another theme");
        }
        if let Some(list) = sources.as_array_mut() {
            list.retain(|source| source["name"] != "twentytwentyfive/format");
        }
        if theme.post_formats.is_none()
            && let Some(list) = definitions["core/navigation-link"]["variations"].as_array_mut()
        {
            list.retain(|variation| variation["name"] != "post_format");
        }
    }
    definitions["core/template-part"]["variations"] =
        wprs_theme::block_templates::build_template_part_block_variations(ctx)
            .map_err(|e| e.to_string())?;
    Ok((Value::from_json(definitions), Value::from_json(sources)))
}

fn build_block_styles_script(styles: &[(String, String, String)]) -> Result<String> {
    let mut out = String::with_capacity(64 + styles.len() * 80);
    out.push_str("( function() {\n");
    for (block, name, label) in styles {
        out.push_str("\twp.blocks.registerBlockStyle( '");
        out.push_str(block);
        out.push_str("', ");
        out.push_str(&json(&assoc(vec![
            ("name", text(name.as_bytes())),
            ("label", text(label.as_bytes())),
        ]))?);
        out.push_str(" );\n");
    }
    out.push_str("} )();");
    Ok(out)
}

fn bundled_block_styles_script(theme: &wprs_theme::bundled::Bundled) -> Result<String> {
    static CACHE: OnceLock<std::sync::RwLock<HashMap<&'static str, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::RwLock::new(HashMap::new()));
    if let Ok(guard) = cache.read()
        && let Some(hit) = guard.get(theme.stylesheet)
    {
        return Ok(hit.clone());
    }
    let styles = registered_block_styles(theme)?;
    let script = build_block_styles_script(&styles)?;
    if let Ok(mut guard) = cache.write() {
        guard.insert(theme.stylesheet, script.clone());
    }
    Ok(script)
}

/// WP_Block_Styles_Registry::get_all_registered(): the theme's
/// register_block_style() calls (init), then the block style variations
/// registered from its styles/ partials, grouped by block.
fn registered_block_styles(
    theme: &wprs_theme::bundled::Bundled,
) -> Result<Vec<(String, String, String)>> {
    let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut add =
        |block: &str, name: &str, label: &str| match groups.iter_mut().find(|(b, _)| b == block) {
            Some((_, styles)) => {
                if !styles.iter().any(|(n, _)| n == name) {
                    styles.push((name.into(), label.into()));
                }
            }
            None => groups.push((block.into(), vec![(name.into(), label.into())])),
        };
    match theme.stylesheet {
        "twentytwentyfive" => add("core/list", "checkmark-list", "Checkmark"),
        // twentytwentyfour_block_styles().
        "twentytwentyfour" => {
            add("core/details", "arrow-icon-details", "Arrow icon");
            add("core/post-terms", "pill", "Pill");
            add("core/list", "checkmark-list", "Checkmark");
            add("core/navigation-link", "arrow-link", "With arrow");
            add("core/heading", "asterisk", "With asterisk");
        }
        // Twenty Twenty-Three has no functions.php.
        "twentytwentythree" => {}
        // ipsum_register_block_styles().
        "ipsum" => {
            add("core/code", "evening", "Evening");
            add("core/site-logo", "sharp", "Sharp");
            add("core/template-part", "sticky-bottom", "Pinned to Bottom");
            add("core/search", "outline", "Outline");
            add("core/post-template", "hover-together", "Row Hover");
        }
        _ => return unsupported("this theme's registered block styles"),
    }
    for source in theme.partials {
        let partial: serde_json::Value =
            serde_json::from_str(source).map_err(|_| "invalid style partial".to_string())?;
        let slug = partial["slug"].as_str().unwrap_or_default().to_string();
        let title = partial["title"].as_str().unwrap_or_default().to_string();
        for block in partial["blockTypes"].as_array().into_iter().flatten() {
            if let Some(block) = block.as_str() {
                add(block, &slug, &title);
            }
        }
    }
    Ok(groups
        .into_iter()
        .flat_map(|(block, styles)| {
            styles
                .into_iter()
                .map(move |(name, label)| (block.clone(), name, label))
        })
        .collect())
}

/// The page markup after admin-header.php.
fn body(ctx: &mut Ctx, admin: &mut Admin, ty: &EditorType, post: &Row) -> Result<String> {
    let id = wprs_query::wp_query::post_id(post);
    let title = esc_html(ctx, ty_title(admin).as_bytes())?;
    let mut out = format!(
        "\n<div class=\"block-editor\">\n\t<h1 class=\"screen-reader-text hide-if-no-js\">{title}</h1>\n\t<div id=\"editor\" class=\"block-editor__container hide-if-no-js\"></div>\n\t<div id=\"metaboxes\" class=\"hidden\">\n\t\t"
    );
    out.push_str(&meta_boxes(ctx, admin, ty, post)?);
    out.push_str("\t</div>\n\n\t\t<div class=\"wrap hide-if-js block-editor-no-js\">\n\t\t<h1 class=\"wp-heading-inline\">");
    out.push_str(&title);
    out.push_str("</h1>\n\t\t");
    // The Classic Editor plugin is never installed (PHP plugins do not
    // load): the install link.
    require_unhooked(ctx, "block_editor_no_javascript_message")?;
    // wp_nonce_url(): esc_html( add_query_arg( '_wpnonce', ... ) ).
    let install = login::admin_url(
        ctx,
        "update.php?action=install-plugin&plugin=classic-editor",
        "admin",
    )?;
    let install_nonce = nonce(ctx, "install-plugin_classic-editor")?;
    let install = login::add_query_arg(
        ctx,
        &[("_wpnonce", text(install_nonce.as_bytes()))],
        &install,
    )?;
    let install = esc_html(ctx, &install)?;
    let install = esc_url(ctx, install.as_bytes())?;
    out.push_str(&format!("<div class=\"notice notice-error\"><p>The block editor requires JavaScript. Please enable JavaScript in your browser settings, or install the <a href=\"{install}\">Classic Editor plugin</a>.</p></div>\t</div>\n</div>\n"));
    let _ = (id, esc_attr);
    Ok(out)
}

fn ty_title(admin: &Admin) -> String {
    admin.title.clone()
}

/// the_block_editor_meta_boxes() for the core meta boxes, which are all
/// back-compat boxes the block editor does not show.
fn meta_boxes(ctx: &mut Ctx, admin: &mut Admin, ty: &EditorType, post: &Row) -> Result<String> {
    let id = wprs_query::wp_query::post_id(post);
    let mut out = String::from("\t<form class=\"metabox-base-form\">\n\t");
    // the_block_editor_meta_box_post_form_hidden_fields().
    out.push_str(&super::profile::nonce_field(
        ctx,
        &format!("update-post_{id}"),
        "_wpnonce",
    )?);
    let status = lossy(&field(post, "post_status"));
    let referer = wp_get_referer(ctx)?;
    let referer_url = match &referer {
        Some(r) => esc_url(ctx, r.as_bytes())?,
        None => String::new(),
    };
    let referer_attr = match &referer {
        Some(r) => esc_attr(ctx, r.as_bytes())?,
        None => String::new(),
    };
    out.push_str(&format!("\t<input type=\"hidden\" id=\"user-id\" name=\"user_ID\" value=\"{}\" />\n\t<input type=\"hidden\" id=\"hiddenaction\" name=\"action\" value=\"editpost\" />\n\t<input type=\"hidden\" id=\"originalaction\" name=\"originalaction\" value=\"editpost\" />\n\t<input type=\"hidden\" id=\"post_type\" name=\"post_type\" value=\"{}\" />\n\t<input type=\"hidden\" id=\"original_post_status\" name=\"original_post_status\" value=\"{}\" />\n\t<input type=\"hidden\" id=\"referredby\" name=\"referredby\" value=\"{referer_url}\" />\n\n\t", admin.user_id, ty.name, esc_attr(ctx, status.as_bytes())?));
    if status != "draft" {
        // wp_original_referer_field( true, 'previous' ): no original referer
        // in a GET request, so wp_get_referer().
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"_wp_original_http_referer\" value=\"{referer_attr}\" />"
        ));
    }
    if status == "auto-draft" {
        out.push_str("<input type='hidden' id='auto_draft' name='auto_draft' value='1' />");
    }
    out.push_str(&format!(
        "<input type='hidden' id='post_ID' name='post_ID' value='{id}' />"
    ));
    for (action, name) in [
        ("meta-box-order", "meta-box-order-nonce"),
        ("closedpostboxes", "closedpostboxesnonce"),
        ("samplepermalink", "samplepermalinknonce"),
    ] {
        let value = nonce(ctx, action)?;
        out.push_str(&format!(
            "<input type=\"hidden\" id=\"{name}\" name=\"{name}\" value=\"{value}\" />"
        ));
    }
    out.push_str("\t</form>\n\t<form id=\"toggle-custom-fields-form\" method=\"post\" action=\"");
    let post_url = login::admin_url(ctx, "post.php", "admin")?;
    out.push_str(&esc_url(ctx, &post_url)?);
    out.push_str("\">\n\t\t");
    out.push_str(&super::profile::nonce_field(
        ctx,
        "toggle-custom-fields",
        "toggle-custom-fields-nonce",
    )?);
    out.push_str("\t\t<input type=\"hidden\" name=\"action\" value=\"toggle-custom-fields\" />\n\t</form>\n\t");
    if ctx.plugin_extensions.meta_boxes.is_empty() {
        for location in ["side", "normal", "advanced"] {
            out.push_str(&format!("\t\t<form class=\"metabox-location-{location}\" onsubmit=\"return false;\">\n\t\t\t<div id=\"poststuff\" class=\"sidebar-open\">\n\t\t\t\t<div id=\"postbox-container-2\" class=\"postbox-container\">\n\t\t\t\t\t<div id=\"{location}-sortables\" class=\"meta-box-sortables\"></div>\t\t\t\t</div>\n\t\t\t</div>\n\t\t</form>\n\t"));
        }
        out.push('\t');
        admin.scripts.add_inline_script(
            "wp-edit-post",
            "window._wpLoadBlockEditor.then( function() {\n\t\twp.data.dispatch( 'core/edit-post' ).setAvailableMetaBoxesPerLocation( {\"side\":[],\"normal\":[],\"advanced\":[]} );\n\t} );",
            true,
        );
    } else {
        let p = ctx.table_prefix();
        let page_template = ctx
            .query_column(&format!(
                "SELECT meta_value FROM {p}postmeta WHERE post_id = {id} AND meta_key = '_wp_page_template' LIMIT 1"
            ))
            .map_err(|e| e.to_string())?
            .into_iter()
            .next()
            .map(|b| lossy(&b))
            .unwrap_or_default();
        let mb_post = wprs_sdk::MetaBoxPost {
            id,
            post_type: ty.name.to_owned(),
            post_status: status.clone(),
            post_title: lossy(&field(post, "post_title")),
            page_template,
        };
        let update_nonce = nonce(ctx, &format!("update-post_{id}"))?;
        let post_action_url = esc_url(ctx, &post_url)?;
        let boxes = ctx.plugin_extensions.meta_boxes_for(ty.name);
        let mut per_loc: [Vec<(String, String, String)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for mb in boxes {
            let rendered = (mb.render)(ctx, &mb_post);
            if rendered.is_empty() {
                continue;
            }
            let slot = match mb.context.as_str() {
                "side" => 0,
                "advanced" => 2,
                _ => 1,
            };
            per_loc[slot].push((mb.id, mb.title, rendered));
        }
        let mut js_locs: Vec<(&str, Value)> = Vec::new();
        for (idx, location) in ["side", "normal", "advanced"].iter().enumerate() {
            let items = &per_loc[idx];
            if items.is_empty() {
                out.push_str(&format!("\t\t<form class=\"metabox-location-{location}\" onsubmit=\"return false;\">\n\t\t\t<div id=\"poststuff\" class=\"sidebar-open\">\n\t\t\t\t<div id=\"postbox-container-2\" class=\"postbox-container\">\n\t\t\t\t\t<div id=\"{location}-sortables\" class=\"meta-box-sortables\"></div>\t\t\t\t</div>\n\t\t\t</div>\n\t\t</form>\n\t"));
                js_locs.push((location, list(Vec::new())));
            } else {
                out.push_str(&format!(
                    "\t\t<form class=\"metabox-location-{location}\" method=\"post\" action=\"{post_action_url}\">\n\t\t\t<input type=\"hidden\" name=\"action\" value=\"editpost\" />\n\t\t\t<input type=\"hidden\" name=\"post_ID\" value=\"{id}\" />\n\t\t\t<input type=\"hidden\" name=\"post_type\" value=\"{}\" />\n\t\t\t<input type=\"hidden\" name=\"_wpnonce\" value=\"{update_nonce}\" />\n\t\t\t<div id=\"poststuff\" class=\"sidebar-open\">\n\t\t\t\t<div id=\"postbox-container-2\" class=\"postbox-container\">\n\t\t\t\t\t<div id=\"{location}-sortables\" class=\"meta-box-sortables\">",
                    esc_attr(ctx, ty.name.as_bytes())?,
                ));
                let mut js_items = Vec::new();
                for (mb_id, mb_title, mb_html) in items {
                    let esc_id = esc_attr(ctx, mb_id.as_bytes())?;
                    let esc_title = esc_html(ctx, mb_title.as_bytes())?;
                    out.push_str(&format!(
                        "<div id=\"{esc_id}\" class=\"postbox\"><div class=\"postbox-header\"><h2 class=\"hndle\">{esc_title}</h2></div><div class=\"inside\">{mb_html}</div></div>"
                    ));
                    js_items.push(assoc(vec![
                        ("id", text(mb_id.as_bytes())),
                        ("title", text(mb_title.as_bytes())),
                    ]));
                }
                out.push_str("</div>\t\t\t\t</div>\n\t\t\t</div>\n\t\t</form>\n\t");
                js_locs.push((location, list(js_items)));
            }
        }
        out.push('\t');
        let locs_json = json(&assoc(js_locs))?;
        admin.scripts.add_inline_script(
            "wp-edit-post",
            &format!(
                "window._wpLoadBlockEditor.then( function() {{\n\t\twp.data.dispatch( 'core/edit-post' ).setAvailableMetaBoxesPerLocation( {locs_json} );\n\t}} );"
            ),
            true,
        );
    }
    let custom_fields = super::page::user_meta(ctx, admin.user_id, "enable_custom_fields")?
        .is_some_and(|v| v.to_bool());
    if custom_fields {
        return unsupported("the custom fields meta box");
    }
    admin
        .scripts
        .add_inline_script("heartbeat", REFRESH_NONCES, true);
    Ok(out)
}

const REFRESH_NONCES: &str = "( function( $ ) {\n\t\tvar check, timeout;\n\n\t\tfunction schedule() {\n\t\t\tcheck = false;\n\t\t\twindow.clearTimeout( timeout );\n\t\t\ttimeout = window.setTimeout( function() { check = true; }, 300000 );\n\t\t}\n\n\t\t$( document ).on( 'heartbeat-send.wp-refresh-nonces', function( e, data ) {\n\t\t\tvar post_id, $authCheck = $( '#wp-auth-check-wrap' );\n\n\t\t\tif ( check || ( $authCheck.length && ! $authCheck.hasClass( 'hidden' ) ) ) {\n\t\t\t\tif ( ( post_id = $( '#post_ID' ).val() ) && $( '#_wpnonce' ).val() ) {\n\t\t\t\t\tdata['wp-refresh-metabox-loader-nonces'] = {\n\t\t\t\t\t\tpost_id: post_id\n\t\t\t\t\t};\n\t\t\t\t}\n\t\t\t}\n\t\t}).on( 'heartbeat-tick.wp-refresh-nonces', function( e, data ) {\n\t\t\tvar nonces = data['wp-refresh-metabox-loader-nonces'];\n\n\t\t\tif ( nonces ) {\n\t\t\t\tif ( nonces.replace ) {\n\t\t\t\t\tif ( nonces.replace.metabox_loader_nonce && window._wpMetaBoxUrl && wp.url ) {\n\t\t\t\t\t\twindow._wpMetaBoxUrl= wp.url.addQueryArgs( window._wpMetaBoxUrl, { 'meta-box-loader-nonce': nonces.replace.metabox_loader_nonce } );\n\t\t\t\t\t}\n\n\t\t\t\t\tif ( nonces.replace._wpnonce ) {\n\t\t\t\t\t\t$( '#_wpnonce' ).val( nonces.replace._wpnonce );\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}).ready( function() {\n\t\t\tschedule();\n\t\t});\n\t} )( jQuery );";

/// add_query_arg( $key, $value, $url ) for a plain path.
pub fn add_query_arg(ctx: &mut Ctx, name: &str, value: &str, url: &str) -> Result<String> {
    let out = login::add_query_arg(ctx, &[(name, text(value.as_bytes()))], url.as_bytes())?;
    Ok(lossy(&out))
}

/// WP_Theme_JSON_Resolver::get_user_global_styles_post_id(), creating the
/// active theme's user global styles post when it has none.
pub fn user_global_styles_post_id(ctx: &mut Ctx) -> Result<String> {
    match wprs_rest::get_or_create_user_global_styles_post_id(ctx) {
        Ok(id) => Ok(id.map(|id| id.to_string()).unwrap_or_default()),
        Err(wprs_rest::RestError::Unsupported(part)) => unsupported(&part),
        Err(wprs_rest::RestError::Database) => Err("database error".into()),
    }
}

fn preload_path_dep_mask(path: &str, method: &str) -> SqlDepMask {
    let base = SqlDepMask::single(SharedGroup::Options)
        .with(SharedGroup::Posts)
        .with(SharedGroup::Terms)
        .with(SharedGroup::ObjectTerms)
        .with(SharedGroup::Users)
        .with(SharedGroup::UserMeta);
    if method == "GET"
        && (path.starts_with("/wp/v2/posts/")
            || path.starts_with("/wp/v2/pages/")
            || path.starts_with("/wp/v2/navigation"))
    {
        base.with(SharedGroup::PostMeta)
    } else {
        base
    }
}

/// block_editor_rest_api_preload( $preload_paths, $context ).
pub fn block_editor_rest_api_preload(
    ctx: &mut Ctx,
    admin: &mut Admin,
    paths: &[(String, &str)],
) -> Result<()> {
    for hook in [
        "block_editor_rest_api_preload_paths",
        "block_editor_preload_paths",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let cacheable = ctx.cache.shared_active()
        && !ctx.connection.is_dirty_session()
        && [
            "rest_pre_dispatch",
            "rest_post_dispatch",
            "rest_request_before_callbacks",
            "rest_request_after_callbacks",
            "rest_prepare_post",
            "rest_prepare_page",
            "rest_prepare_wp_template",
            "rest_prepare_wp_template_part",
            "rest_prepare_user",
            "rest_endpoints",
            "rest_url",
            "rest_url_prefix",
        ]
        .iter()
        .all(|h| !ctx.hooks().has(h, None, None).to_bool());

    if !cacheable {
        let data = wprs_rest::preload(ctx, paths).map_err(|e| format!("{e:?}"))?;
        admin.scripts.add_inline_script(
            "wp-api-fetch",
            &format!(
                "wp.apiFetch.use( wp.apiFetch.createPreloadingMiddleware( {} ) );",
                json(&data)?
            ),
            true,
        );
        return Ok(());
    }

    let prefix = ctx.table_prefix();
    let uid = admin.user_id;
    let host = String::from_utf8_lossy(&ctx.request_host).into_owned();
    let classic = usize::from(wprs_theme::classic::loaded(ctx).is_some());
    let plugins_key = ctx.loaded_plugin_files.join(",");

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    paths.hash(&mut hasher);
    let paths_hash = hasher.finish();

    let full_mask = SqlDepMask::single(SharedGroup::Options)
        .with(SharedGroup::Posts)
        .with(SharedGroup::PostMeta)
        .with(SharedGroup::Terms)
        .with(SharedGroup::ObjectTerms)
        .with(SharedGroup::Users)
        .with(SharedGroup::UserMeta);
    let full_key = format!(
        "editor_preload_all:{prefix}:{uid}:{host}:{classic}:{plugins_key}:{paths_hash:016x}"
    );
    if let Some(cached_script) = ctx.cache.get_dep_derived::<String>(&full_key, full_mask) {
        admin
            .scripts
            .add_inline_script("wp-api-fetch", &cached_script, true);
        return Ok(());
    }

    // Tier B: Assemble from per-path cached entries (preserving exact order and
    // surviving PostMeta-only writes like `_edit_lock` on 22/24 paths).
    let full_stamp = ctx.cache.dep_stamp(full_mask);
    let mut memo = PhpArray::new();
    for (path, method) in paths {
        if path.is_empty() {
            continue;
        }
        let item_mask = preload_path_dep_mask(path, method);
        let item_key = format!(
            "editor_preload_item:{prefix}:{uid}:{host}:{classic}:{plugins_key}:{method}:{path}"
        );
        let entry_opt: Option<(Vec<u8>, Value)> = if let Some(hit) = ctx
            .cache
            .get_dep_derived::<Option<(Vec<u8>, Value)>>(&item_key, item_mask)
        {
            (*hit).clone()
        } else {
            let item_stamp = ctx.cache.dep_stamp(item_mask);
            let single = wprs_rest::preload(ctx, &[(path.clone(), *method)])
                .map_err(|e| format!("{e:?}"))?;
            let extracted = match single {
                Value::Array(arr) => {
                    if *method == "OPTIONS" {
                        match arr.get_bytes(b"OPTIONS") {
                            Some(Value::Array(opts)) => opts.iter().next().map(|(k, v)| {
                                let key_bytes = match k {
                                    Key::String(b) => b.clone(),
                                    Key::Int(n) => n.to_string().into_bytes(),
                                };
                                (key_bytes, v.clone())
                            }),
                            _ => None,
                        }
                    } else {
                        arr.iter().next().map(|(k, v)| {
                            let key_bytes = match k {
                                Key::String(b) => b.clone(),
                                Key::Int(n) => n.to_string().into_bytes(),
                            };
                            (key_bytes, v.clone())
                        })
                    }
                }
                _ => None,
            };
            if let Some(expected) = item_stamp
                && !ctx.connection.is_dirty_session()
            {
                ctx.cache
                    .set_dep_derived(item_key, Arc::new(extracted.clone()), expected);
            }
            extracted
        };
        if let Some((key_bytes, entry)) = entry_opt {
            let key = Key::from_bytes(key_bytes);
            if *method == "OPTIONS" {
                let options_key = Key::from_bytes(b"OPTIONS".to_vec());
                let mut group = match memo.get(&options_key) {
                    Some(Value::Array(group)) => group.clone(),
                    _ => PhpArray::new(),
                };
                group.insert(key, entry);
                memo.insert(options_key, Value::Array(group));
            } else {
                memo.insert(key, entry);
            }
        }
    }

    let script = format!(
        "wp.apiFetch.use( wp.apiFetch.createPreloadingMiddleware( {} ) );",
        json(&Value::Array(memo))?
    );
    if let Some(expected) = full_stamp
        && !ctx.connection.is_dirty_session()
    {
        ctx.cache
            .set_dep_derived(full_key, Arc::new(script.clone()), expected);
    }
    admin
        .scripts
        .add_inline_script("wp-api-fetch", &script, true);
    Ok(())
}

/// wp_get_referer(): the Referer header unless it is the current URL, as
/// wp_validate_redirect() accepts it (an absolute URL on the home host).
pub fn wp_get_referer(ctx: &mut Ctx) -> Result<Option<String>> {
    let Some(referer) = ctx.http_referer.clone() else {
        return Ok(None);
    };
    require_unhooked(ctx, "allowed_redirect_hosts")?;
    require_unhooked(ctx, "wp_validate_redirect")?;
    let referer = lossy(&referer);
    let uri = lossy(&ctx.request_uri.clone());
    let home = lossy(&option_bytes(ctx, "home")?);
    if referer.is_empty() || referer == uri || referer == format!("{home}{uri}") {
        return Ok(None);
    }
    // wp_validate_redirect( $ref, false ).
    Ok(
        crate::login_post::wp_validate_redirect(ctx, referer.as_bytes())?
            .filter(|r| !r.is_empty())
            .map(|r| lossy(&r)),
    )
}

/// wp_delete_post_revision() of an autosave: wp_delete_post() for a
/// revision without comments, child revisions or attachments.
fn delete_post_revision(ctx: &mut Ctx, id: i64) -> Result<()> {
    for hook in [
        "pre_delete_post",
        "before_delete_post",
        "delete_post",
        "deleted_post",
        "delete_post_revision",
        "deleted_post_revision",
        "wp_delete_post_revision",
        "delete_post_metadata",
        "delete_post_meta",
        "deleted_post_meta",
        "delete_postmeta",
        "deleted_postmeta",
        "clean_post_cache",
        "after_delete_post",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let p = ctx.table_prefix();
    for (what, sql) in [
        (
            "comments",
            format!("SELECT COUNT(*) FROM {p}comments WHERE comment_post_ID = {id}"),
        ),
        (
            "child posts",
            format!("SELECT COUNT(*) FROM {p}posts WHERE post_parent = {id}"),
        ),
        (
            "terms",
            format!("SELECT COUNT(*) FROM {p}term_relationships WHERE object_id = {id}"),
        ),
    ] {
        let count = ctx.query_column(&sql).map_err(|e| e.to_string())?;
        if count.first().is_some_and(|n| n != b"0") {
            return unsupported(&format!("deleting an autosave with {what}"));
        }
    }
    ctx.query_rows(&format!("DELETE FROM {p}postmeta WHERE post_id = {id}"))
        .map_err(|e| e.to_string())?;
    ctx.query_rows(&format!("DELETE FROM {p}posts WHERE ID = {id}"))
        .map_err(|e| e.to_string())?;
    Ok(())
}
