//! `wp-admin/includes/user.php` functions and hooks.
//!
//! Ported from pinned WordPress 7.1.4:
//! `add_user`, `edit_user`, `get_editable_roles`, `get_user_to_edit`,
//! `get_users_drafts`, `wp_delete_user`, `wp_revoke_user`,
//! `default_password_nag_edit_user`, `default_password_nag`,
//! `use_ssl_preference`, `admin_created_user_email`,
//! `wp_is_authorize_application_password_request_valid`,
//! `wp_is_authorize_application_redirect_url_valid`, and their hooks.

use crate::upgrade_helpers::UpgradeDbContext;
use wprs_formatting::decode::{Quotes, wp_specialchars_decode};
use wprs_formatting::email::is_email;
use wprs_formatting::slug::sanitize_user;
use wprs_formatting::strings::untrailingslashit;
use wprs_formatting::url::{esc_url, sanitize_url};
use wprs_formatting::url_parse::wp_parse_url;
use wprs_hooks::{apply_filters, do_action};
use wprs_model::ModelError;
use wprs_php::functions_php::wp_is_uuid;
use wprs_php::{Key, PhpArray, Value};

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn str_val(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn arr_push(arr: &mut PhpArray, val: Value) {
    let mut next = 0i64;
    for (k, _) in arr.iter() {
        if let Key::Int(i) = k
            && *i >= next
        {
            next = *i + 1;
        }
    }
    arr.insert(Key::Int(next), val);
}

fn key_to_string(k: &Key) -> String {
    match k {
        Key::Int(i) => i.to_string(),
        Key::String(b) => String::from_utf8_lossy(b).into_owned(),
    }
}

fn sanitize_text_simple(s: &str) -> String {
    // Strip tags and collapse whitespace matching WordPress sanitize_text_field().
    let mut no_tags = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => no_tags.push(c),
            _ => {}
        }
    }
    no_tags.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn sql_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\0' => out.push_str("\\0"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out
}

fn wp_unslash_str(s: &str) -> String {
    String::from_utf8_lossy(&wprs_formatting::comment::stripslashes(s.as_bytes())).into_owned()
}

fn wp_error_val(errors: &[(String, String)]) -> Value {
    let mut err_map = PhpArray::new();
    for (code, msg) in errors {
        let k = key(code);
        let mut list = match err_map.get(&k) {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        arr_push(&mut list, str_val(msg));
        err_map.insert(k, Value::Array(list));
    }
    let mut props = PhpArray::new();
    props.insert(key("errors"), Value::Array(err_map));
    props.insert(key("error_data"), Value::Array(PhpArray::new()));
    Value::Object {
        class: "WP_Error".into(),
        properties: props,
    }
}

fn get_user_meta_single<C: UpgradeDbContext>(
    ctx: &mut C,
    user_id: i64,
    meta_key: &str,
) -> Result<Option<String>, ModelError> {
    let usermeta = ctx.upgrade_table("usermeta")?;
    let rows = ctx.upgrade_query_rows(&format!(
        "SELECT meta_value FROM {usermeta} WHERE user_id = {user_id} AND meta_key = '{}' LIMIT 1",
        sql_escape(meta_key)
    ))?;
    Ok(rows.first().and_then(|r| {
        r.first()
            .and_then(|(_, v)| v.as_ref().map(|b| String::from_utf8_lossy(b).into_owned()))
    }))
}

fn get_user_option<C: UpgradeDbContext>(
    ctx: &mut C,
    option: &str,
    user_id: i64,
) -> Result<Option<String>, ModelError> {
    if user_id <= 0 {
        return Ok(None);
    }
    let prefixed = format!("{}{}", ctx.upgrade_prefix(), option);
    if let Some(v) = get_user_meta_single(ctx, user_id, &prefixed)? {
        return Ok(Some(v));
    }
    get_user_meta_single(ctx, user_id, option)
}

fn update_user_meta_single<C: UpgradeDbContext>(
    ctx: &mut C,
    user_id: i64,
    meta_key: &str,
    meta_value: &str,
) -> Result<(), ModelError> {
    let usermeta = ctx.upgrade_table("usermeta")?;
    let existing = ctx.upgrade_query_rows(&format!(
        "SELECT umeta_id FROM {usermeta} WHERE user_id = {user_id} AND meta_key = '{}' LIMIT 1",
        sql_escape(meta_key)
    ))?;
    if existing.is_empty() {
        ctx.upgrade_execute(&format!(
            "INSERT INTO {usermeta} (user_id, meta_key, meta_value) VALUES ({user_id}, '{}', '{}')",
            sql_escape(meta_key),
            sql_escape(meta_value)
        ))?;
    } else {
        ctx.upgrade_execute(&format!(
            "UPDATE {usermeta} SET meta_value = '{}' WHERE user_id = {user_id} AND meta_key = '{}'",
            sql_escape(meta_value),
            sql_escape(meta_key)
        ))?;
    }
    Ok(())
}

fn delete_user_setting_key<C: UpgradeDbContext>(
    ctx: &mut C,
    user_id: i64,
    setting_name: &str,
) -> Result<(), ModelError> {
    if user_id <= 0 {
        return Ok(());
    }
    let meta_key = format!("{}user-settings", ctx.upgrade_prefix());
    let Some(raw) = get_user_meta_single(ctx, user_id, &meta_key)? else {
        return Ok(());
    };
    let parts: Vec<&str> = raw
        .split('&')
        .filter(|pair| {
            let k = pair.split('=').next().unwrap_or("");
            !k.is_empty() && k != setting_name
        })
        .collect();
    let updated = parts.join("&");
    if updated != raw {
        update_user_meta_single(ctx, user_id, &meta_key, &updated)?;
    }
    Ok(())
}

fn fetch_user_row<C: UpgradeDbContext>(
    ctx: &mut C,
    user_id: i64,
) -> Result<Option<PhpArray>, ModelError> {
    if user_id <= 0 {
        return Ok(None);
    }
    let users = ctx.upgrade_table("users")?;
    let rows = ctx.upgrade_query_rows(&format!(
        "SELECT ID, user_login, user_pass, user_nicename, user_email, user_url, user_registered, user_activation_key, user_status, display_name FROM {users} WHERE ID = {user_id} LIMIT 1"
    ))?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let mut props = PhpArray::new();
    for (col, val) in row {
        let s = val
            .as_deref()
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default();
        props.insert(key(col), str_val(&s));
    }
    Ok(Some(props))
}

fn site_url_base<C: UpgradeDbContext>(ctx: &mut C, option: &str) -> Result<String, ModelError> {
    let raw = wprs_options::get(ctx, option, Some(str_val("")))?;
    Ok(untrailingslashit(&raw.to_string_bytes())
        .into_iter()
        .map(char::from)
        .collect())
}

fn is_valid_username_chars(username: &str) -> bool {
    // Matches wp-includes/user.php::validate_username() without hooks.
    // sanitize_user( $username, true ) === $username && '' !== $username.
    let mut clean = String::new();
    for c in username.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-' | '@') {
            clean.push(c);
        }
    }
    let collapsed = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    !username.is_empty() && collapsed == username
}

/// `wp-admin/includes/user.php::get_editable_roles()`.
pub fn get_editable_roles<C: UpgradeDbContext>(ctx: &mut C) -> Result<PhpArray, ModelError> {
    let roles_opt = format!("{}user_roles", ctx.upgrade_prefix());
    let raw = wprs_options::get(ctx, &roles_opt, Some(Value::Array(PhpArray::new())))?;
    let all_roles = match raw {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };
    let filtered = apply_filters(ctx, "editable_roles", Value::Array(all_roles), &[]);
    Ok(match filtered {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    })
}

/// `wp-admin/includes/user.php::get_user_to_edit()`.
pub fn get_user_to_edit<C: UpgradeDbContext>(
    ctx: &mut C,
    user_id: i64,
) -> Result<Value, ModelError> {
    let Some(mut data) = fetch_user_row(ctx, user_id)? else {
        return Ok(Value::Bool(false));
    };
    data.insert(key("filter"), str_val("edit"));
    Ok(Value::Object {
        class: "WP_User".into(),
        properties: data,
    })
}

/// `wp-admin/includes/user.php::get_users_drafts()`.
pub fn get_users_drafts<C: UpgradeDbContext>(
    ctx: &mut C,
    user_id: i64,
) -> Result<PhpArray, ModelError> {
    let prefix = ctx.upgrade_prefix();
    let query = format!(
        "SELECT ID, post_title FROM {prefix}posts WHERE post_type = 'post' AND post_status = 'draft' AND post_author = {user_id} ORDER BY post_modified DESC"
    );
    let filtered = apply_filters(ctx, "get_users_drafts", str_val(&query), &[]);
    let sql = String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned();
    let rows = ctx.upgrade_query_rows(&sql)?;
    let mut out = PhpArray::new();
    for row in rows {
        let mut obj = PhpArray::new();
        for (col, val) in row {
            let s = val
                .as_deref()
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            obj.insert(key(&col), str_val(&s));
        }
        arr_push(
            &mut out,
            Value::Object {
                class: "stdClass".into(),
                properties: obj,
            },
        );
    }
    Ok(out)
}

/// `wp-admin/includes/user.php::wp_revoke_user()`.
pub fn wp_revoke_user<C: UpgradeDbContext>(ctx: &mut C, id: i64) -> Result<(), ModelError> {
    if id <= 0 {
        return Ok(());
    }
    let usermeta = ctx.upgrade_table("usermeta")?;
    let cap_key = format!("{}capabilities", ctx.upgrade_prefix());
    let level_key = format!("{}user_level", ctx.upgrade_prefix());
    ctx.upgrade_execute(&format!(
        "DELETE FROM {usermeta} WHERE user_id = {id} AND meta_key IN ('{}', '{}')",
        sql_escape(&cap_key),
        sql_escape(&level_key)
    ))?;
    Ok(())
}

/// `wp-admin/includes/user.php::wp_delete_user()` (single-site).
pub fn wp_delete_user<C: UpgradeDbContext>(
    ctx: &mut C,
    id_val: &Value,
    reassign_val: Option<&Value>,
) -> Result<bool, ModelError> {
    let is_num = match id_val {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(b) => {
            let s = String::from_utf8_lossy(b).trim().to_owned();
            !s.is_empty() && (s.parse::<i64>().is_ok() || s.parse::<f64>().is_ok())
        }
        _ => false,
    };
    if !is_num {
        return Ok(false);
    }
    let id = id_val.to_int();
    let Some(user_data) = fetch_user_row(ctx, id)? else {
        return Ok(false);
    };
    let user_obj = Value::Object {
        class: "WP_User".into(),
        properties: user_data,
    };

    let reassign: Option<i64> = match reassign_val {
        None | Some(Value::Null) => None,
        Some(Value::String(b)) if b == b"novalue" => None,
        Some(v) => Some(v.to_int()),
    };
    let reassign_php = match reassign {
        Some(r) => Value::Int(r),
        None => Value::Null,
    };

    do_action(
        ctx,
        "delete_user",
        &[Value::Int(id), reassign_php.clone(), user_obj.clone()],
    );

    let posts = ctx.upgrade_table("posts")?;
    let postmeta = ctx.upgrade_table("postmeta")?;
    let comments = ctx.upgrade_table("comments")?;
    let term_rel = ctx.upgrade_table("term_relationships")?;
    let links = ctx.upgrade_table("links")?;

    if let Some(new_author) = reassign {
        ctx.upgrade_execute(&format!(
            "UPDATE {posts} SET post_author = {new_author} WHERE post_author = {id}"
        ))?;
        ctx.upgrade_execute(&format!(
            "UPDATE {links} SET link_owner = {new_author} WHERE link_owner = {id}"
        ))?;
    } else {
        // Core post types with delete_with_user === true or (delete_with_user === null && supports('author')).
        let mut default_types = PhpArray::new();
        for pt in [
            "post",
            "page",
            "attachment",
            "revision",
            "wp_template",
            "wp_template_part",
        ] {
            arr_push(&mut default_types, str_val(pt));
        }
        let filtered = apply_filters(
            ctx,
            "post_types_to_delete_with_user",
            Value::Array(default_types),
            &[Value::Int(id)],
        );
        let mut types = Vec::new();
        if let Value::Array(arr) = filtered {
            for (_, v) in arr.iter() {
                types.push(String::from_utf8_lossy(&v.to_string_bytes()).into_owned());
            }
        }
        let in_list = types
            .iter()
            .map(|t| format!("'{}'", sql_escape(t)))
            .collect::<Vec<_>>()
            .join(", ");
        let in_clause = if in_list.is_empty() {
            "''".to_owned()
        } else {
            in_list
        };
        let post_rows = ctx.upgrade_query_rows(&format!(
            "SELECT ID, post_type, post_status FROM {posts} WHERE post_author = {id} AND post_type IN ({in_clause})"
        ))?;
        for row in post_rows {
            let pid = row
                .first()
                .and_then(|(_, v)| v.as_deref())
                .and_then(|b| std::str::from_utf8(b).ok())
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            let ptype = row
                .get(1)
                .and_then(|(_, v)| v.as_deref())
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            let pstatus = row
                .get(2)
                .and_then(|(_, v)| v.as_deref())
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            if pid <= 0 {
                continue;
            }
            if (ptype == "post" || ptype == "page") && pstatus != "trash" {
                ctx.upgrade_execute(&format!(
                    "UPDATE {posts} SET post_status = 'trash' WHERE ID = {pid}"
                ))?;
            } else {
                ctx.upgrade_execute(&format!("DELETE FROM {postmeta} WHERE post_id = {pid}"))?;
                ctx.upgrade_execute(&format!("DELETE FROM {term_rel} WHERE object_id = {pid}"))?;
                ctx.upgrade_execute(&format!(
                    "DELETE FROM {comments} WHERE comment_post_ID = {pid}"
                ))?;
                ctx.upgrade_execute(&format!("DELETE FROM {posts} WHERE ID = {pid}"))?;
            }
        }

        // Clean links.
        let link_rows = ctx.upgrade_query_rows(&format!(
            "SELECT link_id FROM {links} WHERE link_owner = {id}"
        ))?;
        for row in link_rows {
            let lid = row
                .first()
                .and_then(|(_, v)| v.as_deref())
                .and_then(|b| std::str::from_utf8(b).ok())
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            if lid > 0 {
                ctx.upgrade_execute(&format!("DELETE FROM {term_rel} WHERE object_id = {lid}"))?;
                ctx.upgrade_execute(&format!("DELETE FROM {links} WHERE link_id = {lid}"))?;
            }
        }
    }

    let usermeta = ctx.upgrade_table("usermeta")?;
    let users = ctx.upgrade_table("users")?;
    ctx.upgrade_execute(&format!("DELETE FROM {usermeta} WHERE user_id = {id}"))?;
    ctx.upgrade_execute(&format!("DELETE FROM {users} WHERE ID = {id}"))?;

    do_action(
        ctx,
        "deleted_user",
        &[Value::Int(id), reassign_php, user_obj],
    );
    Ok(true)
}

/// `wp-admin/includes/user.php::default_password_nag_edit_user()`.
pub fn default_password_nag_edit_user<C: UpgradeDbContext>(
    ctx: &mut C,
    user_id: i64,
    old_user_pass: &str,
) -> Result<(), ModelError> {
    let nag = get_user_option(ctx, "default_password_nag", user_id)?;
    let nag_truthy = nag
        .as_deref()
        .is_some_and(|s| Value::String(s.as_bytes().to_vec()).to_bool());
    if !nag_truthy {
        return Ok(());
    }
    let Some(new_data) = fetch_user_row(ctx, user_id)? else {
        return Ok(());
    };
    let new_pass = new_data
        .get(&key("user_pass"))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .unwrap_or_default();
    if new_pass != old_user_pass {
        delete_user_setting_key(ctx, user_id, "default_password_nag")?;
        update_user_meta_single(ctx, user_id, "default_password_nag", "")?;
    }
    Ok(())
}

/// `wp-admin/includes/user.php::default_password_nag()`.
pub fn default_password_nag<C: UpgradeDbContext>(
    ctx: &mut C,
    user_id: i64,
    pagenow: &str,
) -> Result<String, ModelError> {
    if pagenow == "profile.php" {
        return Ok(String::new());
    }
    let nag = get_user_option(ctx, "default_password_nag", user_id)?;
    let nag_truthy = nag
        .as_deref()
        .is_some_and(|s| Value::String(s.as_bytes().to_vec()).to_bool());
    if !nag_truthy {
        return Ok(String::new());
    }
    let site_url = site_url_base(ctx, "siteurl")?;
    let profile_url = format!("{site_url}/wp-admin/profile.php#password");
    let escaped_val = esc_url(ctx, str_val(&profile_url), Value::Null, str_val("display"))
        .unwrap_or_else(|_| str_val(&profile_url));
    let escaped_profile = String::from_utf8_lossy(&escaped_val.to_string_bytes()).into_owned();
    Ok(format!(
        "<div class=\"notice error default-password-nag\"><p><strong>Notice:</strong> You are using the auto-generated password for your account. Would you like to change it?</p><p><a href=\"{escaped_profile}\">Yes, take me to my profile page</a> | <a href=\"?default_password_nag=0\" id=\"default-password-nag-no\">No thanks, do not remind me again</a></p></div>"
    ))
}

/// `wp-admin/includes/user.php::use_ssl_preference()`.
pub fn use_ssl_preference(use_ssl: &Value) -> String {
    let checked = if use_ssl.to_string_bytes() == b"1" {
        " checked='checked'"
    } else {
        ""
    };
    format!(
        "\t<tr class=\"user-use-ssl-wrap\">\n\t\t<th scope=\"row\">Use https</th>\n\t\t<td><label for=\"use_ssl\"><input name=\"use_ssl\" type=\"checkbox\" id=\"use_ssl\" value=\"1\" {checked} /> Always use https when visiting the admin</label></td>\n\t</tr>\n\t"
    )
}

/// `wp-admin/includes/user.php::admin_created_user_email()`.
pub fn admin_created_user_email<C: UpgradeDbContext>(
    ctx: &mut C,
    _text: &str,
    role_slug: &str,
) -> Result<String, ModelError> {
    let roles = get_editable_roles(ctx)?;
    let role_name = match roles.get(&key(role_slug)) {
        Some(Value::Array(role_arr)) => role_arr
            .get(&key("name"))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default(),
        _ => String::new(),
    };
    let decoded_role =
        String::from_utf8_lossy(&wp_specialchars_decode(role_name.as_bytes(), Quotes::None))
            .into_owned();

    let blogname = String::from_utf8_lossy(
        &wprs_options::get(ctx, "blogname", Some(str_val("")))?.to_string_bytes(),
    )
    .into_owned();
    let home = site_url_base(ctx, "home")?;
    let site_title = if !blogname.is_empty() {
        String::from_utf8_lossy(&wp_specialchars_decode(blogname.as_bytes(), Quotes::Both))
            .into_owned()
    } else {
        match wp_parse_url(home.as_bytes(), 1) {
            Value::String(h) => String::from_utf8_lossy(&h).into_owned(),
            _ => String::new(),
        }
    };

    Ok(format!(
        "Hi,\nYou've been invited to join '{site_title}' at\n{home} with the role of {decoded_role}.\nIf you do not want to join this site please ignore\nthis email. This invitation will expire in a few days.\n\nPlease click the following link to activate your user account:\n%s"
    ))
}

fn has_valid_scheme_prefix(url: &[u8]) -> bool {
    let Some(&first) = url.first() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    for &b in &url[1..] {
        if b == b':' {
            return true;
        }
        if !(b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-')) {
            return false;
        }
    }
    false
}

/// `wp-admin/includes/user.php::wp_is_authorize_application_redirect_url_valid()`.
pub fn wp_is_authorize_application_redirect_url_valid<C: UpgradeDbContext>(
    ctx: &mut C,
    url: &str,
) -> Value {
    let mut bad_protocols = PhpArray::new();
    arr_push(&mut bad_protocols, str_val("javascript"));
    arr_push(&mut bad_protocols, str_val("data"));

    if url.is_empty() || url == "0" {
        return Value::Bool(true);
    }

    if !has_valid_scheme_prefix(url.as_bytes()) {
        return wp_error_val(&[(
            "invalid_redirect_url_format".into(),
            "Invalid URL format.".into(),
        )]);
    }

    let filtered = apply_filters(
        ctx,
        "wp_authorize_application_redirect_url_invalid_protocols",
        Value::Array(bad_protocols),
        &[str_val(url)],
    );
    let mut invalid_protocols = Vec::new();
    if let Value::Array(arr) = filtered {
        for (_, v) in arr.iter() {
            invalid_protocols
                .push(String::from_utf8_lossy(&v.to_string_bytes()).to_ascii_lowercase());
        }
    }

    let scheme = match wp_parse_url(url.as_bytes(), 0) {
        Value::String(s) if !s.is_empty() && s != b"0" => String::from_utf8_lossy(&s).into_owned(),
        _ => {
            return wp_error_val(&[(
                "invalid_redirect_url_format".into(),
                "Invalid URL format.".into(),
            )]);
        }
    };
    let host = match wp_parse_url(url.as_bytes(), 1) {
        Value::String(h) if !h.is_empty() && h != b"0" => String::from_utf8_lossy(&h).into_owned(),
        _ => {
            return wp_error_val(&[(
                "invalid_redirect_url_format".into(),
                "Invalid URL format.".into(),
            )]);
        }
    };

    if invalid_protocols
        .iter()
        .any(|p| p == &scheme.to_ascii_lowercase())
    {
        return wp_error_val(&[(
            "invalid_redirect_url_format".into(),
            "Invalid URL format.".into(),
        )]);
    }

    let env_type = ctx
        .upgrade_constant_str("WP_ENVIRONMENT_TYPE")
        .unwrap_or_else(|| "production".into());
    let is_local = env_type == "local";
    let host_lower = host.to_ascii_lowercase();
    let is_loopback = host_lower == "127.0.0.1" || host_lower == "[::1]";

    if scheme == "http" && !is_local && !is_loopback {
        return wp_error_val(&[(
            "invalid_redirect_scheme".into(),
            "The URL must be served over a secure connection.".into(),
        )]);
    }

    Value::Bool(true)
}

/// `wp-admin/includes/user.php::wp_is_authorize_application_password_request_valid()`.
pub fn wp_is_authorize_application_password_request_valid<C: UpgradeDbContext>(
    ctx: &mut C,
    request: &PhpArray,
    user: &Value,
) -> Value {
    let mut errors: Vec<(String, String)> = Vec::new();

    if let Some(val) = request.get(&key("success_url")) {
        let s = String::from_utf8_lossy(&val.to_string_bytes()).into_owned();
        let res = wp_is_authorize_application_redirect_url_valid(ctx, &s);
        collect_wp_error(&res, &mut errors);
    }
    if let Some(val) = request.get(&key("reject_url")) {
        let s = String::from_utf8_lossy(&val.to_string_bytes()).into_owned();
        let res = wp_is_authorize_application_redirect_url_valid(ctx, &s);
        collect_wp_error(&res, &mut errors);
    }
    if let Some(val) = request.get(&key("app_id")) {
        let bytes = val.to_string_bytes();
        if !bytes.is_empty() && bytes != b"0" && !wp_is_uuid(&bytes, None) {
            errors.push((
                "invalid_app_id".into(),
                "The application ID must be a UUID.".into(),
            ));
        }
    }

    let err_obj = wp_error_val(&errors);
    do_action(
        ctx,
        "wp_authorize_application_password_request_errors",
        &[err_obj, Value::Array(request.clone()), user.clone()],
    );

    if errors.is_empty() {
        Value::Bool(true)
    } else {
        wp_error_val(&errors)
    }
}

fn collect_wp_error(val: &Value, out: &mut Vec<(String, String)>) {
    if let Value::Object { class, properties } = val
        && class == "WP_Error"
        && let Some(Value::Array(errs)) = properties.get(&key("errors"))
    {
        for (code_key, msgs) in errs.iter() {
            let code = key_to_string(code_key);
            if let Value::Array(list) = msgs
                && let Some((_, first)) = list.iter().next()
            {
                let msg = String::from_utf8_lossy(&first.to_string_bytes()).into_owned();
                out.push((code, msg));
            }
        }
    }
}

fn post_str(post: &PhpArray, field: &str) -> Option<String> {
    post.get(&key(field))
        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
}

/// `wp-admin/includes/user.php::add_user()`.
pub fn add_user<C: UpgradeDbContext>(ctx: &mut C, post: &PhpArray) -> Result<Value, ModelError> {
    edit_user(ctx, 0, post)
}

/// `wp-admin/includes/user.php::edit_user()` (single-site core validation,
/// hooks, and database write).
pub fn edit_user<C: UpgradeDbContext>(
    ctx: &mut C,
    user_id: i64,
    post: &PhpArray,
) -> Result<Value, ModelError> {
    let update = user_id > 0;
    let mut user_login = String::new();
    if update {
        if let Some(ud) = fetch_user_row(ctx, user_id)?
            && let Some(login) = ud.get(&key("user_login"))
        {
            user_login = String::from_utf8_lossy(&login.to_string_bytes()).into_owned();
        }
    } else if let Some(raw_login) = post_str(post, "user_login") {
        let unslashed = wp_unslash_str(&raw_login);
        let sanitized = sanitize_user::<_, ()>(ctx, unslashed.as_bytes(), true)
            .unwrap_or_else(|_| unslashed.as_bytes().to_vec());
        user_login = String::from_utf8_lossy(&sanitized).into_owned();
    }

    let mut errors: Vec<(String, String)> = Vec::new();
    let pass1 = post_str(post, "pass1")
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let pass2 = post_str(post, "pass2")
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();

    let mut role: Option<String> = None;
    if let Some(raw_role) = post_str(post, "role")
        && ctx.upgrade_current_user_can("promote_users")
    {
        let new_role = sanitize_text_simple(&raw_role);
        let editable = get_editable_roles(ctx)?;
        if new_role.is_empty() || editable.get(&key(&new_role)).is_some() {
            role = Some(new_role);
        }
    }

    let mut user_email = String::new();
    if let Some(raw_email) = post_str(post, "email") {
        let maybe_email = wp_unslash_str(&raw_email);
        if is_email(ctx, maybe_email.as_bytes()).to_bool() {
            user_email = maybe_email;
        } else {
            errors.push((
                "invalid_email".into(),
                "<strong>Error:</strong> The email address is not correct.".into(),
            ));
        }
    }

    let mut user_url = String::new();
    if let Some(raw_url) = post_str(post, "url") {
        if raw_url.is_empty() || raw_url == "http://" {
            user_url = String::new();
        } else {
            let cleaned_val = sanitize_url(ctx, str_val(&raw_url), Value::Null)
                .unwrap_or_else(|_| str_val(&raw_url));
            let cleaned = String::from_utf8_lossy(&cleaned_val.to_string_bytes()).into_owned();
            if cleaned.contains("://") || cleaned.starts_with("mailto:") {
                user_url = cleaned;
            } else {
                user_url = format!("http://{cleaned}");
            }
        }
    }

    let first_name = post_str(post, "first_name").map(|s| sanitize_text_simple(&s));
    let last_name = post_str(post, "last_name").map(|s| sanitize_text_simple(&s));
    let nickname = post_str(post, "nickname").map(|s| sanitize_text_simple(&s));
    let display_name = post_str(post, "display_name").map(|s| sanitize_text_simple(&s));
    let description = post_str(post, "description").map(|s| s.trim().to_owned());

    if user_login.is_empty() {
        errors.push((
            "user_login".into(),
            "<strong>Error:</strong> Please enter a username.".into(),
        ));
    }

    if update && nickname.as_deref().unwrap_or("").is_empty() {
        errors.push((
            "nickname".into(),
            "<strong>Error:</strong> Please enter a nickname.".into(),
        ));
    }

    do_action(
        ctx,
        "check_passwords",
        &[str_val(&user_login), str_val(&pass1), str_val(&pass2)],
    );

    if !update && pass1.is_empty() {
        errors.push((
            "pass".into(),
            "<strong>Error:</strong> Please enter a password.".into(),
        ));
    }

    if wp_unslash_str(&pass1).contains('\\') {
        errors.push((
            "pass".into(),
            "<strong>Error:</strong> Passwords may not contain the character \"\\\".".into(),
        ));
    }

    if (update || !pass1.is_empty()) && pass1 != pass2 {
        errors.push((
            "pass".into(),
            "<strong>Error:</strong> Passwords do not match. Please enter the same password in both password fields.".into(),
        ));
    }

    let users_table = ctx.upgrade_table("users")?;
    if !update
        && let Some(raw_login) = post_str(post, "user_login")
        && !is_valid_username_chars(&raw_login)
    {
        errors.push((
            "user_login".into(),
            "<strong>Error:</strong> This username is invalid because it uses illegal characters. Please enter a valid username.".into(),
        ));
    }

    if !update && !user_login.is_empty() {
        let rows = ctx.upgrade_query_rows(&format!(
            "SELECT ID FROM {users_table} WHERE user_login = '{}' LIMIT 1",
            sql_escape(&user_login)
        ))?;
        if !rows.is_empty() {
            errors.push((
                "user_login".into(),
                "<strong>Error:</strong> This username is already registered. Please choose another one.".into(),
            ));
        }
    }

    let illegal_val = apply_filters(
        ctx,
        "illegal_user_logins",
        Value::Array(PhpArray::new()),
        &[],
    );
    if let Value::Array(arr) = illegal_val {
        let login_lower = user_login.to_ascii_lowercase();
        let is_illegal = arr.iter().any(|(_, v)| {
            String::from_utf8_lossy(&v.to_string_bytes()).to_ascii_lowercase() == login_lower
        });
        if is_illegal {
            errors.push((
                "invalid_username".into(),
                "<strong>Error:</strong> Sorry, that username is not allowed.".into(),
            ));
        }
    }

    if user_email.is_empty() {
        errors.push((
            "empty_email".into(),
            "<strong>Error:</strong> Please enter an email address.".into(),
        ));
    } else if !is_email(ctx, user_email.as_bytes()).to_bool() {
        errors.push((
            "invalid_email".into(),
            "<strong>Error:</strong> The email address is not correct.".into(),
        ));
    } else {
        let rows = ctx.upgrade_query_rows(&format!(
            "SELECT ID FROM {users_table} WHERE user_email = '{}' LIMIT 1",
            sql_escape(&user_email)
        ))?;
        if let Some(row) = rows.first() {
            let owner_id = row
                .first()
                .and_then(|(_, v)| v.as_deref())
                .and_then(|b| std::str::from_utf8(b).ok())
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            if owner_id > 0 && (!update || owner_id != user_id) {
                errors.push((
                    "email_exists".into(),
                    "<strong>Error:</strong> This email is already registered. Please choose another one.".into(),
                ));
            }
        }
    }

    let mut user_props = PhpArray::new();
    user_props.insert(key("user_login"), str_val(&user_login));
    user_props.insert(key("user_email"), str_val(&user_email));
    let user_obj = Value::Object {
        class: "stdClass".into(),
        properties: user_props,
    };
    do_action(
        ctx,
        "user_profile_update_errors",
        &[wp_error_val(&errors), Value::Bool(update), user_obj],
    );

    if !errors.is_empty() {
        return Ok(wp_error_val(&errors));
    }

    let final_id = if update {
        let dn = display_name.unwrap_or_else(|| user_login.clone());
        ctx.upgrade_execute(&format!(
            "UPDATE {users_table} SET user_email = '{}', user_url = '{}', display_name = '{}' WHERE ID = {user_id}",
            sql_escape(&user_email),
            sql_escape(&user_url),
            sql_escape(&dn)
        ))?;
        if let Some(fn_val) = first_name {
            update_user_meta_single(ctx, user_id, "first_name", &fn_val)?;
        }
        if let Some(ln_val) = last_name {
            update_user_meta_single(ctx, user_id, "last_name", &ln_val)?;
        }
        if let Some(nn_val) = nickname {
            update_user_meta_single(ctx, user_id, "nickname", &nn_val)?;
        }
        if let Some(desc_val) = description {
            update_user_meta_single(ctx, user_id, "description", &desc_val)?;
        }
        user_id
    } else {
        let nicename = user_login.to_ascii_lowercase().replace(' ', "-");
        let dn = display_name.unwrap_or_else(|| user_login.clone());
        let hashed = wprs_auth::pluggable::hash_password(pass1.as_bytes())
            .unwrap_or_else(|_| pass1.as_bytes().to_vec());
        let hashed_s = String::from_utf8_lossy(&hashed).into_owned();
        ctx.upgrade_execute(&format!(
            "INSERT INTO {users_table} (user_login, user_pass, user_nicename, user_email, user_url, user_registered, user_activation_key, user_status, display_name) VALUES ('{}', '{}', '{}', '{}', '{}', NOW(), '', 0, '{}')",
            sql_escape(&user_login),
            sql_escape(&hashed_s),
            sql_escape(&nicename),
            sql_escape(&user_email),
            sql_escape(&user_url),
            sql_escape(&dn)
        ))?;
        let id_rows = ctx.upgrade_query_rows(&format!(
            "SELECT ID FROM {users_table} WHERE user_login = '{}' LIMIT 1",
            sql_escape(&user_login)
        ))?;
        let new_id = id_rows
            .first()
            .and_then(|r| r.first())
            .and_then(|(_, v)| v.as_deref())
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let nn = nickname.unwrap_or_else(|| user_login.clone());
        update_user_meta_single(ctx, new_id, "nickname", &nn)?;
        update_user_meta_single(
            ctx,
            new_id,
            "first_name",
            first_name.as_deref().unwrap_or(""),
        )?;
        update_user_meta_single(ctx, new_id, "last_name", last_name.as_deref().unwrap_or(""))?;
        update_user_meta_single(
            ctx,
            new_id,
            "description",
            description.as_deref().unwrap_or(""),
        )?;
        let assigned_role = role.unwrap_or_else(|| {
            wprs_options::get(ctx, "default_role", Some(str_val("subscriber")))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_else(|_| "subscriber".into())
        });
        if !assigned_role.is_empty() {
            let cap_key = format!("{}capabilities", ctx.upgrade_prefix());
            let serialized = format!(
                "a:1:{{s:{}:\"{}\";b:1;}}",
                assigned_role.len(),
                assigned_role
            );
            update_user_meta_single(ctx, new_id, &cap_key, &serialized)?;
        }
        let notify = if post.get(&key("send_user_notification")).is_some() {
            "both"
        } else {
            "admin"
        };
        do_action(
            ctx,
            "edit_user_created_user",
            &[Value::Int(new_id), str_val(notify)],
        );
        new_id
    };

    Ok(Value::Int(final_id))
}

/// Sends WordPress 7.2's automated security alert email via `wprs_mail::wp_mail()` when a
/// new application password is created (`wp-includes/functions.php::wp_application_password_created_notification()`).
///
/// Honors `wp_send_application_password_created_email` (default `true`) and
/// `wp_application_password_created_email` (`to`, `subject`, `message`, `headers`).
pub fn wp_application_password_created_notification_mail<
    C: UpgradeDbContext + wprs_mail::MailContext,
>(
    ctx: &mut C,
    user_id: i64,
    new_item: &PhpArray,
) -> Result<bool, ModelError> {
    use wprs_auth::class_wp_application_passwords::{
        APPLICATION_PASSWORD_CREATED_EMAIL_SUBJECT, APPLICATION_PASSWORD_CREATED_EMAIL_TEMPLATE,
    };
    use wprs_mail::notify::{Quotes, wp_specialchars_decode};

    let users_table = ctx.upgrade_table("users")?;
    let rows = ctx.upgrade_query_rows(&format!(
        "SELECT ID, user_login, user_email, display_name FROM {users_table} WHERE ID = {user_id} LIMIT 1"
    ))?;
    let Some(row) = rows.first() else {
        return Ok(false);
    };
    let col = |idx: usize| -> String {
        row.get(idx)
            .and_then(|(_, v)| v.as_deref())
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default()
    };
    let user_login = col(1);
    let user_email = col(2);
    let display_name = col(3);

    if user_email.trim().is_empty()
        || !user_email.contains('@')
        || !user_email
            .split_once('@')
            .is_some_and(|(l, d)| !l.is_empty() && d.contains('.') && !d.contains('@'))
    {
        return Ok(false);
    }

    let app_name = match new_item.get(&key("name")) {
        Some(Value::String(b)) if !b.is_empty() => String::from_utf8_lossy(b).into_owned(),
        _ => return Ok(false),
    };

    let mut user_props = PhpArray::new();
    user_props.insert(key("ID"), Value::Int(user_id));
    user_props.insert(key("user_login"), str_val(&user_login));
    user_props.insert(key("user_email"), str_val(&user_email));
    user_props.insert(key("display_name"), str_val(&display_name));
    let user_val = Value::Object {
        class: "WP_User".into(),
        properties: user_props,
    };
    let item_val = Value::Array(new_item.clone());

    let send = apply_filters(
        ctx,
        "wp_send_application_password_created_email",
        Value::Bool(true),
        &[user_val.clone(), item_val.clone()],
    );
    if !send.to_bool() {
        return Ok(false);
    }

    let raw_blogname = wprs_options::get(ctx, "blogname", Some(str_val("")))?.to_string_bytes();
    let site_name_bytes = wp_specialchars_decode(&raw_blogname, Quotes::Both);
    let site_name = String::from_utf8_lossy(&site_name_bytes).into_owned();
    let admin_email = String::from_utf8_lossy(
        &wprs_options::get(ctx, "admin_email", Some(str_val("")))?.to_string_bytes(),
    )
    .into_owned();
    let home_url = String::from_utf8_lossy(
        &wprs_options::get(ctx, "home", Some(str_val("")))?.to_string_bytes(),
    )
    .into_owned();

    let mut email_arr = PhpArray::new();
    email_arr.insert(key("to"), str_val(&user_email));
    email_arr.insert(
        key("subject"),
        str_val(APPLICATION_PASSWORD_CREATED_EMAIL_SUBJECT),
    );
    email_arr.insert(
        key("message"),
        str_val(APPLICATION_PASSWORD_CREATED_EMAIL_TEMPLATE),
    );
    email_arr.insert(key("headers"), str_val(""));

    let filtered = apply_filters(
        ctx,
        "wp_application_password_created_email",
        Value::Array(email_arr.clone()),
        &[user_val, item_val],
    );
    let filtered_arr = match filtered {
        Value::Array(arr) => arr,
        _ => email_arr,
    };

    let field_str = |k: &str, fallback: &str| -> String {
        filtered_arr
            .get(&key(k))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_else(|| fallback.to_owned())
    };

    let to = field_str("to", &user_email);
    let subject_tpl = field_str("subject", APPLICATION_PASSWORD_CREATED_EMAIL_SUBJECT);
    let raw_message = field_str("message", APPLICATION_PASSWORD_CREATED_EMAIL_TEMPLATE);
    let headers = field_str("headers", "");

    let message = raw_message
        .replace("###USERNAME###", &display_name)
        .replace("###APPLICATION_PASSWORD_NAME###", &app_name)
        .replace("###ADMIN_EMAIL###", &admin_email)
        .replace("###EMAIL###", &user_email)
        .replace("###SITENAME###", &site_name)
        .replace("###SITEURL###", &home_url);

    let subject = if let Some(pos) = subject_tpl.find("%s") {
        format!(
            "{}{site_name}{}",
            &subject_tpl[..pos],
            &subject_tpl[pos + 2..]
        )
    } else {
        subject_tpl
    };

    wprs_mail::wp_mail(
        ctx,
        str_val(&to),
        str_val(&subject),
        str_val(&message),
        str_val(&headers),
        Value::Array(PhpArray::new()),
    )
    .map(|v| v.to_bool())
    .map_err(|_| {
        ModelError::Unsupported("application password notification email (wp_mail refused)")
    })
}
