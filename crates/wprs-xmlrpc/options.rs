//! XML-RPC site options, status lists, post formats, and page templates:
//! `initialise_blog_option_info`, `wp_getOptions`, `_getOptions`, `wp_setOptions`,
//! `wp_getPostStatusList`, `wp_getPageStatusList`, `wp_getCommentStatusList`,
//! `wp_getPostFormats`, `wp_getPageTemplates`.

use super::ixr_server::{CallOutcome, IxrError, key, text};
use super::server::{WpXmlrpcServer, extract_credentials};
use wprs_auth::capabilities::current_user_can;
use wprs_formatting::deep::wp_unslash;
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value};
use wprs_runtime::{Ctx, login};

const WP_VERSION: &str = "7.2";

#[derive(Clone, Debug)]
pub enum OptionSource {
    Static(Value),
    Option(String),
}

#[derive(Clone, Debug)]
pub struct BlogOption {
    pub name: String,
    pub desc: String,
    pub readonly: bool,
    pub source: OptionSource,
}

fn static_opt(name: &str, desc: &str, readonly: bool, value: Value) -> BlogOption {
    BlogOption {
        name: name.to_owned(),
        desc: desc.to_owned(),
        readonly,
        source: OptionSource::Static(value),
    }
}

fn db_opt(name: &str, desc: &str, readonly: bool, opt_name: &str) -> BlogOption {
    BlogOption {
        name: name.to_owned(),
        desc: desc.to_owned(),
        readonly,
        source: OptionSource::Option(opt_name.to_owned()),
    }
}

/// `wp_xmlrpc_server::initialise_blog_option_info()`.
pub fn initialise_blog_option_info(ctx: &mut Ctx) -> Result<Vec<BlogOption>, String> {
    let login_url = login::wp_login_url(ctx)?;
    let admin_url = login::admin_url(ctx, "", "admin")?;
    let post_thumbnail = wprs_theme::theme_info::current_theme_supports(ctx, "post-thumbnails")
        .map_err(|e| format!("{e:?}"))?;

    let defaults = vec![
        // Read-only options.
        static_opt("software_name", "Software Name", true, text("WordPress")),
        static_opt(
            "software_version",
            "Software Version",
            true,
            text(WP_VERSION),
        ),
        db_opt("blog_url", "WordPress Address (URL)", true, "siteurl"),
        db_opt("home_url", "Site Address (URL)", true, "home"),
        static_opt(
            "login_url",
            "Login Address (URL)",
            true,
            Value::String(login_url),
        ),
        static_opt(
            "admin_url",
            "The URL to the admin area",
            true,
            Value::String(admin_url),
        ),
        db_opt(
            "image_default_link_type",
            "Image default link type",
            true,
            "image_default_link_type",
        ),
        db_opt(
            "image_default_size",
            "Image default size",
            true,
            "image_default_size",
        ),
        db_opt(
            "image_default_align",
            "Image default align",
            true,
            "image_default_align",
        ),
        db_opt("template", "Template", true, "template"),
        db_opt("stylesheet", "Stylesheet", true, "stylesheet"),
        static_opt(
            "post_thumbnail",
            "Post Thumbnail",
            true,
            Value::Bool(post_thumbnail),
        ),
        // Updatable options.
        db_opt("time_zone", "Time Zone", false, "gmt_offset"),
        db_opt("blog_title", "Site Title", false, "blogname"),
        db_opt("blog_tagline", "Site Tagline", false, "blogdescription"),
        db_opt("date_format", "Date Format", false, "date_format"),
        db_opt("time_format", "Time Format", false, "time_format"),
        db_opt(
            "users_can_register",
            "Allow new users to sign up",
            false,
            "users_can_register",
        ),
        db_opt(
            "thumbnail_size_w",
            "Thumbnail Width",
            false,
            "thumbnail_size_w",
        ),
        db_opt(
            "thumbnail_size_h",
            "Thumbnail Height",
            false,
            "thumbnail_size_h",
        ),
        db_opt(
            "thumbnail_crop",
            "Crop thumbnail to exact dimensions",
            false,
            "thumbnail_crop",
        ),
        db_opt(
            "medium_size_w",
            "Medium size image width",
            false,
            "medium_size_w",
        ),
        db_opt(
            "medium_size_h",
            "Medium size image height",
            false,
            "medium_size_h",
        ),
        db_opt(
            "medium_large_size_w",
            "Medium-Large size image width",
            false,
            "medium_large_size_w",
        ),
        db_opt(
            "medium_large_size_h",
            "Medium-Large size image height",
            false,
            "medium_large_size_h",
        ),
        db_opt(
            "large_size_w",
            "Large size image width",
            false,
            "large_size_w",
        ),
        db_opt(
            "large_size_h",
            "Large size image height",
            false,
            "large_size_h",
        ),
        db_opt(
            "default_comment_status",
            "Allow people to submit comments on new posts.",
            false,
            "default_comment_status",
        ),
        db_opt(
            "default_ping_status",
            "Allow link notifications from other blogs (pingbacks and trackbacks) on new posts.",
            false,
            "default_ping_status",
        ),
    ];

    if !ctx.hooks().has("xmlrpc_blog_options", None, None).to_bool() {
        return Ok(defaults);
    }

    let mut php_opts = PhpArray::new();
    for opt in defaults {
        let mut entry = PhpArray::new();
        entry.insert(key("desc"), text(&opt.desc));
        entry.insert(key("readonly"), Value::Bool(opt.readonly));
        match opt.source {
            OptionSource::Static(v) => entry.insert(key("value"), v),
            OptionSource::Option(o) => entry.insert(key("option"), text(&o)),
        }
        php_opts.insert(key(&opt.name), Value::Array(entry));
    }

    let filtered = apply_filters(ctx, "xmlrpc_blog_options", Value::Array(php_opts), &[]);
    let mut out = Vec::new();
    if let Value::Array(map) = filtered {
        for (k, v) in map.iter() {
            let name = match k {
                Key::Int(i) => i.to_string(),
                Key::String(s) => String::from_utf8_lossy(s).into_owned(),
            };
            let Value::Array(entry) = v else {
                continue;
            };
            let desc = entry
                .get(&key("desc"))
                .map(|x| String::from_utf8_lossy(&x.to_string_bytes()).into_owned())
                .unwrap_or_default();
            let readonly = entry.get(&key("readonly")).is_some_and(Value::to_bool);
            let source = if let Some(opt_val) = entry.get(&key("option")) {
                OptionSource::Option(
                    String::from_utf8_lossy(&opt_val.to_string_bytes()).into_owned(),
                )
            } else {
                OptionSource::Static(entry.get(&key("value")).cloned().unwrap_or(Value::Null))
            };
            out.push(BlogOption {
                name,
                desc,
                readonly,
                source,
            });
        }
    }
    Ok(out)
}

/// `wp_timezone_override_offset()` on `pre_option_gmt_offset`.
fn get_gmt_offset(ctx: &mut Ctx) -> Result<Value, String> {
    for hook in ["pre_option_gmt_offset", "option_gmt_offset"] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return Err(format!("{hook} callbacks"));
        }
    }
    if let Value::String(zone) =
        wprs_options::get(ctx, "timezone_string", None).map_err(|e| e.to_string())?
        && !zone.is_empty()
        && let Ok(zone_str) = std::str::from_utf8(&zone)
        && let Ok(tz) = zone_str.parse::<chrono_tz::Tz>()
    {
        use chrono::{Offset, TimeZone};
        let now = wprs_auth::cookie::AuthContext::now(ctx);
        if let Some(instant) = chrono::DateTime::from_timestamp(now, 0) {
            let seconds = tz
                .offset_from_utc_datetime(&instant.naive_utc())
                .fix()
                .local_minus_utc();
            let hours = (f64::from(seconds) / 3600.0 * 100.0).round() / 100.0;
            return Ok(Value::Float(hours));
        }
    }
    wprs_options::get(ctx, "gmt_offset", None).map_err(|e| e.to_string())
}

/// `wp_xmlrpc_server::_getOptions( $options )`.
pub fn get_options_list(
    server: &WpXmlrpcServer,
    ctx: &mut Ctx,
    option_names: &[String],
) -> Result<Value, String> {
    let can_manage = current_user_can(ctx, b"manage_options", &[]).map_err(|e| format!("{e:?}"))?;
    let mut data = PhpArray::new();
    for name in option_names {
        let Some(opt) = server.blog_options.iter().find(|o| o.name == *name) else {
            continue;
        };
        let value = match &opt.source {
            OptionSource::Static(v) => v.clone(),
            OptionSource::Option(opt_name) if opt_name == "gmt_offset" => get_gmt_offset(ctx)?,
            OptionSource::Option(opt_name) => {
                wprs_options::get(ctx, opt_name, None).map_err(|e| e.to_string())?
            }
        };
        let readonly = if !can_manage { true } else { opt.readonly };
        let mut entry = PhpArray::new();
        entry.insert(key("desc"), text(&opt.desc));
        entry.insert(key("readonly"), Value::Bool(readonly));
        entry.insert(key("value"), value);
        data.insert(key(&opt.name), Value::Array(entry));
    }
    Ok(Value::Array(data))
}

/// `wp_xmlrpc_server::wp_getOptions( $args )`.
pub fn wp_get_options(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }
    let requested: Vec<String> = match &args {
        Value::Array(arr) => match arr.get(&Key::Int(3)) {
            Some(Value::Array(list)) => list
                .iter()
                .map(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .collect(),
            Some(Value::Null) | None => Vec::new(),
            Some(other) => vec![String::from_utf8_lossy(&other.to_string_bytes()).into_owned()],
        },
        _ => Vec::new(),
    };
    let names: Vec<String> = if requested.is_empty() {
        server
            .blog_options
            .iter()
            .map(|o| o.name.to_string())
            .collect()
    } else {
        requested
    };
    match get_options_list(server, ctx, &names) {
        Ok(val) => CallOutcome::Value(val),
        Err(e) => CallOutcome::Unsupported(e),
    }
}

/// `wp_xmlrpc_server::wp_setOptions( $args )`.
pub fn wp_set_options(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }
    let can_manage = match current_user_can(ctx, b"manage_options", &[]) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    if !can_manage {
        return CallOutcome::Fault(IxrError::new(
            403,
            "Sorry, you are not allowed to update options.",
        ));
    }

    let options_arg: PhpArray = match &args {
        Value::Array(arr) => match arr.get(&Key::Int(3)) {
            Some(Value::Array(map)) => map.clone(),
            Some(Value::Null) | None => PhpArray::new(),
            Some(other) => {
                let mut a = PhpArray::new();
                a.insert(Key::Int(0), other.clone());
                a
            }
        },
        _ => PhpArray::new(),
    };

    let mut option_names = Vec::new();
    for (k, v) in options_arg.iter() {
        let o_name = match k {
            Key::Int(i) => i.to_string(),
            Key::String(s) => String::from_utf8_lossy(s).into_owned(),
        };
        option_names.push(o_name.clone());
        let Some(opt) = server.blog_options.iter().find(|o| o.name == o_name) else {
            continue;
        };
        if opt.readonly {
            continue;
        }
        let OptionSource::Option(ref wp_opt) = opt.source else {
            continue;
        };
        let unslashed = wp_unslash(v.clone());
        if let Err(e) = wprs_options::update(ctx, wp_opt, unslashed, &Value::Null) {
            return CallOutcome::Unsupported(e.to_string());
        }
    }

    match get_options_list(server, ctx, &option_names) {
        Ok(val) => CallOutcome::Value(val),
        Err(e) => CallOutcome::Unsupported(e),
    }
}

/// `wp_xmlrpc_server::wp_getPostStatusList( $args )`.
pub fn wp_get_post_status_list(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }
    match current_user_can(ctx, b"edit_posts", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, you are not allowed to access details about this site.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }
    do_action(
        ctx,
        "xmlrpc_call",
        &[text("wp.getPostStatusList"), args.clone()],
    );
    CallOutcome::Value(Value::Array(wprs_model::post_api::get_post_statuses()))
}

/// `wp_xmlrpc_server::wp_getPageStatusList( $args )`.
pub fn wp_get_page_status_list(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }
    match current_user_can(ctx, b"edit_pages", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, you are not allowed to access details about this site.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }
    do_action(
        ctx,
        "xmlrpc_call",
        &[text("wp.getPageStatusList"), args.clone()],
    );
    CallOutcome::Value(Value::Array(wprs_model::post_api::get_page_statuses()))
}

/// `wp_xmlrpc_server::wp_getCommentStatusList( $args )`.
pub fn wp_get_comment_status_list(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }
    match current_user_can(ctx, b"publish_posts", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, you are not allowed to access details about this site.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }
    do_action(
        ctx,
        "xmlrpc_call",
        &[text("wp.getCommentStatusList"), args.clone()],
    );
    CallOutcome::Value(Value::Array(wprs_model::comment_api::get_comment_statuses()))
}

/// `post-formats.php::get_post_format_strings()`.
pub(super) fn get_post_format_strings() -> PhpArray {
    let mut formats = PhpArray::new();
    for (slug, label) in [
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
        formats.insert(key(slug), text(label));
    }
    formats
}

/// `wp_xmlrpc_server::wp_getPostFormats( $args )`.
pub fn wp_get_post_formats(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }
    match current_user_can(ctx, b"edit_posts", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, you are not allowed to access details about this site.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }
    do_action(
        ctx,
        "xmlrpc_call",
        &[text("wp.getPostFormats"), args.clone()],
    );

    let formats = get_post_format_strings();
    let show_supported = match &args {
        Value::Array(arr) => match arr.get(&Key::Int(3)) {
            Some(Value::Array(filter)) => filter
                .get(&key("show-supported"))
                .is_some_and(Value::to_bool),
            _ => false,
        },
        _ => false,
    };
    if show_supported {
        let supported = match current_theme_post_formats(ctx) {
            Ok(v) => v,
            Err(e) => return CallOutcome::Unsupported(e),
        };
        if let Some(supported_list) = supported {
            let mut data = PhpArray::new();
            data.insert(key("all"), Value::Array(formats));
            data.insert(key("supported"), Value::Array(supported_list));
            return CallOutcome::Value(Value::Array(data));
        }
    }
    CallOutcome::Value(Value::Array(formats))
}

fn current_theme_post_formats(ctx: &mut Ctx) -> Result<Option<PhpArray>, String> {
    if !wprs_theme::theme_info::current_theme_supports(ctx, "post-formats")
        .map_err(|e| format!("{e:?}"))?
    {
        return Ok(None);
    }
    if wprs_theme::classic::loaded(ctx).is_some() {
        let support = wprs_theme::classic::supports::get_theme_support(ctx, "post-formats", &[]);
        if let Value::Array(outer) = support
            && let Some(Value::Array(inner)) = outer.get(&Key::Int(0))
        {
            return Ok(Some(inner.clone()));
        }
        return Ok(None);
    }
    let theme = wprs_theme::bundled::active(ctx).map_err(|e| format!("{e:?}"))?;
    let Some(formats) = theme.post_formats else {
        return Ok(None);
    };
    let mut list = PhpArray::new();
    for (i, slug) in formats.iter().enumerate() {
        list.insert(Key::Int(i as i64), text(slug));
    }
    Ok(Some(list))
}

/// `wp_xmlrpc_server::wp_getPageTemplates( $args )`.
pub fn wp_get_page_templates(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }
    match current_user_can(ctx, b"edit_pages", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Sorry, you are not allowed to access details about this site.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    let theme = match wprs_runtime::wp_theme::wp_get_theme(ctx, b"") {
        Ok(t) => t,
        Err(e) => return CallOutcome::Unsupported(e),
    };
    let raw = match wprs_runtime::wp_theme_files::get_page_templates(ctx, &theme, "page") {
        Ok(t) => t,
        Err(e) => return CallOutcome::Unsupported(e),
    };
    // wp-admin/includes/theme.php::get_page_templates():
    //   return array_flip( wp_get_theme()->get_page_templates( $post, $post_type ) );
    // Then wp_getPageTemplates adds `$templates['Default'] = 'default';`.
    let mut flipped = PhpArray::new();
    for (k, v) in raw.iter() {
        let slug = match k {
            Key::Int(i) => i.to_string().into_bytes(),
            Key::String(s) => s.clone(),
        };
        let title = v.to_string_bytes();
        flipped.insert(Key::from_bytes(title), Value::String(slug));
    }
    flipped.insert(key("Default"), text("default"));
    CallOutcome::Value(Value::Array(flipped))
}
