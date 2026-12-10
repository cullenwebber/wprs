//! WP_REST_Users_Controller::update_item_permissions_check and update_item
//! for `/wp/v2/users/<id>`, with the password and email change notices of
//! wp_update_user(), including the auth-cookie refresh after a password change of
//! the signed-in user. Deleting preferences stays unsupported.
use crate::users_create::{error_response, format_error, role_values};
use crate::{
    Matched, Outcome, RestContext, RestError, RestErrorResponse, require_unhooked, text,
    unsupported,
};
use wprs_mail::notify::{Quotes, wp_specialchars_decode};
use wprs_model::user::{UserUpdate, add_role, email_exists, update_user};
use wprs_model::{Field, ModelError};
use wprs_php::{Key, PhpArray, Value};

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn user_id(matched: &Matched) -> i64 {
    Value::String(matched.param("id").unwrap_or_default().to_vec()).to_int()
}

fn nonempty_roles(args: &PhpArray) -> bool {
    match args.get(&key("roles")) {
        Some(value) => role_values(value).is_some_and(|roles| !roles.is_empty()),
        None => false,
    }
}

pub(crate) fn permission<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    args: &PhpArray,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    permission_for(ctx, user_id(matched), args)
}

/// update_item_permissions_check for a user id (users/me passes the current user).
pub(crate) fn permission_for<C: RestContext>(
    ctx: &mut C,
    id: i64,
    args: &PhpArray,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if !crate::users::user_exists(ctx, id)? {
        return Ok(Err(RestErrorResponse {
            code: "rest_user_invalid_id",
            message: "Invalid user ID.",
            status: 404,
        }));
    }
    if nonempty_roles(args) {
        if !crate::can(ctx, b"promote_user", &[Value::Int(id)])? {
            return Ok(Err(RestErrorResponse {
                code: "rest_cannot_edit_roles",
                message: "Sorry, you are not allowed to edit roles of this user.",
                status: crate::auth_required_code(ctx),
            }));
        }
        // Only 'id' and 'roles' (rest_route counts) need just promote_user.
        let mut params: Vec<&[u8]> = vec![b"id"];
        for (name, _) in args.iter() {
            match name {
                Key::String(name) if name.as_slice() != b"id" => params.push(name),
                Key::String(_) => {}
                Key::Int(_) => params.push(b""),
            }
        }
        params.sort();
        if params == [b"id".as_slice(), b"roles".as_slice()] {
            return Ok(Ok(()));
        }
    }
    if crate::can(ctx, b"edit_user", &[Value::Int(id)])? {
        Ok(Ok(()))
    } else {
        Ok(Err(RestErrorResponse {
            code: "rest_cannot_edit",
            message: "Sorry, you are not allowed to edit this user.",
            status: crate::auth_required_code(ctx),
        }))
    }
}

fn stored<C: RestContext>(ctx: &mut C, id: i64, column: &str) -> Result<Vec<u8>, RestError> {
    ctx.select_column("users", column, &[("ID", Field::Int(id))], "ID")
        .map_err(format_error)?
        .into_iter()
        .next()
        .ok_or(RestError::Database)
}

fn failure(status: u16, code: &str, message: &str) -> Outcome {
    Ok(Ok(error_response(
        status,
        code,
        message,
        vec![("status", Value::Int(i64::from(status)))],
    )))
}

pub(crate) fn update<C: RestContext>(ctx: &mut C, matched: &Matched, args: &PhpArray) -> Outcome {
    update_for(ctx, user_id(matched), args)
}

/// update_item for a user id (users/me passes the current user).
pub(crate) fn update_for<C: RestContext>(ctx: &mut C, id: i64, args: &PhpArray) -> Outcome {
    let field = |name: &str| match args.get(&key(name)) {
        Some(Value::String(value)) => Some(value.as_slice()),
        _ => None,
    };
    let login = stored(ctx, id, "user_login")?;
    let nicename = stored(ctx, id, "user_nicename")?;
    let email = stored(ctx, id, "user_email")?;

    if let Some(new_email) = field("email")
        && let Some(owner) = email_exists(ctx, new_email).map_err(format_error)?
        && owner as i64 != id
    {
        return failure(400, "rest_user_invalid_email", "Invalid email address.");
    }
    if let Some(username) = field("username")
        && text(username).to_bool()
        && username != login.as_slice()
    {
        return failure(
            400,
            "rest_user_invalid_argument",
            "Username is not editable.",
        );
    }
    if let Some(slug) = field("slug")
        && text(slug).to_bool()
        && slug != nicename.as_slice()
        && !ctx
            .select_column("users", "ID", &[("user_nicename", Field::text(slug))], "ID")
            .map_err(format_error)?
            .is_empty()
    {
        return failure(400, "rest_user_invalid_slug", "Invalid slug.");
    }

    let roles = match args.get(&key("roles")) {
        Some(Value::Array(roles)) => Some(roles),
        _ => None,
    };
    let mut assigned_roles = Vec::new();
    if let Some(roles) = roles {
        let current = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) as i64;
        for (_, value) in roles.iter() {
            let Value::String(role) = value else {
                return unsupported("non-string sanitized role");
            };
            let Some(caps) = wprs_auth::roles::capabilities(ctx, role)? else {
                return failure(
                    400,
                    "rest_user_invalid_role",
                    &format!("The role {} does not exist.", String::from_utf8_lossy(role)),
                );
            };
            if current == id && !caps.get(&key("edit_users")).is_some_and(Value::to_bool) {
                return failure(
                    crate::auth_required_code(ctx),
                    "rest_user_invalid_role",
                    "Sorry, you are not allowed to give users that role.",
                );
            }
            require_unhooked(ctx, "editable_roles")?;
            assigned_roles.push(role.clone());
        }
    }

    let password = match args.get(&key("password")) {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if value.is_empty() => None,
        Some(Value::String(value)) => Some(wprs_formatting::comment::addslashes(value)),
        Some(_) => return unsupported("non-string REST user password"),
    };
    let current = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) as i64;
    let email_changed = field("email").is_some_and(|new_email| new_email != email.as_slice());
    let notices = prepare_notices(
        ctx,
        id,
        &login,
        &email,
        password.is_some(),
        email_changed,
        field("locale"),
    )?;
    for hook in [
        "rest_pre_insert_user",
        "rest_insert_user",
        "rest_after_insert_user",
        "rest_prepare_user",
        "profile_update",
    ] {
        require_unhooked(ctx, hook)?;
    }

    let update = UserUpdate {
        display_name: field("name"),
        first_name: field("first_name"),
        last_name: field("last_name"),
        nickname: field("nickname"),
        description: field("description"),
        url: field("url"),
        locale: field("locale"),
        password: password.as_deref(),
        nicename: field("slug"),
        email: field("email"),
        clear_roles: !assigned_roles.is_empty(),
        ..UserUpdate::default()
    };
    match update_user(ctx, id as u64, &update) {
        Ok(()) => {}
        Err(ModelError::Invalid(code, message)) => {
            return Ok(Ok(error_response(500, code, message, Vec::new())));
        }
        Err(error) => return Err(format_error(error)),
    }
    send_notices(ctx, notices, field("email"))?;
    for role in assigned_roles {
        add_role(ctx, id as u64, &role).map_err(format_error)?;
    }
    let mut response = match crate::users::write_persisted_preferences(ctx, id, args)? {
        Some(error) => error,
        None => {
            let prefix = ctx.table_prefix();
            let user = ctx
                .query_rows(&format!(
                    "SELECT * FROM {prefix}users WHERE ID = {id} LIMIT 1"
                ))?
                .into_iter()
                .next()
                .ok_or(RestError::Database)?;
            crate::users::prepare_item_edit(ctx, &user)?
        }
    };
    // wp_update_user(): a changed password of the signed-in user re-issues
    // their auth cookies.
    if password.is_some() && current == id {
        let cookies = crate::auth_cookies::refresh(ctx, id as u64)?;
        if !cookies.is_empty() {
            response.header("Set-Cookie", cookies.join("\n"), true);
        }
    }
    Ok(Ok(response))
}

/// What the notices of wp_update_user() need, read before the update.
struct Notices {
    password: bool,
    email: bool,
    login: Vec<u8>,
    old_email: Vec<u8>,
}

fn needs_slashes(value: &[u8]) -> bool {
    value
        .iter()
        .any(|byte| matches!(byte, b'\\' | b'\'' | b'"' | 0))
}

fn prepare_notices<C: RestContext>(
    ctx: &mut C,
    id: i64,
    login: &[u8],
    old_email: &[u8],
    password: bool,
    email: bool,
    new_locale: Option<&[u8]>,
) -> Result<Option<Notices>, RestError> {
    if password || email {
        for hook in [
            "wp_set_password",
            "wp_update_user",
            "send_password_change_email",
            "send_email_change_email",
            "password_change_email",
            "email_change_email",
        ] {
            require_unhooked(ctx, hook)?;
        }
    }
    if !password && !email {
        return Ok(None);
    }
    // The notices are built from wp_slash()ed user data.
    if needs_slashes(login) || needs_slashes(old_email) {
        return unsupported("password and email notices for slash-sensitive user data");
    }
    // switch_to_user_locale(): the notices are in the user's locale.
    let user_locale = match new_locale {
        Some(locale) => locale.to_vec(),
        None => meta_locale(ctx, id)?,
    };
    let site_locale = wprs_options::get(ctx, "WPLANG", None)?;
    let site_translated = site_locale.to_bool() && site_locale != Value::String(b"en_US".to_vec());
    if !matches!(user_locale.as_slice(), b"" | b"en_US") || site_translated {
        return unsupported("translated password and email notices");
    }
    Ok(Some(Notices {
        password,
        email,
        login: login.to_vec(),
        old_email: old_email.to_vec(),
    }))
}

fn meta_locale<C: RestContext>(ctx: &mut C, id: i64) -> Result<Vec<u8>, RestError> {
    let prefix = ctx.table_prefix();
    let rows = ctx.query_rows(&format!(
        "SELECT meta_value FROM {prefix}usermeta WHERE user_id = {id} AND meta_key = 'locale' ORDER BY umeta_id LIMIT 1"
    ))?;
    Ok(rows
        .first()
        .and_then(|row| wprs_query::wp_query::post_field(row, "meta_value"))
        .unwrap_or_default()
        .to_vec())
}

fn mail_error(error: wprs_mail::MailError) -> RestError {
    match error {
        wprs_mail::MailError::Unsupported(what) => RestError::Unsupported(what.to_string()),
        wprs_mail::MailError::Context(_) => RestError::Database,
    }
}

fn replace_all(message: Vec<u8>, pairs: &[(&[u8], &[u8])]) -> Vec<u8> {
    pairs.iter().fold(message, |message, (from, to)| {
        wprs_media::filename::str_replace(&message, from, to)
    })
}

/// The password change and email change notices of wp_update_user(), both
/// addressed to the old email.
fn send_notices<C: RestContext>(
    ctx: &mut C,
    notices: Option<Notices>,
    new_email: Option<&[u8]>,
) -> Result<(), RestError> {
    let Some(notices) = notices else {
        return Ok(());
    };
    let Value::String(blogname) = wprs_options::get(ctx, "blogname", None)? else {
        return unsupported("non-string blogname");
    };
    let blog_name = wp_specialchars_decode(&blogname, Quotes::Both);
    let Value::String(admin_email) = wprs_options::get(ctx, "admin_email", None)? else {
        return unsupported("non-string admin_email");
    };
    let home = wprs_feeds::links::home_url(ctx, b"", Value::Null)?;
    let send = |ctx: &mut C, subject: &[u8], message: Vec<u8>| {
        let subject = [b"[".as_slice(), &blog_name, subject].concat();
        wprs_mail::wp_mail(
            ctx,
            Value::String(notices.old_email.clone()),
            Value::String(subject),
            Value::String(message),
            Value::String(Vec::new()),
            Value::Array(PhpArray::new()),
        )
        .map(|_| ())
        .map_err(mail_error)
    };
    if notices.password {
        let message = replace_all(
            b"Hi ###USERNAME###,\n\nThis notice confirms that your password was changed on ###SITENAME###.\n\nIf you did not change your password, please contact the Site Administrator at\n###ADMIN_EMAIL###\n\nThis email has been sent to ###EMAIL###\n\nRegards,\nAll at ###SITENAME###\n###SITEURL###".to_vec(),
            &[
                (b"###USERNAME###", &notices.login),
                (b"###ADMIN_EMAIL###", &admin_email),
                (b"###EMAIL###", &notices.old_email),
                (b"###SITENAME###", &blog_name),
                (b"###SITEURL###", &home),
            ],
        );
        send(ctx, b"] Password Changed", message)?;
    }
    if notices.email {
        let new_email = new_email.unwrap_or_default();
        let message = replace_all(
            b"Hi ###USERNAME###,\n\nThis notice confirms that your email address on ###SITENAME### was changed to ###NEW_EMAIL###.\n\nIf you did not change your email, please contact the Site Administrator at\n###ADMIN_EMAIL###\n\nThis email has been sent to ###EMAIL###\n\nRegards,\nAll at ###SITENAME###\n###SITEURL###".to_vec(),
            &[
                (b"###USERNAME###", &notices.login),
                (b"###ADMIN_EMAIL###", &admin_email),
                (b"###NEW_EMAIL###", new_email),
                (b"###EMAIL###", &notices.old_email),
                (b"###SITENAME###", &blog_name),
                (b"###SITEURL###", &home),
            ],
        );
        send(ctx, b"] Email Changed", message)?;
    }
    Ok(())
}
