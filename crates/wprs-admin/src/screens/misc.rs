//! Small core wp-admin entry points: moderation.php's redirect,
//! press-this.php and the link manager screens without their plugins, and
//! revision.php's redirect for a request that names no revision.
use super::page::{self, esc_url, lossy, nonce};
use super::routes::Screen;
use super::{Result, require_unhooked, unsupported};
use crate::Ctx;
use wprs_feeds::Response;
use wprs_php::{Key, Value};

/// moderation.php: wp-load.php, then the redirect to the moderation queue.
pub(crate) fn moderation(ctx: &mut Ctx) -> Result<Response> {
    let charset = lossy(&page::option_bytes(ctx, "blog_charset")?);
    let location =
        crate::login::admin_url(ctx, "edit-comments.php?comment_status=moderated", "admin")?;
    crate::login::redirect(
        ctx,
        vec![(
            "Content-Type".into(),
            format!("text/html; charset={charset}"),
        )],
        location,
        302,
    )
}

/// tools.php pre-admin 301 redirects (wp-load.php only, no admin bootstrap):
/// `?wp-privacy-policy-guide`, `?page=export_personal_data`, and
/// `?page=remove_personal_data`.
pub(crate) fn tools_redirect(ctx: &mut Ctx, query: &str) -> Result<Option<Response>> {
    if query.is_empty() || ctx.method != "GET" {
        return Ok(None);
    }
    let params = super::options::Request::parse(ctx, query)?.get;
    let target = if params
        .get(&Key::from_bytes(b"wp-privacy-policy-guide".to_vec()))
        .is_some()
    {
        "options-privacy.php?tab=policyguide"
    } else if let Some(Value::String(page)) = params.get(&Key::from_bytes(b"page".to_vec())) {
        match page.as_slice() {
            b"export_personal_data" => "export-personal-data.php",
            b"remove_personal_data" => "erase-personal-data.php",
            _ => return Ok(None),
        }
    } else {
        return Ok(None);
    };
    let charset = lossy(&page::option_bytes(ctx, "blog_charset")?);
    let location = crate::login::admin_url(ctx, target, "admin")?;
    Ok(Some(crate::login::redirect(
        ctx,
        vec![(
            "Content-Type".into(),
            format!("text/html; charset={charset}"),
        )],
        location,
        301,
    )?))
}

/// The screens this module serves.
pub(crate) const SCREENS: &[Screen] = &[
    Screen::get("press-this.php", |ctx, _, query| press_this(ctx, query)),
    Screen::get("plugin-editor.php", |ctx, _, _| plugin_editor(ctx)),
];

/// press-this.php: wp_load_press_this() without the Press This plugin.
pub(crate) fn press_this(ctx: &mut Ctx, query: &str) -> Result<Response> {
    if !query.is_empty() {
        return unsupported("press-this.php with query arguments");
    }
    let admin = match super::screens::bootstrap(ctx, "press-this.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let mut admin = admin;
    if !admin.can(ctx, "edit_posts")? {
        return super::screens::die(
            ctx,
            &admin,
            "Sorry, you are not allowed to create posts as this user.",
            Some("You need a higher level of permission."),
            403,
        );
    }
    let message = if admin.can(ctx, "activate_plugins")? {
        let url = crate::login::admin_url(
            ctx,
            "update.php?action=install-plugin&plugin=press-this&from=press-this",
            "admin",
        )?;
        let url = format!(
            "{}&_wpnonce={}",
            lossy(&url),
            nonce(ctx, "install-plugin_press-this")?
        );
        let url = esc_url(ctx, url.as_bytes())?;
        format!(
            "The Press This plugin is required.<br /><a href=\"{url}\" class=\"install-now\" data-slug=\"press-this\" data-name=\"press-this\" aria-label=\"Install Now\">Install Now</a>"
        )
    } else {
        "Press This is not available. Please contact your site administrator.".into()
    };
    super::screens::die(ctx, &admin, &message, Some("Installation Required"), 200)
}

/// link-manager.php and link-add.php with the link manager off:
/// the menu denies them and wp_link_manager_disabled_message() answers.
pub(super) fn link_screen(ctx: &mut Ctx, pagenow: &'static str) -> Result<Response> {
    if wprs_options::get(ctx, "link_manager_enabled", None)
        .map_err(|e| e.to_string())?
        .to_bool()
    {
        return unsupported("the link manager");
    }
    let denied = match super::screens::bootstrap(ctx, pagenow, "")? {
        Ok(_) => return unsupported("the link manager screen"),
        Err(denied) => denied,
    };
    link_denied(ctx, denied)
}

pub(super) fn link_denied(ctx: &mut Ctx, mut response: Response) -> Result<Response> {
    let message = link_disabled_message(ctx)?;
    let body = lossy(&response.body).replace(
        "<div class=\"wp-die-message\">Sorry, you are not allowed to access this page.</div>",
        &format!("<div class=\"wp-die-message\">{message}</div>"),
    );
    response.body = body.into_bytes();
    response.status = 500;
    Ok(response)
}

/// The disabled Link Manager message, also used by link.php after bootstrap.
pub(super) fn link_disabled_message(ctx: &mut Ctx) -> Result<String> {
    // The core user_has_cap filters grant other capabilities; manage_links
    // comes from the roles alone.
    for hook in ["admin_page_access_denied", "map_meta_cap"] {
        require_unhooked(ctx, hook)?;
    }
    // current_user_can( 'manage_links' ) with link_manager_enabled forced on.
    let user = wprs_auth::capabilities::current_user(ctx).map_err(|e| e.to_string())?;
    let really = user
        .allcaps
        .get(&Key::from_bytes(b"manage_links".to_vec()))
        .is_some_and(Value::to_bool);
    let can = |ctx: &mut Ctx, cap: &str| -> Result<bool> {
        wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), &[])
            .map_err(|e| e.to_string())
    };
    Ok(if really && can(ctx, "install_plugins")? {
        let url = crate::login::admin_url(
            ctx,
            "update.php?action=install-plugin&plugin=link-manager",
            "admin",
        )?;
        let url = format!(
            "{}&_wpnonce={}",
            lossy(&url),
            nonce(ctx, "install-plugin_link-manager")?
        );
        let url = esc_url(ctx, url.as_bytes())?;
        format!(
            "If you are looking to use the link manager, please install the <a href=\"{url}\">Link Manager plugin</a>."
        )
    } else {
        "Sorry, you are not allowed to edit the links for this site.".into()
    })
}

/// get_http_origin() from wp-includes/http.php.
pub(crate) fn get_http_origin(ctx: &mut Ctx) -> Result<String> {
    let origin = ctx
        .http_origin
        .as_deref()
        .filter(|o| !o.is_empty())
        .map(lossy)
        .unwrap_or_default();
    let filtered =
        wprs_hooks::apply_filters(ctx, "http_origin", Value::String(origin.into_bytes()), &[]);
    Ok(lossy(&filtered.to_string_bytes()))
}

/// get_allowed_http_origins() from wp-includes/http.php: the admin and home
/// hosts with http and https schemes (without ports), deduplicated in order.
pub(crate) fn get_allowed_http_origins(ctx: &mut Ctx) -> Result<Vec<String>> {
    require_unhooked(ctx, "home_url")?;
    let admin = crate::login::admin_url(ctx, "", "admin")?;
    let home = page::option_bytes(ctx, "home")?;
    let host = |url: &[u8]| match wprs_formatting::url_parse::wp_parse_url(url, 1) {
        Value::String(h) => lossy(&h),
        _ => String::new(),
    };
    let admin_host = host(&admin);
    let home_host = host(&home);
    let mut origins = Vec::with_capacity(4);
    for candidate in [
        format!("http://{admin_host}"),
        format!("https://{admin_host}"),
        format!("http://{home_host}"),
        format!("https://{home_host}"),
    ] {
        if !origins.contains(&candidate) {
            origins.push(candidate);
        }
    }
    let mut arr = wprs_php::PhpArray::new();
    for (i, o) in origins.iter().enumerate() {
        arr.insert(
            wprs_php::Key::Int(i as i64),
            Value::String(o.as_bytes().to_vec()),
        );
    }
    let filtered = wprs_hooks::apply_filters(ctx, "allowed_http_origins", Value::Array(arr), &[]);
    Ok(match filtered {
        Value::Array(a) => a.iter().map(|(_, v)| lossy(&v.to_string_bytes())).collect(),
        _ => Vec::new(),
    })
}

/// is_allowed_http_origin() from wp-includes/http.php.
pub(crate) fn is_allowed_http_origin(ctx: &mut Ctx, origin: Option<&str>) -> Result<String> {
    let origin_arg = match origin {
        Some(value) => Value::String(value.as_bytes().to_vec()),
        None => Value::Null,
    };
    let mut resolved = match origin {
        Some(value) => value.to_string(),
        None => get_http_origin(ctx)?,
    };
    if !resolved.is_empty() {
        let allowed = get_allowed_http_origins(ctx)?;
        if !allowed.iter().any(|candidate| candidate == &resolved) {
            resolved.clear();
        }
    }
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "allowed_http_origin",
        Value::String(resolved.into_bytes()),
        &[origin_arg],
    );
    Ok(lossy(&filtered.to_string_bytes()))
}

enum OriginOutcome {
    Continue(Vec<(String, String)>),
    Exit(Response),
}

/// send_origin_headers() from wp-includes/http.php.
fn send_origin_headers(ctx: &mut Ctx) -> Result<OriginOutcome> {
    let origin = get_http_origin(ctx)?;
    let allowed = is_allowed_http_origin(ctx, Some(&origin))?;
    if !allowed.is_empty() {
        let mut headers = vec![
            ("Access-Control-Allow-Origin".into(), allowed),
            ("Access-Control-Allow-Credentials".into(), "true".into()),
        ];
        if ctx.method == "OPTIONS" {
            headers.push(("Content-Type".into(), "text/html; charset=UTF-8".into()));
            return Ok(OriginOutcome::Exit(Response {
                status: 200,
                headers,
                body: Vec::new(),
            }));
        }
        return Ok(OriginOutcome::Continue(headers));
    }
    if ctx.method == "OPTIONS" {
        return Ok(OriginOutcome::Exit(Response {
            status: 403,
            headers: vec![("Content-Type".into(), "text/html; charset=UTF-8".into())],
            body: Vec::new(),
        }));
    }
    Ok(OriginOutcome::Continue(Vec::new()))
}

/// wp-admin/admin-post.php for logged-in and logged-out requests:
/// send_origin_headers(), nocache_headers(), admin_init, sanitize_text_field()
/// on $_REQUEST['action'], and admin_post[_nopriv][_action] dispatch.
pub(crate) fn admin_post(ctx: &mut Ctx, query: &str) -> Result<Response> {
    if let Some(constant) = ctx.unported_login_constant {
        return Err(format!("admin-post.php with {constant}"));
    }
    if wprs_options::get(ctx, "db_upgraded", None)
        .map_err(|e| e.to_string())?
        .to_bool()
    {
        return unsupported("admin-post.php after a database upgrade");
    }
    let origin_headers = match send_origin_headers(ctx)? {
        OriginOutcome::Exit(response) => return Ok(response),
        OriginOutcome::Continue(headers) => headers,
    };
    for hook in [
        "nocache_headers",
        "admin_init",
        "wp_die_handler",
        "sanitize_text_field",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let get =
        crate::login::add_magic_quotes(wprs_php::functions::parse_str_arrays(query.as_bytes()));
    if get
        .get(&Key::from_bytes(b"legacy-widget-preview".to_vec()))
        .is_some()
        || get.get(&Key::from_bytes(b"page".to_vec())).is_some()
    {
        return unsupported("admin_init screen intercepts on admin-post.php");
    }
    // is_user_logged_in(): the auth cookie under WP_ADMIN.
    ctx.current_user = super::auth_cookie_user(ctx)?.unwrap_or(0);
    super::screens::admin_init_events(ctx)?;
    let post = if ctx.method == "POST" && !ctx.rest_body.0.is_empty() {
        let form = ctx.rest_body.1.as_ref().is_some_and(|v| {
            v.split(|b| *b == b';').next().is_some_and(|v| {
                v.trim_ascii()
                    .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
            })
        });
        if !form {
            return unsupported("non-form admin-post.php POST requests");
        }
        crate::login::add_magic_quotes(wprs_php::functions::parse_str_arrays(&ctx.rest_body.0))
    } else {
        wprs_php::PhpArray::new()
    };
    // $_REQUEST (request_order "GP"): POST overrides GET.
    let key = Key::from_bytes(b"action".to_vec());
    let raw_action = post.get(&key).or_else(|| get.get(&key)).cloned();
    // ! empty( $_REQUEST['action'] ) ? sanitize_text_field( $_REQUEST['action'] ) : ''
    let action = match raw_action {
        None => Vec::new(),
        Some(value) if !value.to_bool() => Vec::new(),
        Some(value) => match wprs_formatting::text::sanitize_text_field(ctx, value) {
            Ok(Value::String(s)) => s,
            Ok(_) => return unsupported("non-string sanitize_text_field result"),
            Err(error) => return Err(format!("sanitize_text_field: {error:?}")),
        },
    };
    let empty = action.is_empty() || action == b"0";
    let hook = match (ctx.current_user != 0, empty) {
        (false, true) => "admin_post_nopriv".to_string(),
        (false, false) => format!("admin_post_nopriv_{}", lossy(&action)),
        (true, true) => "admin_post".to_string(),
        (true, false) => format!("admin_post_{}", lossy(&action)),
    };
    require_unhooked(ctx, &hook)?;
    let charset = lossy(&page::option_bytes(ctx, "blog_charset")?);
    if empty {
        let mut headers = origin_headers;
        headers.push((
            "Content-Type".into(),
            format!("text/html; charset={charset}"),
        ));
        headers.push(("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()));
        headers.push((
            "Cache-Control".into(),
            "no-cache, must-revalidate, max-age=0, no-store, private".into(),
        ));
        return Ok(Response {
            status: 200,
            headers,
            body: Vec::new(),
        });
    }
    let mut response = super::screens::access_denied(ctx)?;
    let body = lossy(&response.body).replace(
        "<div class=\"wp-die-message\">Sorry, you are not allowed to access this page.</div>",
        "<div class=\"wp-die-message\"></div>",
    );
    response.body = body.into_bytes();
    response.status = 400;
    if !origin_headers.is_empty() {
        let mut headers = origin_headers;
        headers.extend(response.headers);
        response.headers = headers;
    }
    Ok(response)
}

/// upgrade.php with the database at the pinned version: "No Update
/// Required".
pub(crate) fn upgrade(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let get = wprs_php::functions::parse_str(query.as_bytes()).ok_or("unparseable query")?;
    if get
        .iter()
        .any(|(key, _)| !matches!(key, Key::String(k) if k == b"step"))
        || matches!(get.get(&Key::from_bytes(b"step".to_vec())), Some(Value::String(s)) if s == b"upgrade_db")
    {
        return unsupported("upgrade.php database upgrades");
    }
    let db_version = page::option(ctx, "db_version")?.to_int();
    if db_version != 64486 {
        return unsupported("upgrade.php with an older database");
    }
    for hook in [
        "nocache_headers",
        "style_loader_src",
        "style_loader_tag",
        "print_styles_array",
        "language_attributes",
    ] {
        require_unhooked(ctx, hook)?;
    }
    // delete_site_transient( 'update_core' ) under WP_INSTALLING clears the
    // object cache only.
    let home = lossy(&page::option_bytes(ctx, "home")?);
    if home
        .bytes()
        .any(|b| matches!(b, b'"' | b'<' | b'>' | b'&' | b'\''))
    {
        return unsupported("home URLs needing escapes");
    }
    let charset = lossy(&page::option_bytes(ctx, "blog_charset")?);
    let html_type = lossy(&page::option_bytes(ctx, "html_type")?);
    let body = super::dashboard::fill(ctx, include_str!("templates/upgrade.html"))?;
    Ok(Response {
        status: 200,
        headers: vec![
            (
                "Content-Type".into(),
                format!("{html_type}; charset={charset}"),
            ),
            ("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()),
            (
                "Cache-Control".into(),
                "no-cache, must-revalidate, max-age=0, no-store, private".into(),
            ),
        ],
        body: body.into_bytes(),
    })
}

/// plugin-editor.php with no plugins installed (docs/DEVIATIONS.md, "No PHP
/// plugins are installed"): the "no plugins" notice.
pub(crate) fn plugin_editor(ctx: &mut Ctx) -> Result<Response> {
    let mut admin = match super::screens::bootstrap(ctx, "plugin-editor.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if !admin.can(ctx, "edit_plugins")? {
        return super::screens::die(
            ctx,
            &admin,
            "Sorry, you are not allowed to edit plugins for this site.",
            None,
            500,
        );
    }
    let installed = ctx.installed_plugins();
    let active_list: Vec<String> = match super::page::option(ctx, "active_plugins")? {
        Value::Array(a) => a
            .iter()
            .filter_map(|(_, v)| match v {
                Value::String(b) if !b.is_empty() => Some(lossy(b)),
                _ => None,
            })
            .collect(),
        other if other.to_bool() => return unsupported("active plugins"),
        _ => Vec::new(),
    };
    let mut has_compiled_active = false;
    for file in &active_list {
        if installed.iter().any(|p| p.file == file.as_str()) {
            has_compiled_active = true;
        } else {
            return unsupported("active plugins");
        }
    }
    for hook in [
        "wp_admin_notice",
        "wp_admin_notice_args",
        "wp_admin_notice_markup",
    ] {
        require_unhooked(ctx, hook)?;
    }
    admin.title = "Edit Plugins".into();
    admin.parent_file = "plugins.php".into();
    let menu_html = super::menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    let notice = if has_compiled_active {
        "Installed plugins are compiled into the wprs binary and cannot be edited from the Plugin File Editor."
    } else {
        "No plugins are currently available."
    };
    body.extend(format!("\t<div class=\"wrap\">\n\t\t<h1>Edit Plugins</h1>\n\t\t<div id=\"message\" class=\"notice error\"><p>{notice}</p></div>\t</div>\n\t").into_bytes());
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}
