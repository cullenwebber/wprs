//! wp-admin/admin-ajax.php for POST requests: the bootstrap, the
//! `heartbeat` action (wp_ajax_heartbeat with the core heartbeat filters:
//! post locks, locked-post checks, nonce refresh, wp-auth-check) and the
//! logged-out wp_ajax_nopriv_heartbeat. Other actions refuse.
use super::page::{lossy, option, option_bytes};
use super::{Result, require_unhooked, unsupported};
use crate::Ctx;
use serde_json::{Map, Value as Json};
use wprs_feeds::Response;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

/// PHP empty().
fn empty(value: Option<&Value>) -> bool {
    value.is_none_or(|v| !v.to_bool())
}

/// Whether `$_REQUEST['action']` of a POST request is `heartbeat`.
pub fn is_heartbeat(ctx: &Ctx, query: &str) -> bool {
    if ctx.method != "POST" {
        return false;
    }
    let form = ctx.rest_body.1.as_ref().is_some_and(|v| {
        v.split(|b| *b == b';').next().is_some_and(|t| {
            t.trim_ascii()
                .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
        })
    });
    let post = if form {
        wprs_php::functions::parse_str_arrays(&ctx.rest_body.0)
    } else {
        PhpArray::new()
    };
    let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
    let action = post.get(&key("action")).or_else(|| get.get(&key("action")));
    matches!(action, Some(Value::String(a)) if a == b"heartbeat" || a == b"wp-privacy-erase-personal-data" || a == b"wp-privacy-export-personal-data")
}

pub fn serve(ctx: &mut Ctx, query: &str) -> Result<Response> {
    if let Some(constant) = ctx.unported_login_constant {
        return Err(format!("admin-ajax.php with {constant}"));
    }
    for hook in [
        "http_origin",
        "allowed_http_origins",
        "allowed_http_origin",
        "nocache_headers",
        "wp_die_ajax_handler",
        "wp_doing_ajax",
        "determine_current_user",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let content_type = ctx.rest_body.1.clone().unwrap_or_default();
    let form = content_type.split(|b| *b == b';').next().is_some_and(|v| {
        v.trim_ascii()
            .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
    });
    let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
    // $_POST. PHP only populates $_POST for application/x-www-form-urlencoded
    // (and multipart/form-data); non-form POST bodies leave $_POST empty
    // rather than failing.
    let post = if form {
        wprs_php::functions::parse_str_arrays(&ctx.rest_body.0)
    } else {
        PhpArray::new()
    };
    let charset = lossy(&option_bytes(ctx, "blog_charset")?);
    // send_origin_headers().
    let mut headers = origin_headers(ctx)?;
    headers.push((
        "Content-Type".into(),
        format!("text/html; charset={charset}"),
    ));
    headers.push(("X-Robots-Tag".into(), "noindex".into()));
    // $_REQUEST (request_order "GP"): POST overrides GET.
    let action = post
        .get(&key("action"))
        .or_else(|| get.get(&key("action")))
        .cloned();
    let action = match action {
        Some(Value::Array(_)) | None => None,
        Some(value) if !value.to_bool() => None,
        Some(Value::String(s)) => Some(s),
        Some(_) => return unsupported("non-string admin-ajax.php actions"),
    };
    let Some(action) = action else {
        return Ok(die(headers, &charset, 400, b"0"));
    };
    // send_nosniff_header(), nocache_headers().
    let (nosniff_name, nosniff_val) = wprs_php::functions_php::send_nosniff_header();
    headers.push((nosniff_name.into(), nosniff_val.into()));
    nocache(&mut headers);
    // admin_init.
    require_unhooked(ctx, "admin_init")?;
    super::screens::admin_init_events(ctx)?;
    require_unhooked(ctx, "admin_referrer_policy")?;
    headers.push((
        "Referrer-Policy".into(),
        "strict-origin-when-cross-origin".into(),
    ));
    headers.push(("X-Frame-Options".into(), "SAMEORIGIN".into()));
    headers.push((
        "Content-Security-Policy".into(),
        "frame-ancestors 'self';".into(),
    ));
    if get.get(&key("legacy-widget-preview")).is_some() || get.get(&key("page")).is_some() {
        return unsupported("admin_init screen intercepts on admin-ajax.php");
    }
    // is_user_logged_in(): the auth cookie, then the logged-in cookie
    // (is_blog_admin() is false without a screen), with the Ajax grace hour.
    let siteurl = option_bytes(ctx, "siteurl")?;
    let names = wprs_auth::cookie::CookieNames::new(&siteurl);
    let cookie = |ctx: &Ctx, name: &str| {
        ctx.cookies
            .iter()
            .find(|(n, _)| n == name.as_bytes())
            .map(|(_, v)| v.clone())
    };
    let is_https = ctx.is_ssl() || siteurl.starts_with(b"https://");
    let (auth, auth_scheme) = if is_https {
        if let Some(sec) = cookie(ctx, &names.secure_auth) {
            (Some(sec), "secure_auth")
        } else {
            (cookie(ctx, &names.auth), "auth")
        }
    } else {
        (cookie(ctx, &names.auth), "auth")
    };
    let logged_in = cookie(ctx, &names.logged_in);
    let (user, grace) = wprs_auth::cookie::determine_current_user_grace_scheme(
        ctx,
        auth.as_deref(),
        auth_scheme,
        logged_in.as_deref(),
        false,
        true,
    )
    .map_err(|e| e.to_string())?;
    ctx.current_user = user;
    if user != 0 {
        default_password_nag(ctx, user, &get)?;
    }
    let token = wprs_auth::cookie::session_token(logged_in.as_deref());
    if action == b"wp-privacy-export-personal-data" {
        if user == 0 {
            return Ok(die(headers, &charset, 400, b"0"));
        }
        return match super::privacy_export::ajax_export(ctx, &post, &get)? {
            super::privacy_requests::AjaxReply::Json(value) => send_json(headers, &charset, &value),
            super::privacy_requests::AjaxReply::Forbidden => Ok(die(headers, &charset, 403, b"-1")),
        };
    }
    if action == b"wp-privacy-erase-personal-data" {
        // No wp_ajax_nopriv_ handler: wp_die( '0', 400 ).
        if user == 0 {
            return Ok(die(headers, &charset, 400, b"0"));
        }
        return match super::privacy_requests::ajax_erase(ctx, &post, &get)? {
            super::privacy_requests::AjaxReply::Json(value) => send_json(headers, &charset, &value),
            super::privacy_requests::AjaxReply::Forbidden => Ok(die(headers, &charset, 403, b"-1")),
        };
    }
    if action == b"generate-password" && user == 0 {
        require_unhooked(ctx, "wp_ajax_nopriv_generate-password")?;
        let pw = wprs_auth::pluggable::generate_password_special(24).map_err(|e| e.to_string())?;
        return send_json(
            headers,
            &charset,
            &serde_json::json!({ "success": true, "data": pw }),
        );
    }
    if let Some(resp) = super::dispatch_plugin_ajax(ctx, query, user) {
        return Ok(resp);
    }
    if action != b"heartbeat" {
        return unsupported(&format!("the admin-ajax.php {} action", lossy(&action)));
    }
    if user == 0 {
        return nopriv_heartbeat(ctx, headers, &charset, &post);
    }
    heartbeat(ctx, headers, &charset, &post, user, grace, &token)
}

/// get_allowed_http_origins(): the admin and home hosts, without ports.
fn origin_headers(ctx: &mut Ctx) -> Result<Vec<(String, String)>> {
    let Some(origin) = ctx.http_origin.clone().filter(|o| !o.is_empty()) else {
        return Ok(Vec::new());
    };
    let host = |url: &[u8]| -> Result<String> {
        let url = lossy(url);
        let rest = url
            .split_once("://")
            .map(|(_, rest)| rest)
            .ok_or("admin-ajax.php origins for URLs without a scheme")?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.contains(['@', '[']) {
            return unsupported("admin-ajax.php origins for URLs with user info or IPv6 hosts");
        }
        Ok(authority.split(':').next().unwrap_or_default().to_string())
    };
    let admin = host(&option_bytes(ctx, "siteurl")?)?;
    let home = host(&option_bytes(ctx, "home")?)?;
    let allowed = [
        format!("http://{admin}"),
        format!("https://{admin}"),
        format!("http://{home}"),
        format!("https://{home}"),
    ];
    let origin = lossy(&origin);
    if !allowed.contains(&origin) {
        return Ok(Vec::new());
    }
    Ok(vec![
        ("Access-Control-Allow-Origin".into(), origin),
        ("Access-Control-Allow-Credentials".into(), "true".into()),
    ])
}

/// nocache_headers(): wp_get_nocache_headers() replacing earlier values.
fn nocache(headers: &mut Vec<(String, String)>) {
    headers.retain(|(name, _)| !matches!(name.as_str(), "Expires" | "Cache-Control"));
    headers.push(("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()));
    headers.push((
        "Cache-Control".into(),
        "no-cache, must-revalidate, max-age=0, no-store, private".into(),
    ));
}

/// wp_die( $message, $status ) through _ajax_wp_die_handler.
fn die(mut headers: Vec<(String, String)>, charset: &str, status: u16, body: &[u8]) -> Response {
    headers.retain(|(name, _)| name != "Content-Type");
    headers.push((
        "Content-Type".into(),
        format!("text/html; charset={charset}"),
    ));
    nocache(&mut headers);
    Response {
        status,
        headers,
        body: body.to_vec(),
    }
}

/// wp_send_json( $response ): the JSON content type, then wp_die() with a
/// null response status (200).
fn send_json(
    mut headers: Vec<(String, String)>,
    charset: &str,
    response: &Json,
) -> Result<Response> {
    headers.retain(|(name, _)| name != "Content-Type");
    headers.push((
        "Content-Type".into(),
        format!("application/json; charset={charset}"),
    ));
    nocache(&mut headers);
    let body = wprs_php::functions::json_encode_decoded(response)
        .ok_or("heartbeat responses with numbers PHP prints differently")?;
    Ok(Response {
        status: 200,
        headers,
        body: body.into_bytes(),
    })
}

/// default_password_nag_handler (admin_init).
fn default_password_nag(ctx: &mut Ctx, user: u64, get: &PhpArray) -> Result<()> {
    if !super::page::user_option(ctx, user, "default_password_nag")?.to_bool() {
        return Ok(());
    }
    let settings = format!("wp-settings-{user}");
    if get.get(&key("default_password_nag")).is_some()
        || ctx.cookies.iter().any(|(n, _)| n == settings.as_bytes())
    {
        return unsupported("the default password nag handler on admin-ajax.php");
    }
    Ok(())
}

/// sanitize_key().
pub fn sanitize_key(ctx: &mut Ctx, value: &Value) -> Result<String> {
    require_unhooked(ctx, "sanitize_key")?;
    let Value::String(s) = value else {
        return unsupported("non-string heartbeat screen IDs");
    };
    Ok(s.iter()
        .map(u8::to_ascii_lowercase)
        .filter(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
        .map(char::from)
        .collect())
}

/// `( array ) $_POST['data']` when not empty.
fn heartbeat_data(post: &PhpArray) -> Result<Option<PhpArray>> {
    let data = post.get(&key("data"));
    if empty(data) {
        return Ok(None);
    }
    Ok(Some(match data {
        Some(Value::Array(array)) => array.clone(),
        Some(value) => {
            let mut array = PhpArray::new();
            array.insert(Key::Int(0), value.clone());
            array
        }
        None => PhpArray::new(),
    }))
}

/// The screen ID ('front' when absent).
fn screen_id(ctx: &mut Ctx, post: &PhpArray) -> Result<String> {
    match post.get(&key("screen_id")) {
        Some(value) if value.to_bool() => sanitize_key(ctx, value),
        _ => Ok("front".into()),
    }
}

/// wp_ajax_nopriv_heartbeat().
fn nopriv_heartbeat(
    ctx: &mut Ctx,
    headers: Vec<(String, String)>,
    charset: &str,
    post: &PhpArray,
) -> Result<Response> {
    for hook in [
        "heartbeat_nopriv_received",
        "heartbeat_nopriv_send",
        "heartbeat_nopriv_tick",
    ] {
        require_unhooked(ctx, hook)?;
    }
    screen_id(ctx, post)?;
    heartbeat_data(post)?;
    let mut response = Map::new();
    // wp_auth_check (heartbeat_nopriv_send).
    response.insert("wp-auth-check".into(), Json::Bool(false));
    response.insert(
        "server_time".into(),
        Json::from(wprs_auth::cookie::AuthContext::now(ctx)),
    );
    send_json(headers, charset, &Json::Object(response))
}

/// wp_ajax_heartbeat() for a logged-in user.
fn heartbeat(
    ctx: &mut Ctx,
    headers: Vec<(String, String)>,
    charset: &str,
    post: &PhpArray,
    user: u64,
    grace: bool,
    token: &[u8],
) -> Result<Response> {
    for hook in [
        "wp_refresh_nonces",
        "heartbeat_received",
        "heartbeat_send",
        "heartbeat_tick",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let nonce = post.get(&key("_nonce"));
    if empty(nonce) {
        let mut error = Map::new();
        error.insert("success".into(), Json::Bool(false));
        return send_json(headers, charset, &Json::Object(error));
    }
    let Some(Value::String(nonce)) = nonce else {
        return unsupported("non-string heartbeat nonces");
    };
    let nonce_state = wprs_auth::cookie::wp_verify_nonce(
        ctx,
        nonce,
        &Value::String(b"heartbeat-nonce".to_vec()),
        user,
        token,
    )
    .map_err(|e| e.to_string())?;
    screen_id(ctx, post)?;
    let data = heartbeat_data(post)?;
    let empty_data = PhpArray::new();
    let data_ref = data.as_ref().unwrap_or(&empty_data);
    let mut response = Map::new();
    if nonce_state != Some(1) {
        refresh_post_nonces(ctx, &mut response, data_ref, user, token)?;
        refresh_metabox_loader_nonces(ctx, &mut response, data_ref, user, token)?;
        // wp_refresh_heartbeat_nonces.
        let rest = create_nonce(ctx, "wp_rest", user, token)?;
        response.insert("rest_nonce".into(), Json::String(rest));
        let heartbeat = create_nonce(ctx, "heartbeat-nonce", user, token)?;
        response.insert("heartbeat_nonce".into(), Json::String(heartbeat));
        if nonce_state.is_none() {
            response.insert("nonces_expired".into(), Json::Bool(true));
            return send_json(headers, charset, &Json::Object(response));
        }
    }
    if let Some(data) = &data {
        check_locked_posts(ctx, &mut response, data, user)?;
        refresh_post_lock(ctx, &mut response, data, user)?;
        // heartbeat_autosave (500).
        if !empty(data.get(&key("wp_autosave"))) {
            return unsupported("heartbeat autosaves");
        }
    }
    // wp_auth_check (heartbeat_send).
    response.insert("wp-auth-check".into(), Json::Bool(!grace));
    response.insert(
        "server_time".into(),
        Json::from(wprs_auth::cookie::AuthContext::now(ctx)),
    );
    send_json(headers, charset, &Json::Object(response))
}

fn create_nonce(ctx: &mut Ctx, action: &str, user: u64, token: &[u8]) -> Result<String> {
    let nonce = wprs_auth::cookie::wp_create_nonce(
        ctx,
        &Value::String(action.as_bytes().to_vec()),
        user,
        token,
    )
    .map_err(|e| e.to_string())?;
    Ok(lossy(&nonce))
}

fn can_edit_post(ctx: &mut Ctx, id: i64) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, b"edit_post", &[Value::Int(id)])
        .map_err(|e| e.to_string())
}

/// absint() of a request value.
fn absint(value: Option<&Value>) -> Result<i64> {
    match value {
        None | Some(Value::Null) => Ok(0),
        Some(Value::String(s)) => Ok(Value::String(s.clone()).to_int().saturating_abs()),
        Some(_) => unsupported("non-string heartbeat post IDs"),
    }
}

/// The `$data[ $name ]` array a callback indexes into.
fn received<'a>(data: &'a PhpArray, name: &str) -> Result<Option<&'a PhpArray>> {
    match data.get(&key(name)) {
        None => Ok(None),
        Some(Value::Array(array)) => Ok(Some(array)),
        Some(_) => unsupported(&format!("non-array heartbeat {name} data")),
    }
}

/// wp_refresh_post_nonces (wp_refresh_nonces, 10).
fn refresh_post_nonces(
    ctx: &mut Ctx,
    response: &mut Map<String, Json>,
    data: &PhpArray,
    user: u64,
    token: &[u8],
) -> Result<()> {
    let Some(received) = received(data, "wp-refresh-post-nonces")? else {
        return Ok(());
    };
    let mut check = Map::new();
    check.insert("check".into(), Json::from(1));
    response.insert("wp-refresh-post-nonces".into(), Json::Object(check));
    let post_id = absint(received.get(&key("post_id")))?;
    if post_id == 0 || !can_edit_post(ctx, post_id)? {
        return Ok(());
    }
    let mut replace = Map::new();
    for (name, action) in [
        ("getpermalinknonce", "getpermalink".to_string()),
        ("samplepermalinknonce", "samplepermalink".to_string()),
        ("closedpostboxesnonce", "closedpostboxes".to_string()),
        ("_ajax_linking_nonce", "internal-linking".to_string()),
        ("_wpnonce", format!("update-post_{post_id}")),
    ] {
        let nonce = create_nonce(ctx, &action, user, token)?;
        replace.insert(name.into(), Json::String(nonce));
    }
    let mut out = Map::new();
    out.insert("replace".into(), Json::Object(replace));
    response.insert("wp-refresh-post-nonces".into(), Json::Object(out));
    Ok(())
}

/// wp_refresh_metabox_loader_nonces (wp_refresh_nonces, 10).
fn refresh_metabox_loader_nonces(
    ctx: &mut Ctx,
    response: &mut Map<String, Json>,
    data: &PhpArray,
    user: u64,
    token: &[u8],
) -> Result<()> {
    if empty(data.get(&key("wp-refresh-metabox-loader-nonces"))) {
        return Ok(());
    }
    let Some(received) = received(data, "wp-refresh-metabox-loader-nonces")? else {
        return Ok(());
    };
    // ( int ) $received['post_id'].
    let post_id = match received.get(&key("post_id")) {
        None | Some(Value::Null) => 0,
        Some(Value::String(s)) => Value::String(s.clone()).to_int(),
        Some(_) => return unsupported("non-string heartbeat post IDs"),
    };
    if post_id == 0 || !can_edit_post(ctx, post_id)? {
        return Ok(());
    }
    let mut replace = Map::new();
    let loader = create_nonce(ctx, "meta-box-loader", user, token)?;
    replace.insert("metabox_loader_nonce".into(), Json::String(loader));
    let update = create_nonce(ctx, &format!("update-post_{post_id}"), user, token)?;
    replace.insert("_wpnonce".into(), Json::String(update));
    let mut out = Map::new();
    out.insert("replace".into(), Json::Object(replace));
    response.insert("wp-refresh-metabox-loader-nonces".into(), Json::Object(out));
    Ok(())
}

fn post_exists(ctx: &mut Ctx, id: i64) -> Result<bool> {
    let p = ctx.table_prefix();
    Ok(!ctx
        .query_column(&format!("SELECT ID FROM {p}posts WHERE ID = {id}"))
        .map_err(|e| e.to_string())?
        .is_empty())
}

/// wp_check_post_lock( $post_id ).
fn check_post_lock(ctx: &mut Ctx, id: i64, user: u64) -> Result<Option<i64>> {
    if !post_exists(ctx, id)? {
        return Ok(None);
    }
    super::edit::check_post_lock(ctx, id, user)
}

/// The lock holder's display name and, with show_avatars, avatar URLs.
fn lock_user(
    ctx: &mut Ctx,
    holder: i64,
    text: &str,
    sizes: (i64, i64),
) -> Result<Map<String, Json>> {
    let p = ctx.table_prefix();
    let name = ctx
        .query_column(&format!(
            "SELECT display_name FROM {p}users WHERE ID = {holder}"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .unwrap_or_default();
    let name = String::from_utf8(name).map_err(|_| "non-UTF-8 display names")?;
    let mut send = Map::new();
    send.insert("name".into(), Json::String(name.clone()));
    send.insert("text".into(), Json::String(text.replace("%s", &name)));
    if option(ctx, "show_avatars")?.to_bool() {
        for (field, size) in [("avatar_src", sizes.0), ("avatar_src_2x", sizes.1)] {
            let url = wprs_theme::comments::user_avatar_url(ctx, holder, size)
                .map_err(|e| e.to_string())?;
            let url = String::from_utf8(url).map_err(|_| "non-UTF-8 avatar URLs")?;
            send.insert(field.into(), Json::String(url));
        }
    }
    Ok(send)
}

/// wp_check_locked_posts (heartbeat_received, 10).
fn check_locked_posts(
    ctx: &mut Ctx,
    response: &mut Map<String, Json>,
    data: &PhpArray,
    user: u64,
) -> Result<()> {
    let Some(Value::Array(keys)) = data.get(&key("wp-check-locked-posts")) else {
        return Ok(());
    };
    let mut checked = Map::new();
    for (_, value) in keys.iter() {
        let Value::String(name) = value else {
            return unsupported("non-string heartbeat locked-post keys");
        };
        // absint( substr( $key, 5 ) ).
        let id = Value::String(name.get(5..).unwrap_or_default().to_vec())
            .to_int()
            .saturating_abs();
        if id == 0 {
            continue;
        }
        let Some(holder) = check_post_lock(ctx, id, user)? else {
            continue;
        };
        if !can_edit_post(ctx, id)? {
            continue;
        }
        let send = lock_user(ctx, holder, "%s is currently editing", (18, 36))?;
        // $checked[ $key ]: a later duplicate key replaces in place.
        checked.insert(lossy(name), Json::Object(send));
    }
    if !checked.is_empty() {
        response.insert("wp-check-locked-posts".into(), Json::Object(checked));
    }
    Ok(())
}

/// wp_refresh_post_lock (heartbeat_received, 10).
fn refresh_post_lock(
    ctx: &mut Ctx,
    response: &mut Map<String, Json>,
    data: &PhpArray,
    user: u64,
) -> Result<()> {
    if data.get(&key("wp-refresh-post-lock")).is_none() {
        return Ok(());
    }
    let Some(received) = received(data, "wp-refresh-post-lock")? else {
        return Ok(());
    };
    let post_id = absint(received.get(&key("post_id")))?;
    if post_id == 0 || !can_edit_post(ctx, post_id)? {
        return Ok(());
    }
    let send = match check_post_lock(ctx, post_id, user)? {
        Some(holder) => {
            let error = lock_user(
                ctx,
                holder,
                "%s has taken over and is currently editing.",
                (64, 128),
            )?;
            let mut send = Map::new();
            send.insert("lock_error".into(), Json::Object(error));
            Json::Object(send)
        }
        None if post_exists(ctx, post_id)? => {
            let lock = super::edit_form_blocks::set_post_lock(ctx, post_id, user)?;
            let mut send = Map::new();
            send.insert("new_lock".into(), Json::String(lock));
            Json::Object(send)
        }
        // wp_set_post_lock() returned false: an empty array.
        None => Json::Array(Vec::new()),
    };
    response.insert("wp-refresh-post-lock".into(), send);
    Ok(())
}
