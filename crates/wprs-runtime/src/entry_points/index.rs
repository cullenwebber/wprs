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
             <script src=\"{site}/wp-includes/js/customize-base.min.js?ver=7.1.4\" id=\"customize-base-js\"></script>\n\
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
    let fallback = login::includes_url(ctx, "images/w-logo-gray-white-bg.png")?;
    let url =
        wprs_theme::page::site_icon_url_with(ctx, 32, &fallback, 0).map_err(|e| e.to_string())?;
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
        && !ctx
            .cookies
            .iter()
            .any(|(n, _)| n.starts_with(b"wordpress_logged_in_"))
        && get
            .get(&wprs_php::Key::from_bytes(b"author".to_vec()))
            .is_some_and(|v| match v {
                wprs_php::Value::String(b) => !b.is_empty(),
                wprs_php::Value::Int(n) => *n > 0,
                _ => false,
            })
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
        return wprs_rest::serve(ctx, &route, &get)
            .map(Some)
            .map_err(|error| error.to_string());
    }
    if ctx.method != "GET" && ctx.method != "POST" {
        return Ok(None);
    }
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
    let post_trackback = ctx.method == "POST"
        && (trackback_entry
            || wp
                .query_vars
                .get(&wprs_php::Key::from_bytes(b"tb".to_vec()))
                .is_some_and(|v| !matches!(v, wprs_php::Value::String(s) if s.is_empty())));
    if ctx.method != "GET" && !post_trackback {
        return Ok(None);
    }
    wp.query_posts(ctx, &mut main).map_err(|e| e.to_string())?;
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
        return wprs_theme::serve(ctx, &main)
            .map(Some)
            .map_err(|error| error.to_string());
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
