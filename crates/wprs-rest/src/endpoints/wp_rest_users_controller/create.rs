use crate::params::{Invalid, invalid_response};
use crate::{
    Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc, list,
    require_unhooked, text, unsupported,
};
use wprs_formatting::{email, slug, text as formatting, url};
use wprs_hooks::apply_filters;
use wprs_model::ModelError;
use wprs_model::user::{NewUser, add_role, insert_new_user};
use wprs_php::{Key, PhpArray, Value};

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

pub(crate) fn error_response(
    status: u16,
    code: &str,
    message: &str,
    data: Vec<(&str, Value)>,
) -> RestResponse {
    let mut response = RestResponse::new(assoc(vec![
        ("code", text(code.as_bytes())),
        ("message", text(message.as_bytes())),
        (
            "data",
            if data.is_empty() {
                Value::Null
            } else {
                assoc(data)
            },
        ),
    ]));
    response.status = status;
    response
}

fn invalid_type(name: &'static str, param: &str, expected: &str) -> Invalid {
    Invalid {
        name,
        code: "rest_invalid_type",
        message: format!("{param} is not of type {expected}."),
        data: assoc(vec![("param", text(param.as_bytes()))]),
    }
}

fn sanitizer_error(name: &'static str, code: &'static str, message: &str) -> Invalid {
    Invalid {
        name,
        code,
        message: message.into(),
        data: assoc(vec![("status", Value::Int(400))]),
    }
}

pub(crate) fn role_values(value: &Value) -> Option<Vec<Value>> {
    let scalar = match value {
        Value::String(bytes) => bytes.clone(),
        Value::Int(number) => number.to_string().into_bytes(),
        Value::Float(number) => number.to_string().into_bytes(),
        Value::Bool(true) => b"1".to_vec(),
        Value::Bool(false) | Value::Null => Vec::new(),
        Value::Array(array) if array.iter().all(|(key, _)| matches!(key, Key::Int(_))) => {
            return Some(array.iter().map(|(_, value)| value.clone()).collect());
        }
        _ => return None,
    };
    Some(
        scalar
            .split(|byte| byte.is_ascii_whitespace() || *byte == b',' || *byte == 0x0b)
            .filter(|role| !role.is_empty())
            .map(text)
            .collect(),
    )
}

fn check_username<C: RestContext>(
    ctx: &mut C,
    username: &[u8],
) -> Result<Option<Invalid>, RestError> {
    let sanitized = slug::sanitize_user::<_, std::convert::Infallible>(ctx, username, true)
        .map_err(format_error)?;
    let valid = sanitized == username && text(&sanitized).to_bool();
    if !apply_filters(
        ctx,
        "validate_username",
        Value::Bool(valid),
        &[text(username)],
    )
    .to_bool()
    {
        return Ok(Some(sanitizer_error(
            "username",
            "rest_user_invalid_username",
            "This username is invalid because it uses illegal characters. Please enter a valid username.",
        )));
    }
    let disallowed = apply_filters(ctx, "illegal_user_logins", list(Vec::new()), &[]);
    let illegal = match disallowed {
        Value::Array(names) => names.iter().any(
            |(_, name)| matches!(name, Value::String(name) if name.eq_ignore_ascii_case(username)),
        ),
        Value::String(name) => name.eq_ignore_ascii_case(username),
        _ => false,
    };
    Ok(illegal.then(|| {
        sanitizer_error(
            "username",
            "rest_user_invalid_username",
            "Sorry, that username is not allowed.",
        )
    }))
}

pub(crate) fn format_error(error: impl std::fmt::Display) -> RestError {
    RestError::Unsupported(error.to_string())
}

pub(crate) fn validate<C: RestContext>(
    ctx: &mut C,
    args: &PhpArray,
    required: bool,
) -> Result<Result<PhpArray, RestResponse>, RestError> {
    let missing: Vec<_> = ["username", "email", "password"]
        .into_iter()
        .filter(|name| required && matches!(args.get(&key(name)), None | Some(Value::Null)))
        .collect();
    if !missing.is_empty() {
        return Ok(Err(error_response(
            400,
            "rest_missing_callback_param",
            &format!("Missing parameter(s): {}", missing.join(", ")),
            vec![
                ("status", Value::Int(400)),
                (
                    "params",
                    list(
                        missing
                            .into_iter()
                            .map(|name| text(name.as_bytes()))
                            .collect(),
                    ),
                ),
            ],
        )));
    }

    let fields = [
        "username",
        "name",
        "first_name",
        "last_name",
        "email",
        "url",
        "description",
        "locale",
        "nickname",
        "slug",
        "roles",
        "password",
        "meta",
    ];
    let mut invalid = Vec::new();
    for name in fields {
        let Some(value) = args
            .get(&key(name))
            .filter(|value| !matches!(value, Value::Null))
        else {
            continue;
        };
        match (name, value) {
            ("roles", value) => match role_values(value) {
                Some(roles) => {
                    if let Some(index) = roles
                        .iter()
                        .position(|role| !matches!(role, Value::String(_)))
                    {
                        invalid.push(invalid_type(name, &format!("roles[{index}]"), "string"));
                    }
                }
                None => invalid.push(invalid_type(name, name, "array")),
            },
            ("meta", Value::Array(_)) => {}
            ("meta", _) => invalid.push(Invalid {
                name,
                code: "",
                message: "Invalid parameter.".into(),
                data: Value::Null,
            }),
            ("email", Value::String(email)) if !email::is_email(ctx, email).to_bool() => invalid
                .push(Invalid {
                    name,
                    code: "rest_invalid_email",
                    message: "Invalid email address.".into(),
                    data: Value::Null,
                }),
            ("locale", Value::String(locale)) if !matches!(locale.as_slice(), b"" | b"en_US") => {
                let mut choices = vec![Vec::new(), b"en_US".to_vec()];
                choices.extend(ctx.available_languages().map_err(RestError::Unsupported)?);
                if !choices.contains(locale) {
                    let choices = choices
                        .iter()
                        .map(|choice| String::from_utf8_lossy(choice))
                        .collect::<Vec<_>>();
                    let choices = crate::params::sprintf_l(
                        &choices
                            .iter()
                            .map(|choice| choice.as_ref())
                            .collect::<Vec<_>>(),
                    );
                    invalid.push(Invalid {
                        name,
                        code: "rest_not_in_enum",
                        message: format!("locale is not one of {choices}."),
                        data: Value::Null,
                    });
                }
            }
            (_, Value::String(_)) => {}
            _ => invalid.push(invalid_type(name, name, "string")),
        }
    }
    if !invalid.is_empty() {
        return Ok(Err(invalid_response(invalid)));
    }

    let mut sanitized = args.clone();
    for (param, value) in args.iter() {
        let Key::String(name) = param else { continue };
        let clean = match (name.as_slice(), value) {
            (b"username", Value::String(username)) => {
                invalid.extend(check_username(ctx, username)?);
                continue;
            }
            (b"password", Value::String(password)) => {
                if !value.to_bool() {
                    invalid.push(sanitizer_error(
                        "password",
                        "rest_user_invalid_password",
                        "Passwords cannot be empty.",
                    ));
                } else if password.contains(&b'\\') {
                    invalid.push(sanitizer_error(
                        "password",
                        "rest_user_invalid_password",
                        "Passwords cannot contain the \"\\\" character.",
                    ));
                }
                continue;
            }
            (b"name" | b"first_name" | b"last_name" | b"nickname" | b"email", _) => {
                formatting::sanitize_text_field(ctx, value.clone()).map_err(format_error)?
            }
            (b"slug", Value::String(slug)) => Value::String(
                slug::sanitize_title::<_, std::convert::Infallible>(ctx, slug, b"")
                    .map_err(format_error)?,
            ),
            (b"url", Value::String(_)) => {
                url::sanitize_url(ctx, value.clone(), Value::Null).map_err(format_error)?
            }
            (b"roles", _) => list(role_values(value).expect("validated roles")),
            _ => continue,
        };
        sanitized.insert(param.clone(), clean);
    }
    if !invalid.is_empty() {
        return Ok(Err(invalid_response(invalid)));
    }
    Ok(Ok(sanitized))
}

pub(crate) fn create<C: RestContext>(ctx: &mut C, args: &PhpArray) -> Outcome {
    if args.get(&key("id")).is_some_and(Value::to_bool) {
        return Ok(Err(RestErrorResponse {
            code: "rest_user_exists",
            message: "Cannot create existing user.",
            status: 400,
        }));
    }
    let roles = match args.get(&key("roles")) {
        Some(Value::Array(roles)) => Some(roles),
        _ => None,
    };
    let mut assigned_roles = Vec::new();
    if let Some(roles) = roles
        && !roles.is_empty()
    {
        if !crate::can(ctx, b"promote_users", &[])? {
            return Ok(Ok(error_response(
                403,
                "rest_cannot_edit_roles",
                "Sorry, you are not allowed to edit roles of this user.",
                vec![("status", Value::Int(403))],
            )));
        }
        for (_, value) in roles.iter() {
            let Value::String(role) = value else {
                return unsupported("non-string sanitized role");
            };
            if !wprs_auth::roles::exists(ctx, value)? {
                return Ok(Ok(error_response(
                    400,
                    "rest_user_invalid_role",
                    &format!("The role {} does not exist.", String::from_utf8_lossy(role)),
                    vec![("status", Value::Int(400))],
                )));
            }
            require_unhooked(ctx, "editable_roles")?;
            assigned_roles.push(role);
        }
    }

    for hook in [
        "rest_pre_insert_user",
        "rest_insert_user",
        "rest_after_insert_user",
        "rest_prepare_user",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let field = |name| match args.get(&key(name)) {
        Some(Value::String(value)) => Some(value.as_slice()),
        _ => None,
    };
    // wp_insert_user( wp_slash( (array) $user ) ) hashes the slashed password.
    let slashed_password =
        wprs_formatting::comment::addslashes(field("password").unwrap_or_default());
    let id = match insert_new_user(
        ctx,
        &NewUser {
            login: field("username").unwrap_or_default(),
            password: &slashed_password,
            email: field("email").unwrap_or_default(),
            nicename: field("slug"),
            url: field("url"),
            nickname: field("nickname"),
            first_name: field("first_name"),
            last_name: field("last_name"),
            display_name: field("name"),
            description: field("description"),
            locale: field("locale"),
            skip_default_role: roles.is_some(),
            ..NewUser::default()
        },
    ) {
        Ok(id) => id,
        Err(ModelError::Invalid(code, message)) => {
            return Ok(Ok(error_response(500, code, message, Vec::new())));
        }
        Err(error) => return Err(format_error(error)),
    };
    for role in assigned_roles {
        add_role(ctx, id, role).map_err(format_error)?;
    }
    if let Some(error) = crate::users::write_persisted_preferences(ctx, id as i64, args)? {
        return Ok(Ok(error));
    }
    let prefix = ctx.table_prefix();
    let user = ctx
        .query_rows(&format!(
            "SELECT * FROM {prefix}users WHERE ID = {id} LIMIT 1"
        ))?
        .into_iter()
        .next()
        .ok_or(RestError::Database)?;
    let mut response = crate::users::prepare_item_edit(ctx, &user)?;
    if !crate::can(ctx, b"list_users", &[])?
        && !crate::can(ctx, b"edit_user", &[Value::Int(id as i64)])?
        && let Value::Array(data) = &mut response.data
    {
        data.remove(&key("roles"));
    }
    response.status = 201;
    let location = crate::url::rest_url(ctx, format!("wp/v2/users/{id}").as_bytes())?;
    response.headers.insert(
        "Location".into(),
        String::from_utf8_lossy(&location).into_owned(),
    );
    Ok(Ok(response))
}
