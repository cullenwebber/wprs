//! `wp-includes/user.php` authentication callbacks: `wp_authenticate_username_password`,
//! `wp_authenticate_email_password`, `wp_authenticate_spam_check`, and the
//! application-password gates `wp_is_application_passwords_supported` and
//! `wp_is_application_passwords_available`. Results are plain values:
//! a user is `{ class: WP_User, id }`, an error `{ class: WP_Error, errors }`.

use crate::Ctx;
use wprs_php::{Key, PhpArray, Value};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn text(s: &[u8]) -> Value {
    Value::String(s.to_vec())
}

fn put(arr: &mut PhpArray, key: &str, value: Value) {
    arr.insert(Key::from_bytes(key.as_bytes().to_vec()), value);
}

pub(crate) fn user_value(id: i64) -> Value {
    let mut out = PhpArray::new();
    put(&mut out, "class", text(b"WP_User"));
    put(&mut out, "id", Value::Int(id));
    Value::Array(out)
}

/// A `WP_Error` built from `(code, message)` pairs.
pub(crate) fn error_value(errors: &[(&str, Vec<u8>)]) -> Value {
    let mut map = PhpArray::new();
    for (code, message) in errors {
        let key = Key::from_bytes(code.as_bytes().to_vec());
        let mut list = match map.get(&key) {
            Some(Value::Array(list)) => list.clone(),
            _ => PhpArray::new(),
        };
        let next = list.iter().count() as i64;
        list.insert(Key::Int(next), Value::String(message.clone()));
        map.insert(key, Value::Array(list));
    }
    let mut out = PhpArray::new();
    put(&mut out, "class", text(b"WP_Error"));
    put(&mut out, "errors", Value::Array(map));
    Value::Array(out)
}

/// What a callback receives or returns as its `$user`.
#[derive(Clone)]
pub(crate) enum UserArg {
    None,
    User(i64),
    Error(Vec<(String, Vec<u8>)>),
}

impl UserArg {
    fn value(&self) -> Value {
        match self {
            Self::None => Value::Null,
            Self::User(id) => user_value(*id),
            Self::Error(list) => {
                let pairs: Vec<(&str, Vec<u8>)> =
                    list.iter().map(|(c, m)| (c.as_str(), m.clone())).collect();
                error_value(&pairs)
            }
        }
    }
}

fn empty(bytes: &[u8]) -> bool {
    bytes.is_empty() || bytes == b"0"
}

/// The `users` row for `column = value` (case-insensitive like the table's collation).
fn user_row(ctx: &mut Ctx, column: &str, value: &[u8]) -> Result<Option<(i64, Vec<u8>)>> {
    use wprs_query::QueryContext;
    let value = String::from_utf8_lossy(value).trim().to_owned();
    if value.is_empty() {
        return Ok(None);
    }
    let prefix = ctx.table_prefix();
    let quoted = format!(
        "'{}'",
        String::from_utf8_lossy(&wprs_db::esc_sql(value.as_bytes()))
    );
    let rows = ctx.query_rows(&format!(
        "SELECT ID, user_pass FROM {prefix}users WHERE {column} = {quoted} LIMIT 1"
    ))?;
    Ok(rows.into_iter().next().map(|row| {
        let field = |name: &str| {
            row.iter()
                .find(|(k, _)| k == name)
                .and_then(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        (Value::String(field("ID")).to_int(), field("user_pass"))
    }))
}

fn authenticate(
    ctx: &mut Ctx,
    user: &UserArg,
    login: &[u8],
    password: &[u8],
    email: bool,
) -> Result<Value> {
    if let UserArg::User(_) = user {
        return Ok(user.value());
    }
    let (empty_code, empty_message): (&str, &[u8]) = if email {
        (
            "empty_username",
            b"<strong>Error:</strong> The email field is empty.",
        )
    } else {
        (
            "empty_username",
            b"<strong>Error:</strong> The username field is empty.",
        )
    };
    if empty(login) || empty(password) {
        if let UserArg::Error(_) = user {
            return Ok(user.value());
        }
        let mut errors: Vec<(&str, Vec<u8>)> = Vec::new();
        if empty(login) {
            errors.push((empty_code, empty_message.to_vec()));
        }
        if empty(password) {
            errors.push((
                "empty_password",
                b"<strong>Error:</strong> The password field is empty.".to_vec(),
            ));
        }
        return Ok(error_value(&errors));
    }
    if email && wprs_formatting::email::is_email(ctx, login) == Value::Bool(false) {
        return Ok(user.value());
    }
    let found = user_row(ctx, if email { "user_email" } else { "user_login" }, login)?;
    let Some((id, hash)) = found else {
        return Ok(if email {
            error_value(&[(
                "invalid_email",
                b"Unknown email address. Check again or try your username.".to_vec(),
            )])
        } else {
            let name = crate::login::esc_html(ctx, login)?;
            error_value(&[(
                "invalid_username",
                [
                    b"<strong>Error:</strong> The username <strong>".as_slice(),
                    &name,
                    b"</strong> is not registered on this site. If you are unsure of your username, try your email address instead.",
                ]
                .concat(),
            )])
        });
    };
    // apply_filters( 'wp_authenticate_user', $user, $password ): a WP_Error
    // ends the check; another WP_User replaces the user.
    let mut user_object = PhpArray::new();
    put(&mut user_object, "ID", Value::Int(id));
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "wp_authenticate_user",
        Value::Object {
            class: "WP_User".into(),
            properties: user_object,
        },
        &[text(password)],
    );
    let (id, hash) = match &filtered {
        Value::Object { class, properties } if class == "WP_Error" => {
            let mut pairs: Vec<(String, Vec<u8>)> = Vec::new();
            if let Some(Value::Array(errors)) = properties.get(&Key::from_bytes(b"errors".to_vec()))
            {
                for (code, messages) in errors.iter() {
                    let code = match code {
                        Key::Int(i) => i.to_string(),
                        Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                    };
                    if let Value::Array(messages) = messages {
                        for (_, message) in messages.iter() {
                            pairs.push((code.clone(), message.to_string_bytes()));
                        }
                    }
                }
            }
            let pairs: Vec<(&str, Vec<u8>)> =
                pairs.iter().map(|(c, m)| (c.as_str(), m.clone())).collect();
            return Ok(error_value(&pairs));
        }
        Value::Object { class, properties } if class == "WP_User" => {
            let replaced = properties
                .get(&Key::from_bytes(b"ID".to_vec()))
                .map_or(id, Value::to_int);
            if replaced == id {
                (id, hash)
            } else {
                match user_row(ctx, "ID", replaced.to_string().as_bytes())? {
                    Some(found) => found,
                    None => return Err("wp_authenticate_user returning a missing user".into()),
                }
            }
        }
        _ => return Err("wp_authenticate_user returning a non-user".into()),
    };
    if !wprs_auth::pluggable::check_password(password, &hash) {
        let name = crate::login::esc_html(ctx, login)?;
        let lost = crate::login::wp_lostpassword_url(ctx)?;
        let noun: &[u8] = if email { b"email address" } else { b"username" };
        return Ok(error_value(&[(
            "incorrect_password",
            [
                b"<strong>Error:</strong> The password you entered for the ".as_slice(),
                noun,
                b" <strong>",
                &name,
                b"</strong> is incorrect. <a href=\"",
                &lost,
                b"\">Lost your password?</a>",
            ]
            .concat(),
        )]));
    }
    Ok(user_value(id))
}

/// `wp_authenticate_username_password( $user, $username, $password )`.
pub(crate) fn wp_authenticate_username_password(
    ctx: &mut Ctx,
    user: &UserArg,
    username: &[u8],
    password: &[u8],
) -> Result<Value> {
    authenticate(ctx, user, username, password, false)
}

/// `wp_authenticate_email_password( $user, $email, $password )`.
pub(crate) fn wp_authenticate_email_password(
    ctx: &mut Ctx,
    user: &UserArg,
    email: &[u8],
    password: &[u8],
) -> Result<Value> {
    authenticate(ctx, user, email, password, true)
}

/// The `$current_user` global as `_wp_get_current_user()` finds it.
pub(crate) enum CurrentUser {
    Unset,
    /// A `WP_User` with this ID.
    User(i64),
    /// A `stdClass` carrying an `ID`.
    Object(i64),
    /// Any other non-empty value.
    Junk,
}

/// `wp_set_current_user( $id )`: the ID of `new WP_User( $id )`, 0 when that
/// user does not exist.
fn set_current_user(ctx: &mut Ctx, id: i64) -> Result<i64> {
    if id <= 0 {
        return Ok(0);
    }
    Ok(wprs_query::cache::get_user(ctx, id)?.map_or(0, |_| id))
}

/// `_wp_get_current_user()`: `[ returned ID, $current_user->ID afterwards ]`,
/// on a request that is not XML-RPC.
pub(crate) fn _wp_get_current_user(
    ctx: &mut Ctx,
    state: &CurrentUser,
    auth_cookie: &[u8],
    logged_in_cookie: &[u8],
) -> Result<Value> {
    let id = match state {
        CurrentUser::User(id) => *id,
        // Upgrade stdClass to WP_User.
        CurrentUser::Object(id) => set_current_user(ctx, *id)?,
        // A junk value forces a WP_User with ID 0.
        CurrentUser::Junk => 0,
        CurrentUser::Unset => {
            let determined = wprs_auth::cookie::determine_current_user(
                ctx,
                (!auth_cookie.is_empty()).then_some(auth_cookie),
                (!logged_in_cookie.is_empty()).then_some(logged_in_cookie),
                false,
                false,
            )
            .map_err(|e| format!("{e:?}"))?;
            set_current_user(ctx, i64::try_from(determined).unwrap_or(0))?
        }
    };
    let mut out = PhpArray::new();
    out.insert(Key::Int(0), Value::Int(id));
    out.insert(Key::Int(1), Value::Int(id));
    Ok(Value::Array(out))
}

const APP_PASSWORDS_KEY: &[u8] = b"_application_passwords";

/// do_action( 'application_password_failed_authentication', $error ) with the
/// error as a WP_Error object.
fn fire_failed_authentication(ctx: &mut Ctx, error: &Value) {
    let errors = match error {
        Value::Array(map) => map
            .get(&Key::from_bytes(b"errors".to_vec()))
            .cloned()
            .unwrap_or(Value::Array(PhpArray::new())),
        _ => Value::Array(PhpArray::new()),
    };
    let mut props = PhpArray::new();
    put(&mut props, "errors", errors);
    put(&mut props, "error_data", Value::Array(PhpArray::new()));
    wprs_hooks::do_action(
        ctx,
        "application_password_failed_authentication",
        &[Value::Object {
            class: "WP_Error".into(),
            properties: props,
        }],
    );
}

/// `get_user_meta( $user_id, '_application_passwords', true )` as a list.
fn application_passwords(ctx: &mut Ctx, user_id: i64) -> Result<PhpArray> {
    use wprs_query::QueryContext;
    let prefix = ctx.table_prefix();
    let rows = ctx.query_column(&format!(
        "SELECT meta_value FROM {prefix}usermeta WHERE user_id = {user_id} AND meta_key = '_application_passwords' ORDER BY umeta_id ASC LIMIT 1"
    ))?;
    match rows.first().map(|stored| wprs_php::decode_stored(stored)) {
        Some(Value::Array(list)) => {
            for (_, item) in list.iter() {
                let Value::Array(item) = item else {
                    return Err("non-array application password".into());
                };
                if item.get(&Key::from_bytes(b"uuid".to_vec())).is_none()
                    || item.get(&Key::from_bytes(b"app_id".to_vec())).is_none()
                {
                    return Err("application passwords without uuid back-fill".into());
                }
            }
            Ok(list)
        }
        _ => Ok(PhpArray::new()),
    }
}

/// `WP_Application_Passwords::check_password( $password, $hash )`.
fn check_application_password(password: &[u8], hash: &[u8]) -> bool {
    if hash.starts_with(b"$generic$") {
        wprs_auth::fast_hash::wp_verify_fast_hash(password, hash).unwrap_or(false)
    } else {
        wprs_auth::pluggable::check_password(password, hash)
    }
}

/// `WP_Application_Passwords::record_application_password_usage( $user_id, $uuid )`.
fn record_application_password_usage(ctx: &mut Ctx, user_id: i64, uuid: &Value) -> Result<()> {
    let mut passwords = application_passwords(ctx, user_id)?;
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let found = passwords.iter().find_map(|(key, item)| match item {
        Value::Array(item) if item.get(&Key::from_bytes(b"uuid".to_vec())) == Some(uuid) => {
            Some((key.clone(), item.clone()))
        }
        _ => None,
    });
    let Some((key, mut item)) = found else {
        return Ok(());
    };
    // Only record activity once a day.
    let last_used = item
        .get(&Key::from_bytes(b"last_used".to_vec()))
        .map_or(0, Value::to_int);
    if last_used + 86_400 > now {
        return Ok(());
    }
    put(&mut item, "last_used", Value::Int(now));
    put(
        &mut item,
        "last_ip",
        ctx.request_ip
            .clone()
            .map_or(Value::Null, |ip| Value::String(ip.into_bytes())),
    );
    passwords.insert(key, Value::Array(item));
    wprs_model::meta::update(
        ctx,
        wprs_model::meta::MetaType::User,
        u64::try_from(user_id).unwrap_or(0),
        APP_PASSWORDS_KEY,
        Value::Array(passwords),
    )?;
    Ok(())
}

/// `wp_authenticate_application_password( $input_user, $username, $password )`.
pub(crate) fn wp_authenticate_application_password(
    ctx: &mut Ctx,
    user: &UserArg,
    username: &[u8],
    password: &[u8],
) -> Result<Value> {
    if let UserArg::User(_) = user {
        return Ok(user.value());
    }
    // WP_Application_Passwords::is_in_use() on a single site.
    if !wprs_options::get(ctx, "using_application_passwords", None)?.to_bool() {
        return Ok(user.value());
    }
    // REST_REQUEST and XMLRPC_REQUEST are not defined here.
    let is_api_request = wprs_hooks::apply_filters(
        ctx,
        "application_password_is_api_request",
        Value::Bool(false),
        &[],
    )
    .to_bool();
    if !is_api_request {
        return Ok(user.value());
    }
    let mut found = user_row(ctx, "user_login", username)?;
    let is_email = wprs_formatting::email::is_email(ctx, username) != Value::Bool(false);
    if found.is_none() && is_email {
        found = user_row(ctx, "user_email", username)?;
    }
    let error = match &found {
        None if is_email => Some((
            "invalid_email",
            b"<strong>Error:</strong> Unknown email address. Check again or try your username."
                .to_vec(),
        )),
        None => Some((
            "invalid_username",
            b"<strong>Error:</strong> Unknown username. Check again or try your email address."
                .to_vec(),
        )),
        Some(_) if !wp_is_application_passwords_available(ctx).to_bool() => Some((
            "application_passwords_disabled",
            b"Application passwords are not available.".to_vec(),
        )),
        Some(_) => {
            // wp_is_application_passwords_available_for_user( $user ).
            let available = wp_is_application_passwords_available(ctx).to_bool()
                && wprs_hooks::apply_filters(
                    ctx,
                    "wp_is_application_passwords_available_for_user",
                    Value::Bool(true),
                    &[],
                )
                .to_bool();
            (!available).then(|| {
                (
                    "application_passwords_disabled_for_user",
                    b"Application passwords are not available for your account. Please contact the site administrator for assistance.".to_vec(),
                )
            })
        }
    };
    if let Some((code, message)) = error {
        let error = error_value(&[(code, message)]);
        fire_failed_authentication(ctx, &error);
        return Ok(error);
    }
    let Some((id, _)) = found else {
        return Ok(user.value());
    };
    // Strip everything non-alphanumeric: passwords may be shown in groups.
    let password: Vec<u8> = password
        .iter()
        .copied()
        .filter(u8::is_ascii_alphanumeric)
        .collect();
    let passwords = application_passwords(ctx, id)?;
    for (_, item) in passwords.iter() {
        let Value::Array(item) = item else {
            continue;
        };
        let hash = item
            .get(&Key::from_bytes(b"password".to_vec()))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        if !check_application_password(&password, &hash) {
            continue;
        }
        let mut props = PhpArray::new();
        put(&mut props, "ID", Value::Int(id));
        let user_object = Value::Object {
            class: "WP_User".into(),
            properties: props,
        };
        wprs_hooks::do_action(
            ctx,
            "wp_authenticate_application_password_errors",
            &[
                error_value(&[]),
                user_object.clone(),
                Value::Array(item.clone()),
                text(&password),
            ],
        );
        let uuid = item
            .get(&Key::from_bytes(b"uuid".to_vec()))
            .cloned()
            .unwrap_or(Value::Null);
        record_application_password_usage(ctx, id, &uuid)?;
        wprs_hooks::do_action(
            ctx,
            "application_password_did_authenticate",
            &[user_object, Value::Array(item.clone())],
        );
        return Ok(user_value(id));
    }
    let error = error_value(&[(
        "incorrect_password",
        b"The provided password is an invalid application password.".to_vec(),
    )]);
    fire_failed_authentication(ctx, &error);
    Ok(error)
}

/// `wp_validate_application_password( $input_user )`: the user ID it
/// authenticates, otherwise `$input_user`.
pub(crate) fn wp_validate_application_password(
    ctx: &mut Ctx,
    input_user: Value,
    auth_user: Option<&[u8]>,
    auth_pw: Option<&[u8]>,
) -> Result<Value> {
    // Don't authenticate twice.
    if input_user.to_bool() {
        return Ok(input_user);
    }
    if !wp_is_application_passwords_available(ctx).to_bool() {
        return Ok(input_user);
    }
    // Both PHP_AUTH_USER and PHP_AUTH_PW must be set.
    let (Some(username), Some(password)) = (auth_user, auth_pw) else {
        return Ok(input_user);
    };
    let authenticated =
        wp_authenticate_application_password(ctx, &UserArg::None, username, password)?;
    if let Value::Array(map) = &authenticated
        && map.get(&Key::from_bytes(b"class".to_vec())) == Some(&text(b"WP_User"))
        && let Some(id) = map.get(&Key::from_bytes(b"id".to_vec()))
    {
        return Ok(id.clone());
    }
    Ok(input_user)
}

/// `wp_authenticate_cookie( $user, $username, $password )`; `cookie` is the
/// request's `AUTH_COOKIE` value (the cookie `wp_validate_auth_cookie()` reads).
pub(crate) fn wp_authenticate_cookie(
    ctx: &mut Ctx,
    user: &UserArg,
    username: &[u8],
    password: &[u8],
    cookie: &[u8],
) -> Result<Value> {
    if let UserArg::User(_) = user {
        return Ok(user.value());
    }
    if empty(username) && empty(password) {
        let valid = wprs_auth::cookie::wp_validate_auth_cookie(ctx, cookie, "auth", false)
            .map_err(|e| format!("{e:?}"))?;
        if let Some(id) = valid {
            return Ok(user_value(i64::try_from(id).unwrap_or(0)));
        }
        if !empty(cookie) {
            return Ok(error_value(&[(
                "expired_session",
                b"Please log in again.".to_vec(),
            )]));
        }
    }
    Ok(user.value())
}

/// `wp_authenticate_spam_check( $user )` on a single site: the user unchanged.
pub(crate) fn wp_authenticate_spam_check(user: &UserArg) -> Value {
    user.value()
}

/// `wp_is_application_passwords_supported()`: `is_ssl() || 'local' === wp_get_environment_type()`.
pub(crate) fn wp_is_application_passwords_supported() -> bool {
    // The harness serves over plain HTTP in the `production` environment.
    false
}

/// `wp_is_application_passwords_available()`.
pub(crate) fn wp_is_application_passwords_available(ctx: &mut Ctx) -> Value {
    wprs_hooks::apply_filters(
        ctx,
        "wp_is_application_passwords_available",
        Value::Bool(wp_is_application_passwords_supported()),
        &[],
    )
}

/// `sanitize_user_field( $field, $value, $user_id, $context )`.
pub(crate) fn sanitize_user_field(
    ctx: &mut Ctx,
    field: &[u8],
    value: Value,
    user_id: &Value,
    context: &[u8],
) -> Result<Value> {
    use wprs_formatting::escaping::{esc_attr_value, esc_html_value, esc_js};
    let is_int = field == b"ID";
    let mut value = value;
    if is_int {
        value = Value::Int(value.to_int());
    }
    if context == b"raw" {
        return Ok(value);
    }
    if !matches!(
        value,
        Value::String(_) | Value::Int(_) | Value::Float(_) | Value::Bool(_)
    ) || matches!(&value, Value::Bool(_))
    {
        return Ok(value);
    }
    let field_str = String::from_utf8_lossy(field).into_owned();
    let prefixed = field.windows(5).any(|w| w == b"user_");
    let id_arg = std::slice::from_ref(user_id);
    if context == b"edit" {
        let hook = if prefixed {
            format!("edit_{field_str}")
        } else {
            format!("edit_user_{field_str}")
        };
        value = wprs_hooks::apply_filters(ctx, &hook, value, id_arg);
        value = if field == b"description" {
            esc_html_value(ctx, value)
        } else {
            esc_attr_value(ctx, value)
        }
        .map_err(|e| format!("{e}"))?;
    } else if context == b"db" {
        let hook = if prefixed {
            format!("pre_{field_str}")
        } else {
            format!("pre_user_{field_str}")
        };
        value = wprs_hooks::apply_filters(ctx, &hook, value, &[]);
    } else {
        let hook = if prefixed {
            field_str.clone()
        } else {
            format!("user_{field_str}")
        };
        value = wprs_hooks::apply_filters(ctx, &hook, value, &[user_id.clone(), text(context)]);
    }
    if field == b"user_url" {
        value = wprs_formatting::url::esc_url(ctx, value, Value::Null, text(b"display"))
            .map_err(|e| format!("{e}"))?;
    }
    if context == b"attribute" {
        value = esc_attr_value(ctx, value).map_err(|e| format!("{e}"))?;
    } else if context == b"js" {
        value = esc_js(ctx, &value.to_string_bytes()).map_err(|e| format!("{e}"))?;
    }
    if is_int {
        value = Value::Int(value.to_int());
    }
    Ok(value)
}

/// The globals `setup_userdata( $for_user_id )` sets.
pub(crate) fn setup_userdata(ctx: &mut Ctx, for_user_id: i64) -> Result<Value> {
    use wprs_query::QueryContext;
    let mut out = PhpArray::new();
    let mut put = |k: &str, v: Value| out.insert(Key::from_bytes(k.as_bytes().to_vec()), v);
    let prefix = ctx.table_prefix();
    let id = if for_user_id == 0 { 0 } else { for_user_id };
    let rows = if id == 0 {
        Vec::new()
    } else {
        ctx.query_rows(&format!(
            "SELECT * FROM {prefix}users WHERE ID = {id} LIMIT 1"
        ))?
    };
    let Some(row) = rows.into_iter().next() else {
        put("user_ID", Value::Int(0));
        put("user_level", Value::Int(0));
        put("userdata", Value::Null);
        put("user_login", text(b""));
        put("user_email", text(b""));
        put("user_url", text(b""));
        put("user_identity", text(b""));
        return Ok(Value::Array(out));
    };
    let field = |name: &str| {
        row.iter()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let level = ctx
        .query_column(&format!(
            "SELECT meta_value FROM {prefix}usermeta WHERE user_id = {id} AND meta_key = '{prefix}user_level' ORDER BY umeta_id ASC LIMIT 1"
        ))?
        .into_iter()
        .next()
        .map_or(0, |v| Value::String(v).to_int());
    put("user_ID", Value::Int(Value::String(field("ID")).to_int()));
    put("user_level", Value::Int(level));
    put("userdata", Value::Int(Value::String(field("ID")).to_int()));
    put("user_login", Value::String(field("user_login")));
    put("user_email", Value::String(field("user_email")));
    put("user_url", Value::String(field("user_url")));
    put("user_identity", Value::String(field("display_name")));
    Ok(Value::Array(out))
}

/// `wp_get_all_sessions()` for the given current user.
pub(crate) fn wp_get_all_sessions(ctx: &mut Ctx, user_id: i64) -> Result<Value> {
    let sessions = wprs_auth::sessions::get_sessions(ctx, u64::try_from(user_id).unwrap_or(0))
        .map_err(|e| format!("{e:?}"))?;
    let mut list = PhpArray::new();
    for (i, (_, session)) in sessions.iter().enumerate() {
        list.insert(Key::Int(i as i64), session.clone());
    }
    Ok(Value::Array(list))
}

/// `wp_destroy_current_session()`: the session of the logged-in cookie's token.
pub(crate) fn wp_destroy_current_session(ctx: &mut Ctx, user_id: i64, token: &[u8]) -> Result<()> {
    if token.is_empty() || token == b"0" {
        return Ok(());
    }
    wprs_auth::sessions::destroy(ctx, u64::try_from(user_id).unwrap_or(0), token)
        .map_err(|e| format!("{e:?}").into())
}

/// `wp_destroy_all_sessions()`.
pub(crate) fn wp_destroy_all_sessions(ctx: &mut Ctx, user_id: i64) -> Result<()> {
    wprs_auth::sessions::destroy_all(ctx, u64::try_from(user_id).unwrap_or(0))
        .map_err(|e| format!("{e:?}").into())
}

/// `wp_destroy_other_sessions()`: every session but the cookie token's, or all
/// of them when that session no longer exists.
pub(crate) fn wp_destroy_other_sessions(ctx: &mut Ctx, user_id: i64, token: &[u8]) -> Result<()> {
    use wprs_auth::sessions::SessionWriter;
    if token.is_empty() || token == b"0" {
        return Ok(());
    }
    let uid = u64::try_from(user_id).unwrap_or(0);
    let verifier = wprs_auth::cookie::sha256_hex(token);
    let sessions = wprs_auth::sessions::get_sessions(ctx, uid).map_err(|e| format!("{e:?}"))?;
    let key = Key::from_bytes(verifier.into_bytes());
    match sessions.get(&key) {
        Some(session) => {
            let mut kept = PhpArray::new();
            kept.insert(key, session.clone());
            ctx.save_sessions(uid, Value::Array(kept))
                .map_err(|e| format!("{e:?}").into())
        }
        None => wp_destroy_all_sessions(ctx, user_id),
    }
}

fn invalid_key() -> Value {
    error_value(&[("invalid_key", b"Invalid key.".to_vec())])
}

/// `check_password_reset_key( $key, $login )`: a user is `{ class: WP_User, id }`.
pub(crate) fn check_password_reset_key(ctx: &mut Ctx, key: &[u8], login: &[u8]) -> Result<Value> {
    use wprs_query::QueryContext;
    let key: Vec<u8> = key
        .iter()
        .copied()
        .filter(u8::is_ascii_alphanumeric)
        .collect();
    if key.is_empty() || key == b"0" || login.is_empty() || login == b"0" {
        return Ok(invalid_key());
    }
    let prefix = ctx.table_prefix();
    let quoted = format!(
        "'{}'",
        String::from_utf8_lossy(&wprs_db::esc_sql(
            String::from_utf8_lossy(login).trim().as_bytes()
        ))
    );
    let rows = ctx.query_rows(&format!(
        "SELECT ID, user_activation_key FROM {prefix}users WHERE user_login = {quoted} LIMIT 1"
    ))?;
    let Some(row) = rows.into_iter().next() else {
        return Ok(invalid_key());
    };
    let field = |name: &str| {
        row.iter()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let id = Value::String(field("ID")).to_int();
    let stored = field("user_activation_key");
    let duration =
        wprs_hooks::apply_filters(ctx, "password_reset_expiration", Value::Int(86400), &[])
            .to_int();
    let (pass_key, expiration): (Vec<u8>, Option<i64>) =
        match stored.iter().position(|b| *b == b':') {
            Some(at) => {
                let requested = Value::String(stored[..at].to_vec()).to_int();
                (stored[at + 1..].to_vec(), Some(requested + duration))
            }
            None => (stored.clone(), None),
        };
    if pass_key.is_empty() || pass_key == b"0" {
        return Ok(invalid_key());
    }
    let correct = wprs_auth::fast_hash::wp_verify_fast_hash(&key, &pass_key).unwrap_or(false);
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let live = expiration.filter(|e| *e != 0);
    if correct && let Some(expiry) = live {
        return Ok(if now < expiry {
            user_value(id)
        } else {
            error_value(&[("expired_key", b"Invalid key.".to_vec())])
        });
    }
    if wprs_auth::cookie::constant_time_eq(&stored, &key) || (correct && live.is_none()) {
        let expired = error_value(&[("expired_key", b"Invalid key.".to_vec())]);
        return Ok(wprs_hooks::apply_filters(
            ctx,
            "password_reset_key_expired",
            expired,
            &[Value::Int(id)],
        ));
    }
    Ok(invalid_key())
}

/// `get_password_reset_key( $user )` for a user ID; returns the key or a WP_Error.
pub(crate) fn get_password_reset_key(ctx: &mut Ctx, user_id: i64) -> Result<Value> {
    let exists = wprs_auth::capabilities::get_userdata(ctx, &Value::Int(user_id))
        .map_err(|_| "user lookup")?
        .is_some();
    if !exists {
        return Ok(error_value(&[(
            "invalidcombo",
            b"<strong>Error:</strong> There is no account with that username or email address."
                .to_vec(),
        )]));
    }
    let allowed =
        wprs_rest::user_api::wp_is_password_reset_allowed_for_user(ctx, &Value::Int(user_id))
            .map_err(|_| "allowed")?;
    if !allowed.to_bool() {
        return Ok(error_value(&[(
            "no_password_reset",
            b"Password reset is not allowed for this user".to_vec(),
        )]));
    }
    let key = wprs_auth::pluggable::generate_password(20).map_err(|e| e.to_string())?;
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let hashed = [
        now.to_string().into_bytes(),
        b":".to_vec(),
        wprs_auth::fast_hash::wp_fast_hash(key.as_bytes()),
    ]
    .concat();
    // wp_update_user( [ 'ID' => ..., 'user_activation_key' => $hashed ] ).
    wprs_model::user::update_activation_key(ctx, u64::try_from(user_id).unwrap_or(0), &hashed)
        .map_err(|e| e.to_string())?;
    Ok(Value::String(key.into_bytes()))
}

/// `reset_password( $user, $new_pass )`: wp_set_password() and the nag meta.
pub(crate) fn reset_password(ctx: &mut Ctx, user_id: i64, new_pass: &[u8]) -> Result<()> {
    use wprs_db::Field;
    use wprs_model::RowContext;
    let mut props = PhpArray::new();
    put(&mut props, "ID", Value::Int(user_id));
    let user_obj = Value::Object {
        class: "WP_User".into(),
        properties: props,
    };
    wprs_hooks::do_action(ctx, "password_reset", &[user_obj.clone(), text(new_pass)]);
    let hash = wprs_auth::pluggable::hash_password(new_pass).map_err(|e| e.to_string())?;
    ctx.update_rows(
        "users",
        &[
            ("user_pass", Field::Text(hash)),
            ("user_activation_key", Field::text(b"")),
        ],
        &[("ID", Field::Int(user_id))],
    )
    .map_err(|e| e.to_string())?;
    wprs_model::meta::update_value(
        ctx,
        wprs_model::meta::MetaType::User,
        u64::try_from(user_id).unwrap_or(0),
        b"default_password_nag",
        Value::Bool(false),
    )
    .map_err(|e| e.to_string())?;
    wprs_hooks::do_action(ctx, "after_password_reset", &[user_obj, text(new_pass)]);
    Ok(())
}

/// A WP_Error in the post-api harness transport (`__class`, `errors`, `error_data`).
pub(crate) fn wp_error_value(code: &str, message: &[u8]) -> Value {
    let Value::Array(plain) = error_value(&[(code, message.to_vec())]) else {
        return Value::Null;
    };
    let mut out = PhpArray::new();
    put(&mut out, "__class", text(b"WP_Error"));
    put(
        &mut out,
        "errors",
        plain
            .get(&Key::from_bytes(b"errors".to_vec()))
            .cloned()
            .unwrap_or(Value::Null),
    );
    put(&mut out, "error_data", Value::Array(PhpArray::new()));
    Value::Array(out)
}

/// `wp_validate_user_request_key( $request_id, $key )` for an existing request:
/// `true` or a WP_Error.
pub(crate) fn wp_validate_user_request_key(
    ctx: &mut Ctx,
    request_id: i64,
    key: &[u8],
) -> Result<Value> {
    use wprs_query::QueryContext;
    let request_id = request_id.abs();
    let prefix = ctx.table_prefix();
    let rows = ctx.query_rows(&format!(
        "SELECT post_status, post_modified_gmt, post_password FROM {prefix}posts WHERE ID = {request_id} AND post_type = 'user_request' LIMIT 1"
    ))?;
    let Some(row) = rows.into_iter().next() else {
        return Ok(error_value(&[(
            "invalid_request",
            b"Invalid personal data request.".to_vec(),
        )]));
    };
    let field = |name: &str| {
        row.iter()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let saved_key = field("post_password");
    let modified = strtotime_utc(&field("post_modified_gmt")).unwrap_or(0);
    if saved_key.is_empty() || saved_key == b"0" || modified == 0 {
        return Ok(error_value(&[(
            "invalid_request",
            b"Invalid personal data request.".to_vec(),
        )]));
    }
    let status = field("post_status");
    if status != b"request-pending" && status != b"request-failed" {
        return Ok(error_value(&[(
            "expired_request",
            b"This personal data request has expired.".to_vec(),
        )]));
    }
    if key.is_empty() || key == b"0" {
        return Ok(error_value(&[(
            "missing_key",
            b"The confirmation key is missing from this personal data request.".to_vec(),
        )]));
    }
    let duration =
        wprs_hooks::apply_filters(ctx, "user_request_key_expiration", Value::Int(86400), &[])
            .to_int();
    let expiry = modified + duration;
    if !wprs_auth::fast_hash::wp_verify_fast_hash(key, &saved_key).unwrap_or(false) {
        return Ok(error_value(&[(
            "invalid_key",
            b"The confirmation key is invalid for this personal data request.".to_vec(),
        )]));
    }
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    if expiry == 0 || now > expiry {
        return Ok(error_value(&[(
            "expired_key",
            b"The confirmation key has expired for this personal data request.".to_vec(),
        )]));
    }
    Ok(Value::Bool(true))
}

/// `strtotime( 'Y-m-d H:i:s' )` in UTC, including PHP's rollover of a zero month or day.
fn strtotime_utc(text: &[u8]) -> Option<i64> {
    let s = std::str::from_utf8(text).ok()?;
    let (date, time) = s.split_once(' ')?;
    let mut d = date.split('-');
    let (y, m, day): (i64, i64, i64) = (
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
    );
    let mut t = time.split(':');
    let (h, mi, sec): (i64, i64, i64) = (
        t.next()?.parse().ok()?,
        t.next()?.parse().ok()?,
        t.next()?.parse().ok()?,
    );
    let months = y * 12 + (m - 1);
    let (year, month) = (months.div_euclid(12), months.rem_euclid(12) + 1);
    // days from civil (Howard Hinnant)
    let yy = if month <= 2 { year - 1 } else { year };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468 + (day - 1);
    Some(days * 86400 + h * 3600 + mi * 60 + sec)
}

/// `wp_generate_user_request_key( $request_id )`: the key; the post becomes
/// `request-pending` with the key's fast hash as its password.
pub(crate) fn wp_generate_user_request_key(ctx: &mut Ctx, request_id: i64) -> Result<Value> {
    use wprs_db::Field;
    use wprs_model::RowContext;
    let key = wprs_auth::pluggable::generate_password(20).map_err(|e| e.to_string())?;
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let local = wprs_theme::date::current_time_mysql(ctx, false).map_err(|_| "time")?;
    ctx.update_rows(
        "posts",
        &[
            ("post_status", Field::text(b"request-pending")),
            (
                "post_password",
                Field::Text(wprs_auth::fast_hash::wp_fast_hash(key.as_bytes())),
            ),
            ("post_modified", Field::text(local.as_bytes())),
            (
                "post_modified_gmt",
                Field::text(wprs_php::date::gmdate_mysql(now).as_bytes()),
            ),
        ],
        &[("ID", Field::Int(request_id))],
    )
    .map_err(|e| e.to_string())?;
    wprs_query::cache::clean_post_cache(ctx, &[request_id]);
    Ok(Value::String(key.into_bytes()))
}

/// `wp-includes/user.php::wp_signon( $credentials, $secure_cookie )` (with
/// `send_auth_cookies` false so CLI tests skip HTTP cookie headers).
pub(crate) fn wp_signon(
    ctx: &mut Ctx,
    credentials: &PhpArray,
    secure_cookie: Value,
) -> Result<Value> {
    let get = |name: &str| {
        credentials
            .get(&Key::from_bytes(name.as_bytes().to_vec()))
            .cloned()
    };
    let user_login = get("user_login")
        .map(|v| v.to_string_bytes())
        .unwrap_or_default();
    let user_password = get("user_password")
        .map(|v| v.to_string_bytes())
        .unwrap_or_default();
    let remember = get("remember").is_some_and(|v| v.to_bool());
    let mut creds = PhpArray::new();
    creds.insert(Key::from_bytes(b"user_login".to_vec()), text(&user_login));
    creds.insert(
        Key::from_bytes(b"user_password".to_vec()),
        text(&user_password),
    );
    creds.insert(Key::from_bytes(b"remember".to_vec()), Value::Bool(remember));
    let secure_default = match secure_cookie {
        Value::String(ref s) if s.is_empty() => false,
        Value::Null => false,
        other => other.to_bool(),
    };
    let _secure = wprs_hooks::apply_filters(
        ctx,
        "secure_signon_cookie",
        Value::Bool(secure_default),
        &[Value::Array(creds)],
    )
    .to_bool();
    wprs_hooks::do_action(
        ctx,
        "wp_authenticate",
        &[text(&user_login), text(&user_password)],
    );
    let mut result =
        wp_authenticate_username_password(ctx, &UserArg::None, &user_login, &user_password)?;
    let is_class = |v: &Value, expected: &[u8]| matches!(v, Value::Array(a) if a.get(&Key::from_bytes(b"class".to_vec())).is_some_and(|c| c.to_string_bytes() == expected));
    if is_class(&result, b"WP_Error") {
        let email_try = wp_authenticate_email_password(
            ctx,
            &UserArg::Error(Vec::new()),
            &user_login,
            &user_password,
        )?;
        if is_class(&email_try, b"WP_User") {
            result = email_try;
        }
    }
    if let Value::Array(ref props) = result
        && is_class(&result, b"WP_User")
    {
        let uid = props
            .get(&Key::from_bytes(b"id".to_vec()))
            .map(Value::to_int)
            .unwrap_or(0);
        if uid > 0 {
            let ttl_default = if remember { 14 * 86_400 } else { 2 * 86_400 };
            let ttl = wprs_hooks::apply_filters(
                ctx,
                "auth_cookie_expiration",
                Value::Int(ttl_default),
                &[Value::Int(uid), Value::Bool(remember)],
            )
            .to_int();
            let expiration = wprs_auth::cookie::AuthContext::now(ctx) + ttl;
            let _ = wprs_auth::sessions::create(ctx, uid as u64, expiration, None, None)
                .map_err(|e| -> Box<dyn std::error::Error> { format!("{e:?}").into() })?;
            let p = wprs_query::QueryContext::table_prefix(ctx);
            let login_name = wprs_query::QueryContext::query_column(
                ctx,
                &format!("SELECT user_login FROM {p}users WHERE ID = {uid} LIMIT 1"),
            )?
            .into_iter()
            .next()
            .unwrap_or_else(|| user_login.clone());
            wprs_hooks::do_action(ctx, "wp_login", &[text(&login_name), result.clone()]);
        }
    }
    Ok(result)
}
