//! wp-admin entry: admin.php's bootstrap checks, auth_redirect() and the
//! authenticated screens that are ported (wp-admin/admin.php,
//! admin-header.php, menu.php, menu-header.php, admin-footer.php).
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod admin_bar_block_templates_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod admin_deprecated_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod admin_screens_remaining_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod admin_template_post_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod ai_client_core_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod ai_client_providers_api;
#[path = "admin_ajax.rs"]
pub mod ajax;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod ajax_tax_media_hooks;
mod anonymous;
pub mod block_editor_settings;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod blocks_cron_editor_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod blocks_rest_revision_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod blocks_view_https_speculative_api;
mod boot_pages;
mod comment;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod comment_hooks_api;
#[path = "edit_comments/bulk.rs"]
mod comments_bulk;
#[path = "edit_comments/list.rs"]
pub mod comments_list;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod compat_cache_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod core_abilities_ai_editor_recovery_token_conn_http_list_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod core_adminbar_ability_recovery_deps_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod core_final_remaining_classes_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod core_pointers_events_importer_cache_http_nav_phpass_hook_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod core_snoopy_lists_viewcfg_error_health_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod core_speculation_cache_http_fatal_debug_privacy_regex_interactivity_api;
pub mod cron;
pub(crate) mod cross_origin;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/custom_background.rs"]
pub(crate) mod custom_background;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/custom_image_header.rs"]
pub(crate) mod custom_header;
pub mod customize;
pub(crate) mod customize_controls_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod customize_image;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod customize_manager_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod customize_nav_menus;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod customize_selective_refresh;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod customize_settings_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod customize_widgets_api;
pub mod dashboard;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod dashboard_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod dashboard_screen_api;
pub mod edit;
mod edit_form_attachment;
pub mod edit_form_blocks;
pub mod editor;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod editor_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod feed_connectors_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod feed_formatting_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod feeds_adminbar_export_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/file/helpers.rs"]
pub(crate) mod file_helpers;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/file/operations.rs"]
pub(crate) mod file_ops;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/file_upload_upgrader.rs"]
pub(crate) mod file_upload_upgrader;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/wp_filesystem_direct.rs"]
pub(crate) mod filesystem_direct;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod filesystem_remote;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod final_single_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod final_small_files_functions_api;
#[path = "options_general.rs"]
mod general;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod general_template_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod getid3_modules_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod http_discovery_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod http_plugin_load_hooks_api;
pub mod iframe_assets;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod includes_deprecated_part1_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod includes_deprecated_part2_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod l10n_classes_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod l10n_core_api;
pub(crate) mod links;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod list_block_upgrader_hooks_api;
#[path = "includes/wp_list_table/base.rs"]
pub mod list_table;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/wp_list_table/api.rs"]
pub(crate) mod list_table_api;
pub(crate) mod list_table_subclasses_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod list_tables_diff_atom_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod load_noop_api;
#[path = "media_new.rs"]
pub mod media;
pub mod media_ajax;
pub mod media_enqueue;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/media/helpers.rs"]
pub(crate) mod media_helpers;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod media_hooks_widgets;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/wp_media_list_table.rs"]
pub(crate) mod media_list_table;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod media_ops;
pub mod menu;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod meta_boxes_tax_media;
mod misc;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/misc/rewrite.rs"]
pub(crate) mod misc_rewrite;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod misc_three_two_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod misc_two_one_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod ms_admin_and_list_tables_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod ms_deprecated_network_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod ms_functions_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod ms_site_network_blogs_load_constants_api;
pub mod multisite_ops;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod nav_menu_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod option_meta_hooks_api;
pub mod options;
pub mod page;
#[path = "options_permalink/screen.rs"]
pub mod permalink;
#[path = "options_permalink/template.rs"]
mod permalink_template;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod pluggable_schema_misc_api;
#[path = "includes/plugin.rs"]
pub(crate) mod plugin_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod pomo_api;
#[path = "includes/ajax_actions/posts.rs"]
pub(crate) mod post_ajax;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod post_functions_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod post_metabox_plugin_template_api;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/wp_posts_list_table.rs"]
pub(crate) mod posts_list_table_api;
mod pre_admin;
mod privacy_export;
mod privacy_requests;
pub mod profile;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod psr_interfaces_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod rest_ajax_plugins_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod rest_plugins_apppass_fonts_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod rest_posts_rss_pop3_json_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod rest_remaining_controllers_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod rest_templates_styles_comments_users_api;
mod revision;
pub mod routes;
#[path = "includes/wp_screen/state.rs"]
pub mod screen;
#[path = "includes/ajax_actions/screen.rs"]
pub mod screen_ajax;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod screen_post_api;
pub mod screens;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod script_pluggable_login_hooks_api;
#[path = "options_reading.rs"]
mod settings;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod signup_ajax_rss_install_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod simplepie_core_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod simplepie_extras_api;
pub mod site_health;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/wp_site_icon.rs"]
pub(crate) mod site_icon;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod speculative_widgets_blocks_hooks_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod taxonomy_media_helpers;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod template_misc_api;
#[path = "edit_tags.rs"]
pub mod terms;
#[cfg(any(test, feature = "compat-apis"))]
#[path = "includes/wp_terms_list_table.rs"]
pub(crate) mod terms_list_table;
mod text_diff;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod text_diff_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod theme_api;
pub mod theme_switch;
pub mod themes;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod upgrader_core_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod upgrader_skins_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod upgrader_skins_extra_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod user_fonts_dashboard_misc_api;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod widgets_wp_plugins_hooks_api;
pub use themes::human_time_diff;
#[cfg(any(test, feature = "compat-apis"))]
pub(crate) mod user_ability_template_hooks_api;
pub mod user_edit;
mod users;
#[path = "includes/ajax_actions/utility.rs"]
pub(crate) mod utility_ajax;
#[path = "widgets.rs"]
mod widgets_screen;
pub mod wprs_update;

use crate::Ctx;
use wprs_feeds::Response;
use wprs_hooks::HookContext;
use wprs_php::Value;

pub use screens::wp_version_check;
pub use site_health::async_test as site_health_test;
pub use site_health::directory_sizes as site_health_sizes;
pub use site_health::wp_cron_scheduled_check as site_health_scheduled_check;
pub use theme_switch::check_theme_switched;
pub use themes::INSTALLED_CLASSIC_THEMES;

pub type Result<T> = std::result::Result<T, String>;

pub fn unsupported<T>(part: &str) -> Result<T> {
    Err(format!("wp-admin behavior is not implemented: {part}"))
}

pub fn text(value: &[u8]) -> Value {
    Value::String(value.to_vec())
}

/// WordPress `WP::parse_request()` core `_post_format_request` (admin branch)
/// followed by `apply_filters( 'request', $query_vars )`.
pub fn apply_request_filter(
    ctx: &mut Ctx,
    mut vars: wprs_php::PhpArray,
) -> Result<wprs_php::PhpArray> {
    // wp-includes/post-formats.php::_post_format_request(): in admin
    // (`is_admin()` is true), rewrite bare core post format slugs to
    // `post-format-<slug>` without overriding `post_type`.
    const FORMAT_SLUGS: &[&str] = &[
        "aside", "chat", "gallery", "link", "image", "quote", "status", "video", "audio",
    ];
    let format_key = wprs_php::Key::from_bytes(b"post_format".to_vec());
    if let Some(Value::String(slug)) = vars.get(&format_key).cloned()
        && FORMAT_SLUGS.iter().any(|s| s.as_bytes() == slug.as_slice())
    {
        let prefixed = [b"post-format-".as_slice(), slug.as_slice()].concat();
        vars.insert(format_key, Value::String(prefixed));
    }
    match wprs_hooks::apply_filters(ctx, "request", Value::Array(vars), &[]) {
        Value::Array(filtered) => Ok(filtered),
        _ => unsupported("non-array request filter result"),
    }
}

pub fn require_unhooked(ctx: &mut Ctx, hook: &str) -> Result<()> {
    // default-filters.php's list_cats wptexturize is applied by the screens
    // that print category names; only other callbacks refuse.
    if hook == "list_cats"
        && ctx.hooks().callback_count(hook) == 1
        && ctx
            .hooks()
            .has(hook, Some("wptexturize"), Some(10))
            .to_bool()
    {
        return Ok(());
    }
    if ctx.hooks().has(hook, None, None).to_bool() {
        return unsupported(&format!("{hook} callbacks"));
    }
    Ok(())
}

/// wp-admin/admin-ajax.php POST requests without auth cookies.
pub fn ajax_logged_out_post(ctx: &mut Ctx, query: &str) -> Result<Response> {
    ajax::serve(ctx, query)
}

pub fn serve(ctx: &mut Ctx, path: &str, query: &str) -> Result<Option<Response>> {
    if let Some(response) = pre_admin::serve(ctx, path, query)? {
        return Ok(Some(response));
    }
    let Some(screen) = routes::find(path) else {
        return Ok(None);
    };
    // wp-settings.php: an active classic theme's functions.php,
    // after_setup_theme, init and wp_loaded run before admin.php.
    wprs_theme::classic::load_theme(ctx).map_err(|e| e.to_string())?;
    wprs_theme::classic::init(ctx).map_err(|e| e.to_string())?;
    if ctx.method != "GET" && !(ctx.method == "POST" && screen.post) {
        return Ok(None);
    }
    if let Some(constant) = ctx.unported_login_constant {
        return Err(format!("admin auth redirect with {constant}"));
    }
    // admin.php: nocache_headers(), then the database upgrade checks.
    if wprs_options::get(ctx, "db_upgraded", None)
        .map_err(|e| e.to_string())?
        .to_bool()
    {
        return unsupported("admin bootstrap after a database upgrade");
    }
    if ctx.hooks().has("nocache_headers", None, None).to_bool() {
        return unsupported("admin nocache_headers filter");
    }
    match wprs_options::get(ctx, "siteurl", None).map_err(|e| e.to_string())? {
        Value::String(url) if url.starts_with(b"http://") || url.starts_with(b"https://") => (),
        _ => return unsupported("admin redirect for non-HTTP(S) site URLs"),
    };
    // auth_redirect(): wp_validate_auth_cookie( '', '' ) reads SECURE_AUTH_COOKIE
    // on HTTPS and AUTH_COOKIE over plain HTTP.
    require_unhooked(ctx, "secure_auth_redirect")?;
    require_unhooked(ctx, "auth_redirect_scheme")?;
    let Some(user_id) = auth_cookie_user(ctx)? else {
        return anonymous::redirect(ctx);
    };
    ctx.current_user = user_id;
    // blocks/post-excerpt.php: `if ( is_admin() )` adds
    // block_core_post_excerpt_excerpt_length (101) at PHP_INT_MAX.
    ctx.hooks().add(
        "excerpt_length",
        "block_core_post_excerpt_excerpt_length",
        i64::MAX,
        wprs_hooks::Callback {
            function: std::sync::Arc::new(|_: &mut Ctx, _: &[Value]| Value::Int(101)),
            accepted_args: 1,
        },
    );
    wprs_hooks::do_action(
        ctx,
        "auth_redirect",
        &[Value::Int(
            i64::try_from(user_id).map_err(|_| "user IDs past i64")?,
        )],
    );
    // WordPress checks `use_ssl` here to upgrade HTTP -> HTTPS when TLS is
    // configured; proceed cleanly instead of failing with 501 on HTTP hosts.
    let _ = page::user_option(ctx, user_id, "use_ssl");
    (screen.handler)(ctx, screen.file, query).map(Some)
}

/// wp_validate_auth_cookie( '', '' ) in wp-admin: checks SECURE_AUTH_COOKIE
/// on HTTPS (or HTTPS siteurl) and AUTH_COOKIE over plain HTTP.
pub(crate) fn auth_cookie_user(ctx: &mut Ctx) -> Result<Option<u64>> {
    require_unhooked(ctx, "determine_current_user")?;
    let siteurl = page::option_bytes(ctx, "siteurl")?;
    let names = wprs_auth::cookie::CookieNames::new(&siteurl);
    let net_names = if ctx.is_multisite {
        let net_url = multisite_ops::network_site_url(ctx, "");
        let net_trimmed = net_url.trim_end_matches('/');
        Some(wprs_auth::cookie::CookieNames::new(net_trimmed.as_bytes()))
    } else {
        None
    };
    let find_cookie = |ctx: &Ctx, cookie_name: &str, net_cookie: Option<&str>| -> Option<Vec<u8>> {
        let direct = ctx
            .cookies
            .iter()
            .find(|(n, _)| n == cookie_name.as_bytes())
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty());
        if direct.is_some() {
            return direct;
        }
        net_cookie.and_then(|net_name| {
            ctx.cookies
                .iter()
                .find(|(n, _)| n == net_name.as_bytes())
                .map(|(_, v)| v.clone())
                .filter(|v| !v.is_empty())
        })
    };
    let is_https = ctx.is_ssl() || ctx.force_ssl_admin() || siteurl.starts_with(b"https://");
    if is_https
        && let Some(cookie) = find_cookie(
            ctx,
            &names.secure_auth,
            net_names.as_ref().map(|n| n.secure_auth.as_str()),
        )
        && let Some(uid) =
            wprs_auth::cookie::wp_validate_auth_cookie(ctx, &cookie, "secure_auth", false)
                .map_err(|e| e.to_string())?
    {
        return Ok(Some(uid));
    }
    match find_cookie(
        ctx,
        &names.auth,
        net_names.as_ref().map(|n| n.auth.as_str()),
    ) {
        Some(cookie) => wprs_auth::cookie::wp_validate_auth_cookie(ctx, &cookie, "auth", false)
            .map_err(|e| e.to_string()),
        None => Ok(None),
    }
}

/// Dispatch a plugin-registered `admin-ajax.php` action (`wp_ajax_{action}` / `wp_ajax_nopriv_{action}`).
pub(crate) fn dispatch_plugin_ajax(ctx: &mut Ctx, query: &str, user_id: u64) -> Option<Response> {
    if ctx.plugin_extensions.ajax_actions.is_empty() {
        return None;
    }
    let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
    let post = if ctx.method == "POST" {
        wprs_php::functions::parse_str_arrays(&ctx.rest_body.0)
    } else {
        wprs_php::PhpArray::new()
    };
    let k = wprs_php::Key::from_bytes(b"action".to_vec());
    let action_bytes = match post.get(&k).or_else(|| get.get(&k)) {
        Some(Value::String(s)) => s,
        _ => return None,
    };
    let action = String::from_utf8_lossy(action_bytes).into_owned();
    let reg = ctx
        .plugin_extensions
        .find_ajax_action(&action, user_id != 0)?;
    let req = wprs_sdk::PluginAjaxRequest {
        action,
        method: ctx.method.clone(),
        query: get,
        post,
        raw_query: query.to_owned(),
        cookies: ctx.cookies.clone(),
        user_id,
    };
    let resp = (reg.handler)(ctx, &req);
    let mut headers = resp.headers;
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("X-Robots-Tag"))
    {
        headers.push(("X-Robots-Tag".into(), "noindex".into()));
    }
    Some(Response {
        status: resp.status,
        headers,
        body: resp.body,
    })
}

/// wp-admin/admin-ajax.php for a request carrying an auth cookie.
pub fn ajax(ctx: &mut Ctx, query: &str) -> Result<Response> {
    // The heartbeat runs the whole admin-ajax.php flow in ajax.rs: it
    // authenticates with the logged-in cookie too, within the grace hour.
    if ajax::is_heartbeat(ctx, query) {
        return ajax::serve(ctx, query);
    }
    if wprs_options::get(ctx, "db_upgraded", None)
        .map_err(|e| e.to_string())?
        .to_bool()
    {
        return unsupported("admin-ajax.php after a database upgrade");
    }
    match wprs_options::get(ctx, "siteurl", None).map_err(|e| e.to_string())? {
        Value::String(url) if url.starts_with(b"http://") || url.starts_with(b"https://") => (),
        _ => return unsupported("admin-ajax.php for non-HTTP(S) site URLs"),
    };
    let Some(user_id) = auth_cookie_user(ctx)? else {
        if let Some(resp) = dispatch_plugin_ajax(ctx, query, 0) {
            return Ok(resp);
        }
        return Ok(Response {
            status: 400,
            headers: vec![
                ("Content-Type".into(), "text/html; charset=UTF-8".into()),
                ("X-Robots-Tag".into(), "noindex".into()),
            ],
            body: b"0".to_vec(),
        });
    };
    ctx.current_user = user_id;
    if let Some(resp) = dispatch_plugin_ajax(ctx, query, user_id) {
        return Ok(resp);
    }
    // The media actions (query-attachments, save-attachment); every other
    // action goes to the term actions.
    if let Some(response) = screen_ajax::serve(ctx, query)? {
        return Ok(response);
    }
    if let Some(response) = utility_ajax::serve(ctx, query)? {
        return Ok(response);
    }
    if let Some(response) = post_ajax::serve(ctx, query)? {
        return Ok(response);
    }
    if let Some(response) = media_ajax::serve(ctx, query)? {
        return Ok(response);
    }
    if let Some(response) = crate::dispatch_extra_admin_ajax(ctx, query)? {
        return Ok(response);
    }
    terms::ajax(ctx, query)
}

/// Resolve the WordPress `wp-content` directory on disk for `root`.
pub(crate) fn content_dir(root: &std::path::Path) -> std::path::PathBuf {
    let direct = root.join("wp-content");
    if direct.is_dir() {
        return direct;
    }
    let assets = root.join("assets").join("wp-content");
    if assets.is_dir() { assets } else { direct }
}

/// Resolve a subdirectory under `wp-content` (such as `"themes"`, `"plugins"`,
/// or `"uploads"`).
pub fn content_subdir(root: &std::path::Path, sub: &str) -> std::path::PathBuf {
    let direct = root.join("wp-content").join(sub);
    if direct.is_dir() {
        return direct;
    }
    let assets = root.join("assets").join("wp-content").join(sub);
    if assets.is_dir() { assets } else { direct }
}

/// Resolve a specific theme directory (`wp-content/themes/<slug>`).
pub fn theme_dir(root: &std::path::Path, slug: &str) -> std::path::PathBuf {
    let direct = root.join("wp-content").join("themes").join(slug);
    if direct.is_dir() {
        return direct;
    }
    let assets = root
        .join("assets")
        .join("wp-content")
        .join("themes")
        .join(slug);
    if assets.is_dir() { assets } else { direct }
}
