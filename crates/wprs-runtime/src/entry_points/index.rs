//! index.php: the front controller for requests that reach it through
//! the rewrite rules (and wp-trackback.php, which runs wp() itself), with
//! the helpers only it uses.
use crate::{Ctx, login, option_text};

/// revision.php::_show_post_preview.
fn show_post_preview(
    ctx: &mut Ctx,
    get: &wprs_php::PhpArray,
    logged_in: Option<&[u8]>,
) -> Result<Option<wprs_feeds::Response>, String> {
    use wprs_php::{Key, Value};
    let (Some(id), Some(nonce)) = (
        get.get(&Key::from_bytes(b"preview_id".to_vec())),
        get.get(&Key::from_bytes(b"preview_nonce".to_vec())),
    ) else {
        return Ok(None);
    };
    let Value::String(nonce) = nonce else {
        return Err("non-string preview nonces".into());
    };
    let action = Value::String(format!("post_preview_{}", id.to_int()).into_bytes());
    let token = if ctx.current_user == 0 {
        Vec::new()
    } else {
        wprs_auth::cookie::session_token(logged_in)
    };
    let user = ctx.current_user;
    let valid = wprs_auth::cookie::wp_verify_nonce(ctx, nonce, &action, user, &token)
        .map_err(|e| e.to_string())?;
    if valid.is_none() {
        // wp_die( __( 'Sorry, you are not allowed to preview drafts.' ), 403 ).
        return login::die_page(
            ctx,
            b"WordPress &rsaquo; Error",
            b"<div class=\"wp-die-message\">Sorry, you are not allowed to preview drafts.</div>",
            403,
            Vec::new(),
        )
        .map(Some);
    }
    ctx.show_post_preview = true;
    Ok(None)
}

/// `_wp_customize_include()` + `WP_Customize_Manager::setup_theme()` +
/// `customize_preview_init()` for front-end Customizer preview requests.
fn setup_customize_preview(
    ctx: &mut Ctx,
    get: &wprs_php::PhpArray,
) -> Result<Option<wprs_feeds::Response>, String> {
    use std::sync::Arc;
    use wprs_hooks::Callback;
    use wprs_php::{Key, Value};
    use wprs_query::QueryContext as _;

    let post = if ctx.method == "POST" && !ctx.rest_body.0.is_empty() {
        wprs_php::functions::parse_str_arrays(&ctx.rest_body.0)
    } else {
        wprs_php::PhpArray::new()
    };

    let post_str = |name: &[u8]| -> Option<String> {
        match post.get(&Key::from_bytes(name.to_vec())) {
            Some(Value::String(s)) if !s.is_empty() => {
                Some(String::from_utf8_lossy(s).into_owned())
            }
            _ => None,
        }
    };
    let req_str = |name: &[u8]| -> Option<String> {
        if let Some(s) = post_str(name) {
            return Some(s);
        }
        match get.get(&Key::from_bytes(name.to_vec())) {
            Some(Value::String(s)) if !s.is_empty() => {
                Some(String::from_utf8_lossy(s).into_owned())
            }
            _ => None,
        }
    };

    let raw_uuid = req_str(b"customize_changeset_uuid");
    let wp_customize_on = req_str(b"wp_customize").as_deref() == Some("on");
    if raw_uuid.is_none() && !wp_customize_on {
        return Ok(None);
    }

    let uuid = if let Some(u) = raw_uuid {
        let sanitized: String = u
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-' || *c == '_')
            .collect();
        if !crate::admin::customize::wp_is_uuid(&sanitized) {
            return login::die_page(
                ctx,
                b"WordPress &rsaquo; Error",
                b"<div class=\"wp-die-message\">Invalid changeset UUID</div>",
                500,
                Vec::new(),
            )
            .map(Some);
        }
        sanitized
    } else {
        crate::admin::customize::wp_generate_uuid4()
    };

    let messenger_channel = req_str(b"customize_messenger_channel").map(|s| {
        s.to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-' || *c == '_')
            .collect::<String>()
    });
    let autosaved = req_str(b"customize_autosaved").is_some();

    let can_customize = wprs_auth::capabilities::current_user_can(ctx, b"customize", &[])
        .map_err(|e| e.to_string())?;

    let p = ctx.table_prefix();
    let esc_uuid = crate::admin::customize::sql_escape(&uuid);
    let rows = ctx
        .query_rows(&format!(
            "SELECT ID, post_status, post_content \
             FROM {p}posts \
             WHERE post_type = 'customize_changeset' AND post_name = '{esc_uuid}' \
             ORDER BY ID DESC LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    let changeset_content = rows
        .first()
        .map(|r| crate::admin::customize::row_string(r, "post_content"));

    if !can_customize && changeset_content.is_none() {
        return login::die_page(
            ctx,
            b"WordPress &rsaquo; Error",
            b"<div class=\"wp-die-message\">Non-existent changeset UUID.</div>",
            500,
            Vec::new(),
        )
        .map(Some);
    }

    if let Some(ref channel) = messenger_channel
        && !can_customize
    {
        let site = String::from_utf8_lossy(&option_text(ctx, "siteurl"))
            .trim_end_matches('/')
            .to_string();
        let settings_json = serde_json::to_string(&serde_json::json!({
            "messengerArgs": {
                "channel": channel,
                "url": format!("{site}/wp-admin/customize.php"),
            },
            "error": -1,
        }))
        .unwrap_or_else(|_| "{}".to_string());
        let body = format!(
            "<div class=\"wp-die-message\">Unauthorized. You may remove the <code>customize_messenger_channel</code> param to preview as frontend.\
             <script src=\"{site}/wp-includes/js/jquery/jquery.min.js?ver=3.7.1\" id=\"jquery-core-js\"></script>\n\
             <script src=\"{site}/wp-includes/js/jquery/jquery-migrate.min.js?ver=3.4.1\" id=\"jquery-migrate-js\"></script>\n\
             <script src=\"{site}/wp-includes/js/underscore.min.js?ver=1.13.8\" id=\"underscore-js\"></script>\n\
             <script src=\"{site}/wp-includes/js/customize-base.min.js?ver=7.2\" id=\"customize-base-js\"></script>\n\
             <script>\n\
             \t\t\t( function( api, settings ) {{\n\
             \t\t\t\tvar preview = new api.Messenger( settings.messengerArgs );\n\
             \t\t\t\tpreview.send( 'iframe-loading-error', settings.error );\n\
             \t\t\t}} )( wp.customize, {settings_json} );\n\
             \t\t\t\n//# sourceURL=WP_Customize_Manager%3A%3Awp_die\n\
             </script>\n\
             </div>"
        );
        return login::die_page(
            ctx,
            b"WordPress &rsaquo; Error",
            body.as_bytes(),
            500,
            vec![(
                "X-Robots-Tag".to_string(),
                "noindex, nofollow, noarchive".to_string(),
            )],
        )
        .map(Some);
    }

    let stylesheet = String::from_utf8_lossy(&option_text(ctx, "stylesheet")).into_owned();
    let custom_css_key = format!("custom_css[{stylesheet}]");
    let mut custom_css: Option<String> = None;
    let mut theme_mod_overrides: Vec<(String, Value)> = Vec::new();
    let mut settings_values: Vec<(String, serde_json::Value)> = Vec::new();

    if let Some(content) = changeset_content
        && let Ok(serde_json::Value::Object(map)) =
            serde_json::from_str::<serde_json::Value>(&content)
    {
        for (id, entry) in map {
            let Some(val) = entry.get("value") else {
                continue;
            };
            settings_values.push((id.clone(), val.clone()));
            if id == custom_css_key {
                if let Some(s) = val.as_str() {
                    custom_css = Some(s.to_string());
                }
                continue;
            }
            let php_val = match val {
                serde_json::Value::String(s) => Value::String(s.as_bytes().to_vec()),
                serde_json::Value::Number(n) => {
                    if let Some(i) = n.as_i64() {
                        Value::Int(i)
                    } else {
                        Value::String(n.to_string().into_bytes())
                    }
                }
                serde_json::Value::Bool(b) => Value::Bool(*b),
                _ => continue,
            };
            match id.as_str() {
                "blogname" | "blogdescription" | "show_on_front" | "page_on_front"
                | "page_for_posts" | "site_icon" | "posts_per_page" | "date_format"
                | "time_format" => {
                    let hook_name = format!("pre_option_{id}");
                    let v = php_val.clone();
                    ctx.hooks.add(
                        &hook_name,
                        &format!("customize_preview_{id}"),
                        10,
                        Callback {
                            function: Arc::new(move |_ctx, _args| v.clone()),
                            accepted_args: 1,
                        },
                    );
                }
                _ => {
                    theme_mod_overrides.push((id, php_val));
                }
            }
        }
    }

    if !theme_mod_overrides.is_empty() {
        let hook_name = format!("option_theme_mods_{stylesheet}");
        ctx.hooks.add(
            &hook_name,
            "customize_preview_theme_mods",
            10,
            Callback {
                function: Arc::new(move |_ctx, args| {
                    let mut arr = match args.first() {
                        Some(Value::Array(a)) => a.clone(),
                        _ => wprs_php::PhpArray::new(),
                    };
                    for (k, v) in &theme_mod_overrides {
                        arr.insert(Key::from_bytes(k.as_bytes().to_vec()), v.clone());
                    }
                    Value::Array(arr)
                }),
                accepted_args: 1,
            },
        );
    }

    let preview = wprs_theme::ThemeContext::theme_state(ctx)
        .features
        .get_mut::<wprs_theme::customize_preview::CustomizePreview>();
    preview.active = true;
    preview.uuid = uuid;
    preview.stylesheet = stylesheet;
    preview.messenger_channel = messenger_channel;
    preview.autosaved = autosaved;
    preview.custom_css = custom_css;
    preview.can_customize = can_customize;
    preview.settings_values = settings_values;

    // WP_Customize_Selective_Refresh::handle_render_partials_request()
    // (wp-includes/customize/class-wp-customize-selective-refresh.php).
    if let Some(render_var) = post_str(b"wp_customize_render_partials")
        && render_var != "0"
    {
        return Ok(Some(handle_render_partials_request(&post)));
    }

    Ok(None)
}

fn handle_render_partials_request(post: &wprs_php::PhpArray) -> wprs_feeds::Response {
    use serde_json::{Map, Value as Json, json};
    use wprs_php::{Key, Value};

    let json_reply = |status: u16, value: Json| -> wprs_feeds::Response {
        let body = serde_json::to_string(&value)
            .unwrap_or_else(|_| "{\"success\":false}".to_string())
            .into_bytes();
        wprs_feeds::Response {
            status,
            headers: vec![
                (
                    "Content-Type".to_string(),
                    "application/json; charset=UTF-8".to_string(),
                ),
                (
                    "X-Robots-Tag".to_string(),
                    "noindex, nofollow, noarchive".to_string(),
                ),
                ("X-Content-Type-Options".to_string(), "nosniff".to_string()),
                (
                    "Expires".to_string(),
                    "Wed, 11 Jan 1984 05:00:00 GMT".to_string(),
                ),
                (
                    "Cache-Control".to_string(),
                    "no-cache, must-revalidate, max-age=0, no-store, private".to_string(),
                ),
            ],
            body,
        }
    };

    let Some(raw_partials) = post.get(&Key::from_bytes(b"partials".to_vec())) else {
        return json_reply(400, json!({"success": false, "data": "missing_partials"}));
    };
    let raw_str = match raw_partials {
        Value::String(s) => String::from_utf8_lossy(s).into_owned(),
        _ => String::new(),
    };
    let parsed: Json = match serde_json::from_str::<Json>(&raw_str) {
        Ok(v) if v.is_object() || v.is_array() => v,
        _ => {
            return json_reply(200, json!({"success": false, "data": "malformed_partials"}));
        }
    };

    let contents = match parsed {
        Json::Array(arr) => {
            let mut out = Map::new();
            for (idx, item) in arr.into_iter().enumerate() {
                if !item.is_array() {
                    return json_reply(
                        200,
                        json!({"success": false, "data": "malformed_container_contexts"}),
                    );
                }
                out.insert(idx.to_string(), Json::Null);
            }
            if out.is_empty() {
                json!([])
            } else {
                Json::Object(out)
            }
        }
        Json::Object(map) => {
            let mut out = Map::new();
            for (partial_id, container_contexts) in map {
                if !container_contexts.is_array() {
                    return json_reply(
                        200,
                        json!({"success": false, "data": "malformed_container_contexts"}),
                    );
                }
                out.insert(partial_id, Json::Null);
            }
            if out.is_empty() {
                json!([])
            } else {
                Json::Object(out)
            }
        }
        _ => unreachable!(),
    };

    json_reply(
        200,
        json!({
            "success": true,
            "data": {
                "contents": contents,
                "errors": [],
                "nav_menu_instance_args": [],
                "setting_validities": [],
            }
        }),
    )
}

/// functions.php::do_favicon: redirect to the site icon or the default
/// WordPress logo, after WP::send_headers and the template_redirect Link headers.
fn do_favicon(
    ctx: &mut Ctx,
    main: &wprs_query::wp_query::WpQuery,
) -> Result<wprs_feeds::Response, String> {
    wprs_feeds::robots::dispatch_do_favicon(ctx);
    wprs_hooks::do_action(ctx, "do_faviconico", &[]);
    if option_text(ctx, "site_icon") != b"" && option_text(ctx, "site_icon") != b"0" {
        return Err("Theme rendering is not implemented: site icon favicons".into());
    }
    let fallback = login::includes_url(ctx, "images/w-logo-gray-white-bg.png")?;
    let url = match wprs_hooks::apply_filters(
        ctx,
        "get_site_icon_url",
        wprs_php::Value::String(fallback),
        &[wprs_php::Value::Int(32), wprs_php::Value::Int(0)],
    ) {
        wprs_php::Value::String(url) => url,
        _ => return Err("Theme rendering is not implemented: non-string site icon URLs".into()),
    };
    let charset = String::from_utf8_lossy(&option_text(ctx, "blog_charset")).into_owned();
    let mut headers = vec![(
        "Content-Type".to_string(),
        format!("text/html; charset={charset}"),
    )];
    headers.extend(wprs_theme::page::link_headers(ctx, main).map_err(|e| e.to_string())?);
    login::redirect(ctx, headers, url, 302)
}

/// canonical.php::wp_redirect_admin_locations.
fn wp_redirect_admin_locations(
    ctx: &mut Ctx,
    main: &wprs_query::wp_query::WpQuery,
) -> Result<Option<wprs_feeds::Response>, String> {
    let rw = wprs_query::rewrite::Rewrite::load(ctx).map_err(|e| e.to_string())?;
    if !(main.flags.is_404 && rw.using_permalinks()) {
        return Ok(None);
    }
    let uri = ctx.request_uri.clone();
    let mut requested = uri.as_slice();
    while let Some(rest) = requested
        .strip_suffix(b"/")
        .or_else(|| requested.strip_suffix(b"\\"))
    {
        requested = rest;
    }
    let requested = requested.to_vec();
    // Headers already sent: WP::send_headers (Content-Type, 404 nocache) and
    // the priority-11 rest_output_link_header / wp_shortlink_header.
    let charset = String::from_utf8_lossy(&option_text(ctx, "blog_charset")).into_owned();
    let mut headers = vec![(
        "Content-Type".to_string(),
        format!("text/html; charset={charset}"),
    )];
    headers.push(("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()));
    headers.push((
        "Cache-Control".into(),
        "no-cache, must-revalidate, max-age=0, no-store, private".into(),
    ));
    headers.extend(wprs_theme::page::link_headers(ctx, main).map_err(|e| e.to_string())?);
    let custom_login_active = ctx
        .plugin_extensions
        .security_policy
        .as_ref()
        .is_some_and(|p| p.custom_login_slug.is_some());
    let admins = [
        login::home_url_relative(ctx, "wp-admin")?,
        login::home_url_relative(ctx, "dashboard")?,
        login::home_url_relative(ctx, "admin")?,
        login::site_url(ctx, "dashboard", Some("relative"))?,
        login::site_url(ctx, "admin", Some("relative"))?,
    ];
    if admins.contains(&requested) {
        if custom_login_active
            && !ctx
                .cookies
                .iter()
                .any(|(n, _)| n.starts_with(b"wordpress_logged_in_"))
        {
            return Ok(Some(wprs_feeds::Response {
                status: 404,
                headers,
                body: b"<!doctype html><html><head><title>404 Not Found</title></head><body><h1>404 Not Found</h1></body></html>".to_vec(),
            }));
        }
        let location = login::admin_url(ctx, "", "admin")?;
        return login::redirect(ctx, headers, location, 302).map(Some);
    }
    let logins = [
        login::home_url_relative(ctx, "wp-login.php")?,
        login::home_url_relative(ctx, "login.php")?,
        login::home_url_relative(ctx, "login")?,
        login::site_url(ctx, "login", Some("relative"))?,
    ];
    if logins.contains(&requested) {
        if custom_login_active {
            return Ok(Some(wprs_feeds::Response {
                status: 404,
                headers,
                body: b"<!doctype html><html><head><title>404 Not Found</title></head><body><h1>404 Not Found</h1></body></html>".to_vec(),
            }));
        }
        let location = login::wp_login_url(ctx)?;
        return login::redirect(ctx, headers, location, 302).map(Some);
    }
    Ok(None)
}

/// The PHP files in the WordPress root directory.
const ROOT_PHP_FILES: &[&str] = &[
    "/index.php",
    "/wp-activate.php",
    "/wp-blog-header.php",
    "/wp-comments-post.php",
    "/wp-config-sample.php",
    "/wp-config.php",
    "/wp-cron.php",
    "/wp-links-opml.php",
    "/wp-load.php",
    "/wp-login.php",
    "/wp-mail.php",
    "/wp-settings.php",
    "/wp-signup.php",
    "/wp-trackback.php",
    "/xmlrpc.php",
];

/// A request the web server hands to index.php (WordPress's rewrite rules
/// send what is not a file or directory there) although it looks like
/// another entry point: a root-level `.php` name that is not a file, or a
/// core directory without its trailing slash. Encoded and dot-segment
/// paths stay refused.
fn reaches_index(path: &str) -> bool {
    if matches!(path, "/wp-admin" | "/wp-content" | "/wp-includes") {
        return true;
    }
    // assets::serve answers what exists under the asset directories; a
    // request that gets this far there is not a file.
    if [
        "/wp-content/",
        "/wp-includes/",
        "/wp-admin/js/",
        "/wp-admin/css/",
        "/wp-admin/images/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
    {
        return true;
    }
    path.ends_with(".php")
        && path.len() > ".php".len() + 1
        && path[1..].bytes().all(|c| c != b'/' && c != b'%')
        && !path.starts_with("/.")
        && !ROOT_PHP_FILES.contains(&path)
}

/// index.php front controller for GET requests that the ported layers cover
/// (and wp-trackback.php), after the root entry points and wp-admin have
/// declined the request.
pub(crate) fn serve(
    ctx: &mut Ctx,
    path: &str,
    query: &str,
) -> Result<Option<wprs_feeds::Response>, String> {
    // Requests that do not map to a file reach index.php through the rewrite
    // rules; other PHP entry points (wp-login.php, xmlrpc.php, wp-admin/*)
    // are not served by this front controller. Public assets were handled
    // before database checkout.
    // wp-trackback.php runs wp( array( 'tb' => '1' ) ) itself, without the
    // template loader.
    let trackback_entry =
        path == "/wp-trackback.php" && (ctx.method == "GET" || ctx.method == "POST");
    let other_entry_point = (path.ends_with(".php") && path != "/index.php" && !trackback_entry)
        || path.starts_with("/wp-admin")
        || path.starts_with("/wp-content/")
        || path.starts_with("/wp-includes/");
    if other_entry_point && !reaches_index(path) {
        return Ok(None);
    }
    // Array query arguments (`p[]=1`) become nested PHP arrays; code that
    // cannot handle an array value fails explicitly (Unsupported).
    let mut get = match wprs_php::functions::parse_str(query.as_bytes()) {
        Some(get) => get,
        None => {
            if trackback_entry {
                return Ok(None);
            }
            let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
            if let Some(wprs_php::Value::String(route)) =
                get.get(&wprs_php::Key::from_bytes(b"rest_route".to_vec()))
                && !route.is_empty()
                && route != b"0"
                && (path == "/" || path == "/index.php")
            {
                wprs_theme::classic::load_theme(ctx).map_err(|error| error.to_string())?;
                wprs_feeds::robots::init(ctx).map_err(|error| error.to_string())?;
                wprs_theme::classic::init(ctx).map_err(|error| error.to_string())?;
                let route = wprs_php::Value::String(route.clone());
                if let Some(resp) = try_serve_plugin_rest(ctx, &route, &get)? {
                    return Ok(Some(resp));
                }
                return wprs_rest::serve(ctx, &route, &get)
                    .map(Some)
                    .map_err(|error| error.to_string());
            }
            get
        }
    };
    // Block unauthenticated `/?author=N` user enumeration probes when enabled by WPRS Security.
    if ctx
        .plugin_extensions
        .security_policy
        .as_ref()
        .is_some_and(|p| p.block_author_enum)
        && get
            .get(&wprs_php::Key::from_bytes(b"author".to_vec()))
            .is_some_and(|v| match v {
                wprs_php::Value::String(b) => !b.is_empty(),
                wprs_php::Value::Int(n) => *n > 0,
                _ => false,
            })
        && !ctx.has_valid_logged_in_cookie()
    {
        let ip = ctx.request_ip.as_deref().unwrap_or("unknown");
        if let Some(ref gate) = ctx.plugin_extensions.security_gate {
            gate.record_block(ip, "", "author-enum", "blocked /?author= probe (404)");
        }
        return Ok(Some(wprs_feeds::Response {
            status: 404,
            headers: vec![
                ("Content-Type".into(), "text/html; charset=UTF-8".into()),
                (
                    "Cache-Control".into(),
                    "no-cache, must-revalidate, max-age=0, no-store, private".into(),
                ),
            ],
            body: b"<!doctype html><html><head><title>404 Not Found</title></head><body><h1>404 Not Found</h1></body></html>".to_vec(),
        }));
    }

    // Fast path for REST API requests (`/wp-json/...` AND plain-permalink
    // `/?rest_route=...`): bypasses `Rewrite::load()`, `wp_rewrite_rules()`
    // (decoding/cloning 100+ regex rules), `PUBLIC_QUERY_VARS` assembly, and
    // theme/robots init when no rewrite/parse_request hooks or classic themes
    // are active.
    if !trackback_entry
        && !is_form_urlencoded_post(ctx)
        && !(get.get_bytes(b"preview_id").is_some() && get.get_bytes(b"preview_nonce").is_some())
        && can_use_rest_fast_path(ctx)
    {
        if (path == "/" || path == "/index.php")
            && let Some(wprs_php::Value::String(raw_route)) = get.get_bytes(b"rest_route")
            && !raw_route.is_empty()
            && raw_route != b"0"
            && let Some(info) = resolve_rest_fast_info(ctx)?
            && !info.is_classic_theme
        {
            let route = wprs_php::Value::String(raw_route.clone());
            if let Some(resp) = try_serve_plugin_rest(ctx, &route, &get)? {
                return Ok(Some(resp));
            }
            return wprs_rest::serve(ctx, &route, &get)
                .map(Some)
                .map_err(|error| error.to_string());
        }
        if (path == "/wp-json" || path.starts_with("/wp-json/"))
            && !path.as_bytes().contains(&b'%')
            && get.get_bytes(b"rest_route").is_none()
            && let Some(info) = resolve_rest_fast_info(ctx)?
            && info.wp_json_enabled
            && info.home_path_empty
            && !info.is_classic_theme
        {
            let suffix = if path == "/wp-json" {
                "/"
            } else {
                &path["/wp-json".len()..]
            };
            let route = wprs_php::Value::String(suffix.as_bytes().to_vec());
            if let Some(resp) = try_serve_plugin_rest(ctx, &route, &get)? {
                return Ok(Some(resp));
            }
            return wprs_rest::serve(ctx, &route, &get)
                .map(Some)
                .map_err(|error| error.to_string());
        }
    }

    // wp-settings.php: the active classic theme's functions.php and
    // after_setup_theme run before init.
    wprs_theme::classic::load_theme(ctx).map_err(|error| error.to_string())?;
    wprs_feeds::robots::init(ctx).map_err(|error| error.to_string())?;
    wprs_theme::classic::init(ctx).map_err(|error| error.to_string())?;
    let mut post = if ctx.method == "POST" {
        let content_type = ctx
            .rest_body
            .1
            .as_ref()
            .and_then(|v| {
                v.split(|b| *b == b';')
                    .next()
                    .map(|v| v.trim_ascii().to_ascii_lowercase())
            })
            .unwrap_or_default();
        if content_type == b"application/x-www-form-urlencoded" {
            wprs_php::functions::parse_str(&ctx.rest_body.0).unwrap_or_default()
        } else {
            wprs_php::PhpArray::new()
        }
    } else {
        wprs_php::PhpArray::new()
    };
    let s_nonempty = get
        .get(&wprs_php::Key::from_bytes(b"s".to_vec()))
        .is_some_and(|v| !matches!(v, wprs_php::Value::String(s) if s.is_empty() || s == b"0"));
    let mut wp = wprs_query::wp::Wp::default();
    let mut main = wprs_query::wp_query::WpQuery::new_main(s_nonempty);
    if trackback_entry {
        // $extra_query_vars = array( 'tb' => '1' ) takes precedence over both
        // $_GET and $_POST.
        get.insert(
            wprs_php::Key::from_bytes(b"tb".to_vec()),
            wprs_php::Value::String(b"1".to_vec()),
        );
        post.insert(
            wprs_php::Key::from_bytes(b"tb".to_vec()),
            wprs_php::Value::String(b"1".to_vec()),
        );
    }
    wp.parse_request(
        ctx,
        &wprs_query::wp::Request {
            get: &get,
            post: &post,
            path,
            // PHP_SELF is the requested path: the reference serves /INDEX.PHP
            // from index.php on a case-insensitive file system.
            script: if trackback_entry {
                "wp-trackback.php"
            } else if path.eq_ignore_ascii_case("/index.php") {
                path.trim_start_matches('/')
            } else {
                "index.php"
            },
        },
    )
    .map_err(|e| e.to_string())?;
    if get
        .get(&wprs_php::Key::from_bytes(b"preview_id".to_vec()))
        .is_some()
        && get
            .get(&wprs_php::Key::from_bytes(b"preview_nonce".to_vec()))
            .is_some()
        && wp
            .query_vars
            .get(&wprs_php::Key::from_bytes(b"rest_route".to_vec()))
            .is_some_and(|route| route.to_bool())
    {
        return Err("preview nonces on REST requests".into());
    }
    // rest_api_loaded runs on the parse_request action.
    if let Some(route) = wp
        .query_vars
        .get(&wprs_php::Key::from_bytes(b"rest_route".to_vec()))
        .filter(|route| route.to_bool())
        .cloned()
    {
        if let Some(resp) = try_serve_plugin_rest(ctx, &route, &get)? {
            return Ok(Some(resp));
        }
        return wprs_rest::serve(ctx, &route, &get)
            .map(Some)
            .map_err(|error| error.to_string());
    }
    if ctx.method != "GET" && ctx.method != "POST" {
        return Ok(None);
    }
    let has_wp_cookie = ctx
        .cookies
        .iter()
        .any(|(n, _)| n.starts_with(b"wordpress_"));
    let logged = if !has_wp_cookie
        && !ctx.hooks.observes_filter("auth_cookie_malformed")
        && !ctx.hooks.observes_filter("determine_current_user")
    {
        ctx.current_user = 0;
        None
    } else {
        let siteurl = option_text(ctx, "siteurl");
        let names = wprs_auth::cookie::CookieNames::new(&siteurl);
        let find_cookie = |cookies: &[(Vec<u8>, Vec<u8>)], name: &str| {
            cookies
                .iter()
                .find(|(n, _)| n == name.as_bytes())
                .map(|(_, v)| v.clone())
        };
        let is_https = ctx.is_ssl() || siteurl.starts_with(b"https://");
        let (mut auth, mut auth_scheme) = if is_https {
            if let Some(sec) = find_cookie(&ctx.cookies, &names.secure_auth) {
                (Some(sec), "secure_auth")
            } else {
                (find_cookie(&ctx.cookies, &names.auth), "auth")
            }
        } else {
            (find_cookie(&ctx.cookies, &names.auth), "auth")
        };
        let mut logged = find_cookie(&ctx.cookies, &names.logged_in);
        if ctx.is_multisite && (auth.is_none() || logged.is_none()) {
            let net_url = crate::admin::multisite_ops::network_site_url(ctx, "");
            let net_names =
                wprs_auth::cookie::CookieNames::new(net_url.trim_end_matches('/').as_bytes());
            if auth.is_none() {
                if is_https && let Some(sec) = find_cookie(&ctx.cookies, &net_names.secure_auth) {
                    auth = Some(sec);
                    auth_scheme = "secure_auth";
                }
                if auth.is_none() {
                    auth = find_cookie(&ctx.cookies, &net_names.auth);
                    auth_scheme = "auth";
                }
            }
            if logged.is_none() {
                logged = find_cookie(&ctx.cookies, &net_names.logged_in);
            }
        }
        ctx.current_user = wprs_auth::cookie::determine_current_user_grace_scheme(
            ctx,
            auth.as_deref(),
            auth_scheme,
            logged.as_deref(),
            false,
            false,
        )
        .map_err(|e| e.to_string())?
        .0;
        logged
    };
    // _show_post_preview() on init: a preview_id/preview_nonce pair must
    // verify for the current session, or the request dies.
    if let Some(response) = show_post_preview(ctx, &get, logged.as_deref())? {
        return Ok(Some(response));
    }
    // _wp_customize_include() + WP_Customize_Manager::setup_theme() +
    // customize_preview_init(): front-end Customizer preview frames.
    if let Some(response) = setup_customize_preview(ctx, &get)? {
        return Ok(Some(response));
    }
    // Compiled-in plugin front-end routes (e.g. storefront, cart, checkout, webhooks).
    if let Some(response) = try_serve_plugin_frontend(ctx, path, query, &get, &post) {
        return Ok(Some(response));
    }
    let post_trackback = ctx.method == "POST"
        && (trackback_entry
            || wp
                .query_vars
                .get(&wprs_php::Key::from_bytes(b"tb".to_vec()))
                .is_some_and(|v| !matches!(v, wprs_php::Value::String(s) if s.is_empty())));
    if ctx.method != "GET" && !post_trackback {
        return Ok(None);
    }
    let req_method = ctx.method.clone();
    let mut is_random_redirect = false;
    match wp
        .handle_random(ctx, &mut main, &req_method, &get)
        .map_err(|e| e.to_string())?
    {
        wprs_query::wp::RandomOutcome::NotRandom => {
            wp.query_posts(ctx, &mut main).map_err(|e| e.to_string())?;
        }
        wprs_query::wp::RandomOutcome::RedirectSearch(location) => {
            let charset = String::from_utf8_lossy(&option_text(ctx, "blog_charset")).into_owned();
            let headers = vec![(
                "Content-Type".to_string(),
                format!("text/html; charset={charset}"),
            )];
            return login::redirect(ctx, headers, location.into_bytes(), 301).map(Some);
        }
        wprs_query::wp::RandomOutcome::RedirectPost => {
            is_random_redirect = true;
        }
        wprs_query::wp::RandomOutcome::NotFound | wprs_query::wp::RandomOutcome::Handled => {}
    }
    wp.handle_404(ctx, &mut main).map_err(|e| e.to_string())?;
    {
        // WP::send_headers: status_header( (int) $query_vars['error'] ).
        let error = wp
            .query_vars
            .get(&wprs_php::Key::from_bytes(b"error".to_vec()))
            .map_or(0, wprs_php::Value::to_int);
        if error != 0 && error != 404 {
            return Err(format!(
                "Theme rendering is not implemented: error={error} status headers"
            ));
        }
        let state = wprs_theme::ThemeContext::theme_state(ctx);
        state.sent_404 = wp.status == 404 || error == 404;
    }
    // WP::send_headers' conditional GET for feeds: it runs after the query and
    // handle_404, so the response carries the 404 nocache headers and the
    // singular X-Pingback / password nocache headers.
    let (if_none_match, if_modified_since) = wprs_feeds::FeedContext::conditional_headers(ctx);
    if (if_none_match.is_some() || if_modified_since.is_some())
        && let Some(mut response) = wprs_feeds::rss2::conditional_get(
            ctx,
            &wp.query_vars,
            if_none_match.as_deref(),
            if_modified_since.as_deref(),
        )
        .map_err(|e| e.to_string())?
    {
        let nocache = [
            ("Expires", "Wed, 11 Jan 1984 05:00:00 GMT"),
            (
                "Cache-Control",
                "no-cache, must-revalidate, max-age=0, no-store, private",
            ),
        ];
        if wprs_theme::ThemeContext::theme_state(ctx).sent_404 {
            response
                .headers
                .extend(nocache.map(|(n, v)| (n.to_string(), v.to_string())));
        } else if main.flags.is_singular
            && let Some(post) = main.posts.first()
        {
            if let Some(header) =
                wprs_theme::comment_feed::pingback_header(ctx, post).map_err(|e| e.to_string())?
            {
                response.headers.push(header);
            }
            if !wprs_feeds::content::field(post, "post_password").is_empty() {
                response.headers.retain(|(name, _)| name != "Last-Modified");
                response
                    .headers
                    .extend(nocache.map(|(n, v)| (n.to_string(), v.to_string())));
            }
        }
        // is_user_logged_in(): wp_get_nocache_headers() on every response.
        if ctx.current_user != 0 {
            add_nocache_headers(&mut response);
        }
        return Ok(Some(response));
    }
    if trackback_entry {
        return crate::trackback::serve(ctx, &main, true).map(Some);
    }
    if main.flags.is_home
        && query.is_empty()
        && let Some(response) =
            wprs_feeds::canonical::plain_front_page(ctx, path).map_err(|error| error.to_string())?
    {
        return Ok(Some(response));
    }
    // WP 7.2 `wp_random_content_redirect()` (`@since 7.2.0`): skips `redirect_canonical`
    // and redirects with 302, nocache headers, and `X-Robots-Tag: noindex, follow`.
    if is_random_redirect && let Some(post) = main.posts.first().cloned() {
        let location =
            wprs_feeds::permalinks::get_permalink(ctx, &post).map_err(|error| error.to_string())?;
        let charset = String::from_utf8_lossy(&option_text(ctx, "blog_charset")).into_owned();
        let headers = vec![
            (
                "Content-Type".to_string(),
                format!("text/html; charset={charset}"),
            ),
            (
                "Expires".to_string(),
                "Wed, 11 Jan 1984 05:00:00 GMT".to_string(),
            ),
            (
                "Cache-Control".to_string(),
                "no-cache, must-revalidate, max-age=0, no-store, private".to_string(),
            ),
            ("X-Robots-Tag".to_string(), "noindex, follow".to_string()),
        ];
        return login::redirect(ctx, headers, location, 302).map(Some);
    }
    // template_redirect: redirect_canonical, then WP_Sitemaps::render_sitemaps
    // (both priority 10), then wp_redirect_admin_locations (priority 1000),
    // before the template loader's robots, feed and theme output.
    if let Some(response) =
        wprs_theme::template_redirect(ctx, &mut main).map_err(|error| error.to_string())?
    {
        return Ok(Some(response));
    }
    match wprs_feeds::sitemaps::render_sitemaps(ctx, &main.vars.clone())
        .map_err(|error| error.to_string())?
    {
        Some(wprs_feeds::sitemaps::Outcome::Render(response)) => return Ok(Some(response)),
        Some(wprs_feeds::sitemaps::Outcome::NotFound) => {
            // WP_Sitemaps::send_404: set_404, status_header( 404 ), nocache_headers.
            main.set_404(ctx);
            wprs_theme::ThemeContext::theme_state(ctx).sent_404 = true;
        }
        None => {}
    }
    if let Some(response) = wp_redirect_admin_locations(ctx, &main)? {
        return Ok(Some(response));
    }
    if main.flags.is_robots {
        return wprs_feeds::robots::serve(ctx)
            .map(Some)
            .map_err(|error| error.to_string());
    }
    if main.flags.is_favicon {
        return do_favicon(ctx, &main).map(Some);
    }
    if main.flags.is_trackback && !main.flags.is_feed {
        return crate::trackback::serve(ctx, &main, false).map(Some);
    }
    if ctx.method != "GET" {
        return Ok(None);
    }
    if !main.flags.is_feed {
        if let Some(resp) = crate::dropin::try_serve_dropin_theme(ctx, &main)? {
            return Ok(Some(resp));
        }
        let mut resp = wprs_theme::serve(ctx, &main).map_err(|error| error.to_string())?;
        if resp.status == 200
            && resp.headers.iter().any(|(k, v)| {
                k.eq_ignore_ascii_case("content-type")
                    && v.to_ascii_lowercase().contains("text/html")
            })
        {
            crate::dropin::inject_head_footer_html(ctx, &mut resp.body);
        }
        if main.flags.is_search && resp.status == 200 {
            let search_q = match main.vars.get(&wprs_php::Key::from_bytes(b"s".to_vec())) {
                Some(wprs_php::Value::String(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
                _ => String::new(),
            };
            if !search_q.trim().is_empty() {
                let extra = wprs_hooks::apply_filters(
                    ctx,
                    "wprs_search_results_html",
                    wprs_php::Value::String(Vec::new()),
                    &[wprs_php::Value::String(search_q.into_bytes())],
                );
                if let wprs_php::Value::String(extra_bytes) = extra
                    && !extra_bytes.is_empty()
                {
                    let extra_str = String::from_utf8_lossy(&extra_bytes);
                    let html = String::from_utf8_lossy(&resp.body);
                    let patched = if let Some(pos) = html.rfind("</main>") {
                        format!("{}{}{}", &html[..pos], extra_str, &html[pos..])
                    } else if let Some(pos) = html.rfind("</body>") {
                        format!("{}{}{}", &html[..pos], extra_str, &html[pos..])
                    } else {
                        format!("{html}{extra_str}")
                    };
                    resp.body = patched.into_bytes();
                }
            }
        }
        return Ok(Some(resp));
    }
    // do_feed_rdf() and do_feed_rss() load the posts templates for comment
    // feeds too.
    let posts_template = matches!(
        main.vars
            .get(&wprs_php::Key::from_bytes(b"feed".to_vec())),
        Some(wprs_php::Value::String(feed)) if feed == b"rdf" || feed == b"rss"
    );
    if main.flags.is_comment_feed && !posts_template {
        let mut response =
            wprs_theme::comment_feed::serve(ctx, &wp, &main).map_err(|e| e.to_string())?;
        if ctx.current_user != 0 {
            add_nocache_headers(&mut response);
        }
        return Ok(Some(response));
    }
    if main.flags.is_404
        || main.flags.is_search
        || main.flags.is_home
        || main.flags.is_singular
        || main.flags.is_archive
        || main.flags.is_post_type_archive
        || main.flags.is_tax
    {
        let title = wprs_theme::page::feed_document_title(ctx, &main).map_err(|e| e.to_string())?;
        wprs_feeds::FeedContext::feed_state(ctx).document_title = Some(title);
    }
    // The feed template reads the global $wp_query, which is the feed's query.
    ctx.theme.main = Some(main.clone());
    let links = wprs_theme::page::link_headers(ctx, &main).map_err(|e| e.to_string())?;
    wprs_feeds::FeedContext::feed_state(ctx).link_headers = Some(links);
    let mut response = wprs_feeds::rss2::serve(ctx, &wp, &main).map_err(|e| e.to_string())?;
    if ctx.current_user != 0 {
        add_nocache_headers(&mut response);
    }
    if wprs_theme::customize_preview::is_active(ctx) {
        add_nocache_headers(&mut response);
        response
            .headers
            .push(("X-Robots-Tag".into(), "noindex, nofollow, noarchive".into()));
    }
    Ok(Some(response))
}

/// wp_get_nocache_headers() for a logged-in viewer. WP::send_headers sets the
/// feed's Last-Modified and ETag after it, so those stay; a response that
/// already carries the headers (password post, 404) is left as it is.
fn add_nocache_headers(response: &mut wprs_feeds::Response) {
    if response
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("Cache-Control"))
    {
        return;
    }
    response
        .headers
        .push(("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()));
    response.headers.push((
        "Cache-Control".into(),
        "no-cache, must-revalidate, max-age=0, no-store, private".into(),
    ));
}

/// Resolve the effective HTTP method for plugin REST routes.
/// Matches WordPress REST API behavior: `_method` and `X-HTTP-Method-Override`
/// are only honored on `POST` requests so `GET` cannot masquerade as a write.
fn resolve_plugin_rest_method(ctx: &Ctx, get: &wprs_php::PhpArray) -> String {
    if ctx.method.eq_ignore_ascii_case("POST") {
        match get.get(&wprs_php::Key::from_bytes(b"_method".to_vec())) {
            Some(wprs_php::Value::String(m)) if !m.is_empty() => {
                String::from_utf8_lossy(m).to_ascii_uppercase()
            }
            _ => ctx
                .method_override
                .as_deref()
                .filter(|m| !m.is_empty())
                .map(|m| String::from_utf8_lossy(m).to_ascii_uppercase())
                .unwrap_or_else(|| ctx.method.clone()),
        }
    } else {
        ctx.method.clone()
    }
}

fn origin_of_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some(format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        authority.to_ascii_lowercase()
    ))
}

fn resolve_allowed_cors_origin(ctx: &mut Ctx, raw_origin: &str) -> Option<String> {
    let trimmed = raw_origin.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") || trimmed.contains(['\r', '\n'])
    {
        return None;
    }
    let siteurl = String::from_utf8_lossy(&option_text(ctx, "siteurl")).into_owned();
    let home = String::from_utf8_lossy(&option_text(ctx, "home")).into_owned();
    let allowed =
        wprs_http_client::is_allowed_http_origin(ctx, None, Some(trimmed), &siteurl, &home);
    if !allowed.is_empty() && !allowed.contains(['\r', '\n']) {
        return Some(allowed);
    }
    // Also allow exact same-origin matches including non-default ports (e.g. local dev).
    if let Some(req_origin) = origin_of_url(trimmed)
        && (origin_of_url(&siteurl).as_deref() == Some(req_origin.as_str())
            || origin_of_url(&home).as_deref() == Some(req_origin.as_str()))
    {
        return Some(trimmed.to_owned());
    }
    None
}

/// Dispatch REST requests matching a compiled-in plugin's registered namespace
/// (e.g. `/wc/v3/...`, `/wc/store/v1/...`).
fn try_serve_plugin_rest(
    ctx: &mut Ctx,
    rest_route: &wprs_php::Value,
    get: &wprs_php::PhpArray,
) -> Result<Option<wprs_feeds::Response>, String> {
    if ctx.plugin_extensions.rest_routes.is_empty() {
        return Ok(None);
    }
    let wprs_php::Value::String(raw_route) = rest_route else {
        return Ok(None);
    };
    let mut normalized = String::from_utf8_lossy(raw_route).into_owned();
    while normalized.ends_with('/') || normalized.ends_with('\\') {
        normalized.pop();
    }
    if normalized.is_empty() {
        normalized.push('/');
    } else if !normalized.starts_with('/') {
        normalized.insert(0, '/');
    }
    let Some(reg) = ctx.plugin_extensions.find_rest_route(&normalized) else {
        return Ok(None);
    };

    let method = resolve_plugin_rest_method(ctx, get);

    // Resolve logged-in cookie user for REST calls that present a valid `wp_rest`
    // nonce (or for read-only store API calls where cookie identity is useful).
    // Skip `siteurl` lookup and MD5 cookie-name hashing when no WordPress
    // logged-in cookie is present (the common anonymous shopper case).
    if ctx
        .cookies
        .iter()
        .any(|(n, _)| n.starts_with(b"wordpress_logged_in_"))
    {
        let siteurl = option_text(ctx, "siteurl");
        let names = wprs_auth::cookie::CookieNames::new(&siteurl);
        let logged = ctx
            .cookies
            .iter()
            .find(|(n, _)| n == names.logged_in.as_bytes())
            .map(|(_, v)| v.clone());
        if let Some(ref logged_val) = logged {
            let user_id =
                wprs_auth::cookie::wp_validate_auth_cookie(ctx, logged_val, "logged_in", false)
                    .ok()
                    .flatten()
                    .unwrap_or(0);
            if user_id != 0 {
                let token = wprs_auth::cookie::session_token(Some(logged_val));
                let nonce_bytes = match get.get(&wprs_php::Key::from_bytes(b"_wpnonce".to_vec())) {
                    Some(wprs_php::Value::String(n)) => Some(n.clone()),
                    _ => ctx.wp_nonce.clone(),
                };
                let is_store_read = matches!(method.as_str(), "GET" | "HEAD" | "OPTIONS")
                    && normalized.starts_with("/wc/store/");
                let nonce_ok = nonce_bytes.as_deref().is_some_and(|n| {
                    wprs_auth::cookie::wp_verify_nonce(
                        ctx,
                        n,
                        &wprs_php::Value::String(b"wp_rest".to_vec()),
                        user_id,
                        &token,
                    )
                    .ok()
                    .flatten()
                    .is_some()
                });
                let store_nonce_val = if !nonce_ok && normalized.starts_with("/wc/store/") {
                    ctx.request_headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("nonce"))
                        .map(|(_, v)| v.clone())
                } else {
                    None
                };
                let store_nonce_ok = store_nonce_val.as_deref().is_some_and(|v| {
                    wprs_auth::cookie::wp_verify_nonce(
                        ctx,
                        v,
                        &wprs_php::Value::String(b"wc_store_api".to_vec()),
                        user_id,
                        &token,
                    )
                    .ok()
                    .flatten()
                    .is_some()
                });
                // Match WordPress REST cookie-auth CSRF protection: require a valid
                // `wp_rest` (or `wc_store_api`) nonce on all plugin REST routes,
                // permitting un-nonced read identity only on public `/wc/store/` reads.
                if nonce_ok || store_nonce_ok || is_store_read {
                    ctx.current_user = user_id;
                }
            }
        }
    }

    let req = wprs_sdk::PluginRestRequest {
        method,
        route: normalized,
        query: get.clone(),
        body: ctx.rest_body.0.clone(),
        content_type: ctx
            .rest_body
            .1
            .as_deref()
            .map(|b| String::from_utf8_lossy(b).into_owned()),
        headers: ctx
            .request_headers
            .iter()
            .map(|(k, v)| (k.clone(), String::from_utf8_lossy(v).into_owned()))
            .collect(),
        cookies: ctx
            .cookies
            .iter()
            .map(|(k, v)| {
                (
                    String::from_utf8_lossy(k).into_owned(),
                    String::from_utf8_lossy(v).into_owned(),
                )
            })
            .collect(),
    };
    let Some(mut resp) = (reg.handler)(ctx, &req) else {
        return Ok(None);
    };
    if !resp
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("X-Content-Type-Options"))
    {
        resp.headers
            .push(("X-Content-Type-Options".into(), "nosniff".into()));
    }
    if let Some(origin_bytes) = ctx.http_origin.as_deref().filter(|o| !o.is_empty()) {
        let raw_origin = String::from_utf8_lossy(origin_bytes).into_owned();
        if !resp.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("Vary") && v.to_ascii_lowercase().contains("origin")
        }) {
            resp.headers.push(("Vary".into(), "Origin".into()));
        }
        if let Some(allowed_origin) = resolve_allowed_cors_origin(ctx, &raw_origin) {
            resp.headers
                .push(("Access-Control-Allow-Origin".into(), allowed_origin));
            const DEFAULT_METHODS: &[&str] = &["OPTIONS", "GET", "POST", "PUT", "PATCH", "DELETE"];
            let mut methods_arr = wprs_php::PhpArray::new();
            for (i, m) in DEFAULT_METHODS.iter().enumerate() {
                methods_arr.insert(
                    wprs_php::Key::Int(i as i64),
                    wprs_php::Value::String(m.as_bytes().to_vec()),
                );
            }
            let filtered = wprs_hooks::apply_filters(
                ctx,
                "rest_allowed_cors_methods",
                wprs_php::Value::Array(methods_arr),
                &[],
            );
            let allow_methods = match filtered {
                wprs_php::Value::Array(arr) => arr
                    .iter()
                    .filter_map(|(_, v)| match v {
                        wprs_php::Value::String(s) if !s.is_empty() => {
                            Some(String::from_utf8_lossy(s).into_owned())
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                wprs_php::Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
                _ => DEFAULT_METHODS.join(", "),
            };
            if !allow_methods.is_empty() {
                resp.headers
                    .push(("Access-Control-Allow-Methods".into(), allow_methods));
            }
            resp.headers
                .push(("Access-Control-Allow-Credentials".into(), "true".into()));
            resp.headers.push((
                "Access-Control-Allow-Headers".into(),
                "Authorization, Content-Type, X-WP-Nonce, Nonce, Cart-Token".into(),
            ));
        }
    }
    Ok(Some(wprs_feeds::Response {
        status: resp.status,
        headers: resp.headers,
        body: resp.body,
    }))
}

/// Dispatch front-end requests matching a compiled-in plugin's registered routes.
fn try_serve_plugin_frontend(
    ctx: &mut Ctx,
    path: &str,
    raw_query: &str,
    get: &wprs_php::PhpArray,
    post: &wprs_php::PhpArray,
) -> Option<wprs_feeds::Response> {
    if ctx.plugin_extensions.frontend_routes.is_empty() {
        return None;
    }
    if !ctx
        .plugin_extensions
        .frontend_routes
        .iter()
        .any(|reg| reg.matches.is_none_or(|m| m(path, raw_query)))
    {
        return None;
    }
    let routes = ctx.plugin_extensions.frontend_routes.clone();
    let req = wprs_sdk::PluginFrontendRequest {
        method: ctx.method.clone(),
        path: path.to_owned(),
        raw_query: raw_query.to_owned(),
        query: get.clone(),
        post: post.clone(),
        body: ctx.rest_body.0.clone(),
        content_type: ctx
            .rest_body
            .1
            .as_deref()
            .map(|b| String::from_utf8_lossy(b).into_owned()),
        headers: ctx
            .request_headers
            .iter()
            .map(|(k, v)| (k.clone(), String::from_utf8_lossy(v).into_owned()))
            .collect(),
        cookies: ctx
            .cookies
            .iter()
            .map(|(k, v)| {
                (
                    String::from_utf8_lossy(k).into_owned(),
                    String::from_utf8_lossy(v).into_owned(),
                )
            })
            .collect(),
    };
    for reg in routes {
        if reg.matches.is_some_and(|m| !m(path, raw_query)) {
            continue;
        }
        if let Some(resp) = (reg.handler)(ctx, &req) {
            return Some(wprs_feeds::Response {
                status: resp.status,
                headers: resp.headers,
                body: resp.body,
            });
        }
    }
    None
}

fn is_form_urlencoded_post(ctx: &Ctx) -> bool {
    if ctx.method != "POST" {
        return false;
    }
    ctx.rest_body
        .1
        .as_deref()
        .and_then(|v| v.split(|b| *b == b';').next())
        .is_some_and(|v| {
            v.trim_ascii()
                .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
        })
}

fn can_use_rest_fast_path(ctx: &Ctx) -> bool {
    !ctx.installing
        && !ctx.local_option_writes
        && !ctx.connection.is_dirty_session()
        && !ctx.hooks.observes_filter("do_parse_request")
        && !ctx.hooks.observes_filter("query_vars")
        && !ctx.hooks.observes_filter("request")
        && !ctx.hooks.observes_filter("parse_request")
        && !ctx.hooks.observes_filter("rest_url_prefix")
        && !ctx.hooks.observes_filter("rewrite_rules_array")
        && !ctx.hooks.observes_filter("pre_option")
        && !ctx.hooks.observes_filter("pre_option_rewrite_rules")
        && !ctx.hooks.observes_filter("option_rewrite_rules")
        && !ctx.hooks.observes_filter("pre_option_permalink_structure")
        && !ctx.hooks.observes_filter("pre_option_home")
        && !ctx.hooks.observes_filter("stylesheet")
        && !ctx.hooks.observes_filter("template")
}

fn resolve_rest_fast_info(
    ctx: &mut Ctx,
) -> Result<Option<crate::fast_cache::RestFastRouteInfo>, String> {
    if let Some(cached) = ctx.runtime_cache.get_rest_fast_info(ctx.blog_id) {
        return Ok(Some(cached));
    }
    let epoch = ctx.runtime_cache.options_gen();
    let home = match wprs_options::get(ctx, "home", None).map_err(|e| e.to_string())? {
        wprs_php::Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
        _ => String::new(),
    };
    let home_path_empty = {
        let rest = home.split_once("://").map_or(home.as_str(), |(_, r)| r);
        let path = rest.find(['/', '?', '#']).map_or("", |i| &rest[i..]);
        path.split(['?', '#'])
            .next()
            .unwrap_or("")
            .trim_matches('/')
            .is_empty()
    };
    let is_classic_theme = wprs_theme::classic::active(ctx)
        .map_err(|e| e.to_string())?
        .is_some();
    let rules_val = wprs_options::get(ctx, "rewrite_rules", None).map_err(|e| e.to_string())?;
    let wp_json_enabled = match &rules_val {
        wprs_php::Value::Array(arr) if !arr.is_empty() => arr.iter().any(|(k, _)| match k {
            wprs_php::Key::String(rule) => {
                rule.as_slice() == b"^wp-json/(.*)?" || rule.as_slice() == b"^wp-json/?$"
            }
            _ => false,
        }),
        _ => {
            // If permalink_structure is non-empty but rewrite_rules has not yet
            // been persisted, let `wp.parse_request` generate & store it once.
            let perm =
                wprs_options::get(ctx, "permalink_structure", None).map_err(|e| e.to_string())?;
            if matches!(perm, wprs_php::Value::String(ref s) if !s.is_empty()) {
                return Ok(None);
            }
            false
        }
    };
    let info = crate::fast_cache::RestFastRouteInfo {
        wp_json_enabled,
        home_path_empty,
        is_classic_theme,
    };
    if !ctx.connection.is_dirty_session() {
        ctx.runtime_cache
            .set_rest_fast_info(ctx.blog_id, epoch, info);
    }
    Ok(Some(info))
}

#[cfg(test)]
mod security_tests {
    use super::{resolve_plugin_rest_method, try_serve_plugin_rest};
    use crate::Ctx;
    use std::sync::Arc;
    use wprs_php::{Key, PhpArray, Value};

    fn test_ctx_with_siteurl(method: &str, siteurl: &str) -> Ctx {
        use wprs_sdk::PluginHost as _;

        let cfg: wprs_db::DatabaseConfig =
            toml::from_str("driver = \"sqlite\"\npath = \":memory:\"\n").unwrap();
        let db = Arc::new(wprs_db::Database::open_empty(&cfg).unwrap().unwrap());
        let conn = db.connection().unwrap();
        let mut ctx = Ctx::new(method, db, conn);
        ctx.host_db_execute(
            "CREATE TABLE wp_options (option_id INTEGER PRIMARY KEY, option_name TEXT UNIQUE, option_value TEXT, autoload TEXT)",
        )
        .unwrap();
        let escaped = ctx.host_esc_sql(siteurl);
        ctx.host_db_execute(&format!(
            "INSERT INTO wp_options (option_name, option_value, autoload) VALUES ('siteurl', '{escaped}', 'yes'), ('home', '{escaped}', 'yes')"
        ))
        .unwrap();
        ctx
    }

    #[test]
    fn method_override_is_only_honored_on_post_requests() {
        let mut get_params = PhpArray::new();
        get_params.insert(
            Key::from_bytes(b"_method".to_vec()),
            Value::String(b"DELETE".to_vec()),
        );

        let mut get_ctx = test_ctx_with_siteurl("GET", "https://shop.example");
        get_ctx.method_override = Some(b"DELETE".to_vec());
        assert_eq!(resolve_plugin_rest_method(&get_ctx, &get_params), "GET");

        let mut post_ctx = test_ctx_with_siteurl("POST", "https://shop.example");
        assert_eq!(resolve_plugin_rest_method(&post_ctx, &get_params), "DELETE");

        let empty_params = PhpArray::new();
        post_ctx.method_override = Some(b"PUT".to_vec());
        assert_eq!(resolve_plugin_rest_method(&post_ctx, &empty_params), "PUT");
    }

    #[test]
    fn plugin_rest_cors_does_not_reflect_untrusted_origins() {
        let mut ctx = test_ctx_with_siteurl("GET", "https://shop.example");
        ctx.plugin_extensions
            .register_rest_route(wprs_sdk::RestRouteRegistration {
                namespace: "/test/v1".into(),
                handler: Arc::new(|_ctx, req: &wprs_sdk::PluginRestRequest| {
                    Some(wprs_sdk::PluginRestResponse::json(
                        200,
                        format!("{{\"method\":\"{}\"}}", req.method),
                    ))
                }),
            });

        // Untrusted cross-origin must NOT get ACAO or ACAC.
        ctx.http_origin = Some(b"https://evil.example".to_vec());
        let resp = try_serve_plugin_rest(
            &mut ctx,
            &Value::String(b"/test/v1/items".to_vec()),
            &PhpArray::new(),
        )
        .unwrap()
        .unwrap();
        assert!(
            !resp
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("Access-Control-Allow-Origin"))
        );
        assert!(
            !resp
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("Access-Control-Allow-Credentials"))
        );
        assert!(
            resp.headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("Vary") && v == "Origin")
        );

        // Origin: null must NOT be allowed.
        ctx.http_origin = Some(b"null".to_vec());
        let null_resp = try_serve_plugin_rest(
            &mut ctx,
            &Value::String(b"/test/v1/items".to_vec()),
            &PhpArray::new(),
        )
        .unwrap()
        .unwrap();
        assert!(
            !null_resp
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("Access-Control-Allow-Origin"))
        );

        // Same-origin is allowed with credentials + Vary: Origin.
        ctx.http_origin = Some(b"https://shop.example".to_vec());
        let ok_resp = try_serve_plugin_rest(
            &mut ctx,
            &Value::String(b"/test/v1/items".to_vec()),
            &PhpArray::new(),
        )
        .unwrap()
        .unwrap();
        assert!(ok_resp.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("Access-Control-Allow-Origin") && v == "https://shop.example"
        }));
        assert!(ok_resp.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("Access-Control-Allow-Credentials") && v == "true"
        }));
        assert!(
            ok_resp
                .headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("Vary") && v == "Origin")
        );
    }
}
