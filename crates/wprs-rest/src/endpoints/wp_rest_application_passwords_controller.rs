//! `WP_REST_Application_Passwords_Controller` and REST HTTP Basic Auth via
//! Application Passwords (`wp-includes/rest-api/endpoints/class-wp-rest-application-passwords-controller.php`).
//!
//! `wp_is_application_passwords_available()` is `is_ssl() || 'local' === wp_get_environment_type()`
//! (filterable via `wp_is_application_passwords_available`). When unavailable (e.g. plain HTTP
//! in a non-local environment), every permission callback returns 501
//! `application_passwords_disabled` matching WordPress core. When available, the full CRUD
//! endpoints and HTTP Basic Auth (`Authorization: Basic base64(user:app_password)`) are active.

use crate::handlers::{self, Check, Handler, Permission, Validate, Validator, Verdict};
use crate::params::{Invalid, invalid_response};
use crate::url::rest_url;
use crate::{
    Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc,
    auth_required_code, can, list, text,
};
use wprs_auth::class_wp_application_passwords::{
    AppPasswordCreatedEmail, AppPasswordError, AppPasswordStore, AppPasswordUserInfo,
    OPTION_KEY_IN_USE, USERMETA_KEY_APPLICATION_PASSWORDS, WpApplicationPasswords,
};
use wprs_hooks::{HookContext, Hooks, apply_filters, do_action};
use wprs_model::meta::{self, MetaType};
use wprs_php::{Key, PhpArray, Value};

pub(crate) const COLLECTION: &str = r"/wp/v2/users/(?P<user_id>(?:[\d]+|me))/application-passwords";
pub(crate) const INTROSPECT: &str =
    r"/wp/v2/users/(?P<user_id>(?:[\d]+|me))/application-passwords/introspect";
pub(crate) const ITEM: &str =
    r"/wp/v2/users/(?P<user_id>(?:[\d]+|me))/application-passwords/(?P<uuid>[\w\-]+)";

/// Per-request authenticated application password UUID stored in `ThemeState.features`
/// (`rest_get_authenticated_app_password()`).
#[derive(Debug, Default)]
struct AuthenticatedAppPassword(Option<String>);

/// Outcome of attempting REST HTTP Basic Auth via Application Passwords.
pub(crate) enum BasicAuthOutcome {
    /// No Basic auth attempted (absent, non-Basic, disabled, or `using_application_passwords` is false).
    None,
    /// Authenticated successfully as `user_id` using the application password with `uuid`.
    Authenticated { user_id: u64 },
    /// Authentication failed with a WordPress REST error (HTTP 401).
    Failed(RestErrorResponse),
}

/// Whether `route` is one of the controller's routes.
pub(crate) fn is_route(route: &str) -> bool {
    matches!(route, COLLECTION | INTROSPECT | ITEM)
}

fn rest_get_app_passwords_meta<C: RestContext>(ctx: &mut C, user_id: i64) -> Result<Value, String> {
    let prefix = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT meta_value FROM {prefix}usermeta WHERE user_id = {user_id} \
             AND meta_key = '{USERMETA_KEY_APPLICATION_PASSWORDS}' ORDER BY umeta_id ASC LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    Ok(rows
        .first()
        .map(|raw| wprs_php::decode_stored(raw))
        .unwrap_or(Value::Null))
}

fn rest_set_app_passwords_meta<C: RestContext>(
    ctx: &mut C,
    user_id: i64,
    passwords: Value,
) -> Result<bool, String> {
    let uid = u64::try_from(user_id).unwrap_or(0);
    meta::update(
        ctx,
        MetaType::User,
        uid,
        USERMETA_KEY_APPLICATION_PASSWORDS.as_bytes(),
        passwords,
    )
    .map_err(|e| e.to_string())
}

fn rest_lookup_user<C: RestContext>(ctx: &mut C, username: &str) -> Result<Option<i64>, String> {
    let prefix = ctx.table_prefix();
    let escaped = String::from_utf8_lossy(&wprs_db::esc_sql(username.as_bytes())).into_owned();
    let rows = ctx
        .query_column(&format!(
            "SELECT ID FROM {prefix}users WHERE user_login = '{escaped}' LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    if let Some(id_bytes) = rows.first() {
        let id = Value::String(id_bytes.clone()).to_int();
        if id > 0 {
            return Ok(Some(id));
        }
    }
    if username.contains('@') {
        let rows = ctx
            .query_column(&format!(
                "SELECT ID FROM {prefix}users WHERE user_email = '{escaped}' LIMIT 1"
            ))
            .map_err(|e| e.to_string())?;
        if let Some(id_bytes) = rows.first() {
            let id = Value::String(id_bytes.clone()).to_int();
            if id > 0 {
                return Ok(Some(id));
            }
        }
    }
    Ok(None)
}

/// Wrapper implementing [`AppPasswordStore`] with an isolated local hook registry
/// for internal `WpApplicationPasswords` operations; hooks on `ctx` are invoked explicitly.
struct StoreAdapter<'a, C: RestContext> {
    ctx: &'a mut C,
    local_hooks: Hooks<Self>,
}

impl<'a, C: RestContext> StoreAdapter<'a, C> {
    fn new(ctx: &'a mut C) -> Self {
        Self {
            ctx,
            local_hooks: Hooks::default(),
        }
    }
}

impl<C: RestContext> HookContext for StoreAdapter<'_, C> {
    fn hooks(&mut self) -> &mut Hooks<Self> {
        &mut self.local_hooks
    }
}

impl<C: RestContext> AppPasswordStore for StoreAdapter<'_, C> {
    fn get_app_passwords_meta(&mut self, user_id: i64) -> Result<Value, String> {
        rest_get_app_passwords_meta(self.ctx, user_id)
    }

    fn set_app_passwords_meta(&mut self, user_id: i64, passwords: Value) -> Result<bool, String> {
        rest_set_app_passwords_meta(self.ctx, user_id, passwords)
    }

    fn is_app_passwords_in_use(&mut self) -> Result<bool, String> {
        wprs_options::get(self.ctx, OPTION_KEY_IN_USE, None)
            .map(|v| v.to_bool())
            .map_err(|e| e.to_string())
    }

    fn mark_app_passwords_in_use(&mut self) -> Result<(), String> {
        wprs_options::update(self.ctx, OPTION_KEY_IN_USE, Value::Bool(true), &Value::Null)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn app_passwords_now(&mut self) -> i64 {
        wprs_auth::cookie::AuthContext::now(self.ctx)
    }

    fn app_passwords_remote_ip(&self) -> Option<String> {
        self.ctx
            .remote_addr()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    fn lookup_app_password_user(&mut self, username: &str) -> Result<Option<i64>, String> {
        rest_lookup_user(self.ctx, username)
    }

    fn get_app_password_user_info(
        &mut self,
        user_id: i64,
    ) -> Result<Option<AppPasswordUserInfo>, String> {
        let prefix = self.ctx.table_prefix();
        let rows = self
            .ctx
            .query_rows(&format!(
                "SELECT ID, user_login, user_email, display_name FROM {prefix}users WHERE ID = {user_id} LIMIT 1"
            ))
            .map_err(|e| e.to_string())?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let get_col = |name: &str| {
            row.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .and_then(|(_, v)| v.as_deref())
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default()
        };
        Ok(Some(AppPasswordUserInfo {
            id: user_id,
            display_name: get_col("display_name"),
            user_login: get_col("user_login"),
            user_email: get_col("user_email"),
        }))
    }

    fn app_passwords_site_name(&mut self) -> String {
        match wprs_options::get(self.ctx, "blogname", None) {
            Ok(Value::String(b)) => String::from_utf8_lossy(&b).into_owned(),
            _ => String::new(),
        }
    }

    fn app_passwords_admin_email(&mut self) -> String {
        match wprs_options::get(self.ctx, "admin_email", None) {
            Ok(Value::String(b)) => String::from_utf8_lossy(&b).into_owned(),
            _ => String::new(),
        }
    }

    fn app_passwords_home_url(&mut self) -> String {
        match wprs_options::get(self.ctx, "home", None) {
            Ok(Value::String(b)) => String::from_utf8_lossy(&b).into_owned(),
            _ => String::new(),
        }
    }

    fn send_app_password_email(&mut self, email: &AppPasswordCreatedEmail) -> Result<bool, String> {
        wprs_mail::wp_mail(
            self.ctx,
            Value::String(email.to.as_bytes().to_vec()),
            Value::String(email.subject.as_bytes().to_vec()),
            Value::String(email.message.as_bytes().to_vec()),
            Value::String(email.headers.as_bytes().to_vec()),
            Value::String(Vec::new()),
        )
        .map(|v| v.to_bool())
        .map_err(|e| e.to_string())
    }
}

/// `wp_is_application_passwords_available()`:
/// `is_ssl() || 'local' === wp_get_environment_type()`, filtered by
/// `wp_is_application_passwords_available`.
pub(crate) fn available<C: RestContext>(ctx: &mut C) -> Result<bool, RestError> {
    if ctx.disable_application_passwords() {
        return Ok(false);
    }
    let site_https = match wprs_options::get(ctx, "siteurl", None) {
        Ok(Value::String(url)) => url.starts_with(b"https://"),
        _ => false,
    };
    let supported = WpApplicationPasswords::is_supported(ctx.is_ssl() || site_https);
    let result = apply_filters(
        ctx,
        "wp_is_application_passwords_available",
        Value::Bool(supported),
        &[],
    )
    .to_bool();
    Ok(result)
}

fn available_for_user<C: RestContext>(ctx: &mut C, user_id: i64) -> Result<bool, RestError> {
    if !available(ctx)? {
        return Ok(false);
    }
    let mut props = PhpArray::new();
    props.insert(Key::String(b"ID".to_vec()), Value::Int(user_id));
    let user_obj = Value::Object {
        class: "WP_User".into(),
        properties: props,
    };
    Ok(apply_filters(
        ctx,
        "wp_is_application_passwords_available_for_user",
        Value::Bool(true),
        &[user_obj],
    )
    .to_bool())
}

/// Authenticate a REST request carrying an `Authorization: Basic ...` header.
///
/// Matches WordPress's `wp_validate_application_password()` +
/// `wp_authenticate_application_password()` + `rest_application_password_check_errors()`.
pub(crate) fn authenticate_basic_request<C: RestContext>(
    ctx: &mut C,
) -> Result<BasicAuthOutcome, RestError> {
    let Some(header) = ctx.request_header("authorization") else {
        return Ok(BasicAuthOutcome::None);
    };
    let Some((username, password)) = WpApplicationPasswords::parse_basic_auth_header(&header)
    else {
        return Ok(BasicAuthOutcome::None);
    };
    if !available(ctx)? {
        return Ok(BasicAuthOutcome::None);
    }
    // WP_Application_Passwords::is_in_use()
    if !wprs_options::get(ctx, OPTION_KEY_IN_USE, None)?.to_bool() {
        return Ok(BasicAuthOutcome::None);
    }
    if ctx.auth_check_lockout(&username, "app_password").is_some() {
        return Ok(BasicAuthOutcome::Failed(RestErrorResponse {
            code: "too_many_retries",
            message: "Too many failed login attempts. Please try again later.",
            status: 429,
        }));
    }
    // Check user lookup and per-user availability before password verification.
    let user_id = rest_lookup_user(ctx, &username).map_err(|_| RestError::Database)?;
    let Some(user_id) = user_id else {
        ctx.auth_record_failure(&username, "app_password");
        let looks_like_email = username.contains('@') && username.contains('.');
        return Ok(BasicAuthOutcome::Failed(if looks_like_email {
            RestErrorResponse {
                code: "invalid_email",
                message: "<strong>Error:</strong> Unknown email address. Check again or try your username.",
                status: 401,
            }
        } else {
            RestErrorResponse {
                code: "invalid_username",
                message: "<strong>Error:</strong> Unknown username. Check again or try your email address.",
                status: 401,
            }
        }));
    };
    if !available_for_user(ctx, user_id)? {
        return Ok(BasicAuthOutcome::Failed(RestErrorResponse {
            code: "application_passwords_disabled_for_user",
            message: "Application passwords are not available for your account. Please contact the site administrator for assistance.",
            status: 401,
        }));
    }
    let result = {
        let mut adapter = StoreAdapter::new(ctx);
        WpApplicationPasswords::authenticate_application_password(
            &mut adapter,
            &username,
            &password,
            true,
        )
    };
    match result {
        Ok(Some((uid, item))) => {
            ctx.auth_clear_failures();
            let uuid = field_str(&item, "uuid");
            ctx.theme_state()
                .features
                .get_mut::<AuthenticatedAppPassword>()
                .0 = Some(uuid);
            let mut props = PhpArray::new();
            props.insert(Key::String(b"ID".to_vec()), Value::Int(uid));
            let user_obj = Value::Object {
                class: "WP_User".into(),
                properties: props,
            };
            do_action(
                ctx,
                "application_password_did_authenticate",
                &[user_obj, Value::Array(item)],
            );
            Ok(BasicAuthOutcome::Authenticated {
                user_id: u64::try_from(uid).unwrap_or(0),
            })
        }
        Ok(None) => Ok(BasicAuthOutcome::None),
        Err(err) => {
            ctx.auth_record_failure(&username, "app_password");
            Ok(BasicAuthOutcome::Failed(app_error_to_rest(err)))
        }
    }
}

fn app_error_to_rest(err: AppPasswordError) -> RestErrorResponse {
    match err.code.as_str() {
        "application_password_empty_name" => RestErrorResponse {
            code: "application_password_empty_name",
            message: "An application name is required to create an application password.",
            status: 400,
        },
        "application_password_not_found" => RestErrorResponse {
            code: "rest_application_password_not_found",
            message: "Application password not found.",
            status: 404,
        },
        "invalid_email" => RestErrorResponse {
            code: "invalid_email",
            message: "<strong>Error:</strong> Unknown email address. Check again or try your username.",
            status: 401,
        },
        "invalid_username" => RestErrorResponse {
            code: "invalid_username",
            message: "<strong>Error:</strong> Unknown username. Check again or try your email address.",
            status: 401,
        },
        "application_passwords_disabled" => RestErrorResponse {
            code: "application_passwords_disabled",
            message: "Application passwords are not available.",
            status: 501,
        },
        "incorrect_password" => RestErrorResponse {
            code: "incorrect_password",
            message: "The provided password is an invalid application password.",
            status: 401,
        },
        _ => RestErrorResponse {
            code: "db_error",
            message: "Could not save application password.",
            status: 500,
        },
    }
}

fn user_exists<C: RestContext>(ctx: &mut C, user_id: i64) -> Result<bool, RestError> {
    if user_id <= 0 {
        return Ok(false);
    }
    let prefix = ctx.table_prefix();
    let rows = ctx.query_column(&format!(
        "SELECT ID FROM {prefix}users WHERE ID = {user_id} LIMIT 1"
    ))?;
    Ok(!rows.is_empty())
}

/// `WP_REST_Application_Passwords_Controller::get_user()`.
fn get_user<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
) -> Result<Result<i64, RestErrorResponse>, RestError> {
    if !available(ctx)? {
        return Ok(Err(RestErrorResponse {
            code: "application_passwords_disabled",
            message: "Application passwords are not available.",
            status: 501,
        }));
    }
    let invalid_user = RestErrorResponse {
        code: "rest_user_invalid_id",
        message: "Invalid user ID.",
        status: 404,
    };
    let Some(raw_id) = matched.param("user_id") else {
        return Ok(Err(invalid_user));
    };
    let user_id = if raw_id == b"me" {
        let current = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx);
        if current == 0 {
            return Ok(Err(RestErrorResponse {
                code: "rest_not_logged_in",
                message: "You are not currently logged in.",
                status: 401,
            }));
        }
        i64::try_from(current).unwrap_or(0)
    } else {
        let id = Value::String(raw_id.to_vec()).to_int();
        if id <= 0 || !user_exists(ctx, id)? {
            return Ok(Err(invalid_user));
        }
        id
    };
    if !available_for_user(ctx, user_id)? {
        return Ok(Err(RestErrorResponse {
            code: "application_passwords_disabled_for_user",
            message: "Application passwords are not available for your account. Please contact the site administrator for assistance.",
            status: 501,
        }));
    }
    Ok(Ok(user_id))
}

fn get_items_permission<C: RestContext>(ctx: &mut C, check: &Check<'_>) -> Verdict {
    let user_id = match get_user(ctx, check.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    if !can(ctx, b"list_app_passwords", &[Value::Int(user_id)])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_list_application_passwords",
            message: "Sorry, you are not allowed to list application passwords for this user.",
            status: auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

fn create_item_permission<C: RestContext>(ctx: &mut C, check: &Check<'_>) -> Verdict {
    let user_id = match get_user(ctx, check.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    if !can(ctx, b"create_app_password", &[Value::Int(user_id)])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_create_application_passwords",
            message: "Sorry, you are not allowed to create application passwords for this user.",
            status: auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

fn delete_items_permission<C: RestContext>(ctx: &mut C, check: &Check<'_>) -> Verdict {
    let user_id = match get_user(ctx, check.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    if !can(ctx, b"delete_app_passwords", &[Value::Int(user_id)])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_delete_application_passwords",
            message: "Sorry, you are not allowed to delete application passwords for this user.",
            status: auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

fn get_current_item_permission<C: RestContext>(ctx: &mut C, check: &Check<'_>) -> Verdict {
    let user_id = match get_user(ctx, check.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    let current = i64::try_from(wprs_auth::capabilities::CapabilityContext::current_user_id(
        ctx,
    ))
    .unwrap_or(0);
    if current != user_id {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_introspect_app_password_for_non_authenticated_user",
            message: "The authenticated application password can only be introspected for the current user.",
            status: auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

fn get_item_permission<C: RestContext>(ctx: &mut C, check: &Check<'_>) -> Verdict {
    let user_id = match get_user(ctx, check.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    let uuid = check.matched.param("uuid").unwrap_or_default();
    if !can(
        ctx,
        b"read_app_password",
        &[Value::Int(user_id), text(uuid)],
    )? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_read_application_password",
            message: "Sorry, you are not allowed to read this application password.",
            status: auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

fn update_item_permission<C: RestContext>(ctx: &mut C, check: &Check<'_>) -> Verdict {
    let user_id = match get_user(ctx, check.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    let uuid = check.matched.param("uuid").unwrap_or_default();
    if !can(
        ctx,
        b"edit_app_password",
        &[Value::Int(user_id), text(uuid)],
    )? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_edit_application_password",
            message: "Sorry, you are not allowed to edit this application password.",
            status: auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

fn delete_item_permission<C: RestContext>(ctx: &mut C, check: &Check<'_>) -> Verdict {
    let user_id = match get_user(ctx, check.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    let uuid = check.matched.param("uuid").unwrap_or_default();
    if !can(
        ctx,
        b"delete_app_password",
        &[Value::Int(user_id), text(uuid)],
    )? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_delete_application_password",
            message: "Sorry, you are not allowed to delete this application password.",
            status: auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

fn field_str(item: &PhpArray, name: &str) -> String {
    match item.get(&Key::String(name.as_bytes().to_vec())) {
        Some(Value::String(b)) => String::from_utf8_lossy(b).into_owned(),
        _ => String::new(),
    }
}

fn format_iso8601_gmt(ts: i64) -> String {
    // gmdate( 'Y-m-d\TH:i:s', $ts )
    wprs_php::date::gmdate_mysql(ts).replace(' ', "T")
}

fn prepare_item<C: RestContext>(
    ctx: &mut C,
    user_id: i64,
    item: &PhpArray,
    context: &str,
    new_password: Option<&str>,
) -> Result<(Value, Vec<u8>), RestError> {
    let uuid = field_str(item, "uuid");
    let app_id = field_str(item, "app_id");
    let name = field_str(item, "name");
    let created = item
        .get(&Key::String(b"created".to_vec()))
        .map_or(0, Value::to_int);
    let last_used = match item.get(&Key::String(b"last_used".to_vec())) {
        Some(Value::Int(ts)) if *ts > 0 => Value::String(format_iso8601_gmt(*ts).into_bytes()),
        Some(Value::String(s)) if !s.is_empty() && s != b"0" => {
            let ts = Value::String(s.clone()).to_int();
            if ts > 0 {
                Value::String(format_iso8601_gmt(ts).into_bytes())
            } else {
                Value::Null
            }
        }
        _ => Value::Null,
    };
    let last_ip = match item.get(&Key::String(b"last_ip".to_vec())) {
        Some(Value::String(ip)) if !ip.is_empty() => Value::String(ip.clone()),
        _ => Value::Null,
    };

    let mut fields = vec![
        ("uuid", text(uuid.as_bytes())),
        ("app_id", text(app_id.as_bytes())),
        ("name", text(name.as_bytes())),
    ];
    if context == "edit"
        && let Some(pw) = new_password
    {
        fields.push(("password", text(pw.as_bytes())));
    }
    if context != "embed" {
        fields.push(("created", text(format_iso8601_gmt(created).as_bytes())));
        fields.push(("last_used", last_used));
        fields.push(("last_ip", last_ip));
    }

    let self_href = rest_url(
        ctx,
        format!("/wp/v2/users/{user_id}/application-passwords/{uuid}").as_bytes(),
    )?;
    let links = assoc(vec![(
        "self",
        list(vec![assoc(vec![("href", text(&self_href))])]),
    )]);
    fields.push(("_links", links));

    Ok((assoc(fields), self_href))
}

fn request_context(call: &handlers::Call<'_>) -> &'static str {
    match call.args.get(&Key::String(b"context".to_vec())) {
        Some(Value::String(s)) if s == b"edit" => "edit",
        Some(Value::String(s)) if s == b"embed" => "embed",
        _ => "view",
    }
}

fn get_items<C: RestContext>(ctx: &mut C, call: &handlers::Call<'_>) -> Outcome {
    let user_id = match get_user(ctx, call.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    let passwords = {
        let mut adapter = StoreAdapter::new(ctx);
        WpApplicationPasswords::get_user_application_passwords(&mut adapter, user_id)
    };
    let passwords = match passwords {
        Ok(p) => p,
        Err(err) => return Ok(Err(app_error_to_rest(err))),
    };
    let context = request_context(call);
    let mut items = Vec::new();
    for (_, val) in passwords.iter() {
        if let Value::Array(item) = val {
            let (prepared, _) = prepare_item(ctx, user_id, item, context, None)?;
            items.push(prepared);
        }
    }
    Ok(Ok(RestResponse::new(list(items))))
}

fn create_item<C: RestContext>(ctx: &mut C, call: &handlers::Call<'_>) -> Outcome {
    let user_id = match get_user(ctx, call.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    let name = match call.args.get(&Key::String(b"name".to_vec())) {
        Some(Value::String(s)) => String::from_utf8_lossy(s).into_owned(),
        _ => String::new(),
    };
    let app_id = match call.args.get(&Key::String(b"app_id".to_vec())) {
        Some(Value::String(s)) => String::from_utf8_lossy(s).into_owned(),
        _ => String::new(),
    };
    let created = {
        let mut adapter = StoreAdapter::new(ctx);
        WpApplicationPasswords::create_and_save(&mut adapter, user_id, &name, &app_id)
    };
    let (plain, item) = match created {
        Ok(pair) => pair,
        Err(err) => return Ok(Err(app_error_to_rest(err))),
    };
    let chunked = WpApplicationPasswords::chunk_password(&plain);
    do_action(
        ctx,
        "wp_create_application_password",
        &[
            Value::Int(user_id),
            Value::Array(item.clone()),
            Value::String(plain.into_bytes()),
            Value::Array(PhpArray::new()),
        ],
    );
    let (prepared, self_href) = prepare_item(ctx, user_id, &item, "edit", Some(&chunked))?;
    let mut response = RestResponse::new(prepared);
    response.status = 201;
    response.headers.insert(
        "Location".into(),
        String::from_utf8_lossy(&self_href).into_owned(),
    );
    Ok(Ok(response))
}

fn delete_items<C: RestContext>(ctx: &mut C, call: &handlers::Call<'_>) -> Outcome {
    let user_id = match get_user(ctx, call.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    let deleted = {
        let mut adapter = StoreAdapter::new(ctx);
        WpApplicationPasswords::delete_all_application_passwords(&mut adapter, user_id)
    };
    let count = match deleted {
        Ok(n) => n,
        Err(err) => return Ok(Err(app_error_to_rest(err))),
    };
    Ok(Ok(RestResponse::new(assoc(vec![
        ("deleted", Value::Bool(true)),
        ("count", Value::Int(count as i64)),
    ]))))
}

fn get_current_item<C: RestContext>(ctx: &mut C, call: &handlers::Call<'_>) -> Outcome {
    let user_id = match get_user(ctx, call.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    let uuid = ctx
        .theme_state()
        .features
        .get::<AuthenticatedAppPassword>()
        .and_then(|s| s.0.clone());
    let Some(uuid) = uuid else {
        return Ok(Err(RestErrorResponse {
            code: "rest_no_authenticated_app_password",
            message: "Cannot introspect application password.",
            status: 404,
        }));
    };
    let found = {
        let mut adapter = StoreAdapter::new(ctx);
        WpApplicationPasswords::get_user_application_password(&mut adapter, user_id, &uuid)
    };
    let item = match found {
        Ok(Some(item)) => item,
        Ok(None) => {
            return Ok(Err(RestErrorResponse {
                code: "rest_application_password_not_found",
                message: "Application password not found.",
                status: 500,
            }));
        }
        Err(err) => return Ok(Err(app_error_to_rest(err))),
    };
    let context = request_context(call);
    let (prepared, _) = prepare_item(ctx, user_id, &item, context, None)?;
    Ok(Ok(RestResponse::new(prepared)))
}

fn get_item<C: RestContext>(ctx: &mut C, call: &handlers::Call<'_>) -> Outcome {
    let user_id = match get_user(ctx, call.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    let uuid = String::from_utf8_lossy(call.matched.param("uuid").unwrap_or_default()).into_owned();
    let found = {
        let mut adapter = StoreAdapter::new(ctx);
        WpApplicationPasswords::get_user_application_password(&mut adapter, user_id, &uuid)
    };
    let item = match found {
        Ok(Some(item)) => item,
        Ok(None) => {
            return Ok(Err(RestErrorResponse {
                code: "rest_application_password_not_found",
                message: "Application password not found.",
                status: 404,
            }));
        }
        Err(err) => return Ok(Err(app_error_to_rest(err))),
    };
    let context = request_context(call);
    let (prepared, _) = prepare_item(ctx, user_id, &item, context, None)?;
    Ok(Ok(RestResponse::new(prepared)))
}

fn update_item<C: RestContext>(ctx: &mut C, call: &handlers::Call<'_>) -> Outcome {
    let user_id = match get_user(ctx, call.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    let uuid = String::from_utf8_lossy(call.matched.param("uuid").unwrap_or_default()).into_owned();
    let new_name = match call.args.get(&Key::String(b"name".to_vec())) {
        Some(Value::String(s)) => Some(String::from_utf8_lossy(s).into_owned()),
        _ => None,
    };
    let updated = {
        let mut adapter = StoreAdapter::new(ctx);
        WpApplicationPasswords::update_application_password(
            &mut adapter,
            user_id,
            &uuid,
            new_name.as_deref(),
        )
    };
    let item = match updated {
        Ok(item) => item,
        Err(err) => return Ok(Err(app_error_to_rest(err))),
    };
    do_action(
        ctx,
        "wp_update_application_password",
        &[
            Value::Int(user_id),
            Value::Array(item.clone()),
            Value::Array(PhpArray::new()),
        ],
    );
    let (prepared, _) = prepare_item(ctx, user_id, &item, "edit", None)?;
    Ok(Ok(RestResponse::new(prepared)))
}

fn delete_item<C: RestContext>(ctx: &mut C, call: &handlers::Call<'_>) -> Outcome {
    let user_id = match get_user(ctx, call.matched)? {
        Ok(id) => id,
        Err(err) => return Ok(Err(err)),
    };
    let uuid = String::from_utf8_lossy(call.matched.param("uuid").unwrap_or_default()).into_owned();
    let deleted = {
        let mut adapter = StoreAdapter::new(ctx);
        WpApplicationPasswords::delete_application_password(&mut adapter, user_id, &uuid)
    };
    let previous_item = match deleted {
        Ok(item) => item,
        Err(err) => return Ok(Err(app_error_to_rest(err))),
    };
    do_action(
        ctx,
        "wp_delete_application_password",
        &[Value::Int(user_id), Value::Array(previous_item.clone())],
    );
    let (previous, _) = prepare_item(ctx, user_id, &previous_item, "edit", None)?;
    // WP_REST_Application_Passwords_Controller::delete_item() omits `_links` from `previous`.
    let previous = match previous {
        Value::Array(mut map) => {
            map.remove(&Key::String(b"_links".to_vec()));
            Value::Array(map)
        }
        other => other,
    };
    Ok(Ok(RestResponse::new(assoc(vec![
        ("deleted", Value::Bool(true)),
        ("previous", previous),
    ]))))
}

/// wp_is_uuid() without a version.
fn is_uuid(value: &[u8]) -> bool {
    value.len() == 36
        && value.iter().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

/// The create and update arguments, in the schema's registration order
/// (`app_id`, `name`): rest_validate_request_arg for each non-null value.
fn validate_body<C: RestContext>(
    _: &mut C,
    request: &Validate<'_>,
) -> Result<Option<RestResponse>, RestError> {
    let get = |name: &str| match request.args.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        None | Some(Value::Null) => None,
        Some(value) => Some(value),
    };
    let mut invalid = Vec::new();
    match get("app_id") {
        None => {}
        // oneOf: a UUID string or the empty string.
        Some(Value::String(app_id)) if app_id.is_empty() || is_uuid(app_id) => {}
        Some(_) => {
            return Err(RestError::Unsupported(
                "an application password app_id the schema rejects".into(),
            ));
        }
    }
    match get("name") {
        None => {}
        Some(Value::String(name)) => {
            let Ok(name_text) = std::str::from_utf8(name) else {
                return Err(RestError::Unsupported("a non-UTF-8 name".into()));
            };
            if name_text.is_empty() {
                invalid.push(Invalid {
                    name: "name",
                    code: "rest_too_short",
                    message: "name must be at least 1 character long.".into(),
                    data: Value::Null,
                });
            } else if name_text.chars().all(char::is_whitespace) {
                // pattern `.*\S.*` (u modifier: \S is Unicode-aware).
                if name_text.contains('\u{180e}') {
                    return Err(RestError::Unsupported("U+180E in a name".into()));
                }
                invalid.push(Invalid {
                    name: "name",
                    code: "rest_invalid_pattern",
                    message: "name does not match pattern .*\\S.*.".into(),
                    data: Value::Null,
                });
            }
        }
        Some(Value::Array(_) | Value::Int(_) | Value::Float(_) | Value::Bool(_)) => {
            invalid.push(Invalid {
                name: "name",
                code: "rest_invalid_type",
                message: "name is not of type string.".into(),
                data: assoc(vec![("param", text(b"name"))]),
            });
        }
        Some(_) => return Err(RestError::Unsupported("an unexpected name value".into())),
    }
    Ok((!invalid.is_empty()).then(|| invalid_response(invalid)))
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<Handler<C>> {
    vec![
        Handler::new(COLLECTION, handlers::READABLE, get_items::<C>),
        Handler::new(COLLECTION, handlers::CREATABLE, create_item::<C>),
        Handler::new(COLLECTION, handlers::DELETABLE, delete_items::<C>),
        Handler::new(INTROSPECT, handlers::READABLE, get_current_item::<C>),
        Handler::new(ITEM, handlers::READABLE, get_item::<C>),
        Handler::new(ITEM, handlers::EDITABLE, update_item::<C>),
        Handler::new(ITEM, handlers::DELETABLE, delete_item::<C>),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<Permission<C>> {
    vec![
        Permission::new(COLLECTION, handlers::READABLE, get_items_permission::<C>),
        Permission::new(COLLECTION, handlers::CREATABLE, create_item_permission::<C>),
        Permission::new(
            COLLECTION,
            handlers::DELETABLE,
            delete_items_permission::<C>,
        ),
        Permission::new(
            INTROSPECT,
            handlers::READABLE,
            get_current_item_permission::<C>,
        ),
        Permission::new(ITEM, handlers::READABLE, get_item_permission::<C>),
        Permission::new(ITEM, handlers::EDITABLE, update_item_permission::<C>),
        Permission::new(ITEM, handlers::DELETABLE, delete_item_permission::<C>),
    ]
}

/// The argument check of the endpoints that take the item schema's arguments.
pub(crate) fn validators<C: RestContext>() -> Vec<Validator<C>> {
    vec![
        Validator::new(COLLECTION, handlers::CREATABLE, validate_body::<C>),
        Validator::new(ITEM, handlers::EDITABLE, validate_body::<C>),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuids() {
        assert!(is_uuid(b"123e4567-e89b-12d3-a456-426614174000"));
        assert!(!is_uuid(b"123e4567-e89b-12d3-a456-42661417400"));
        assert!(!is_uuid(b"123e4567e89b-12d3-a456-4266141740000"));
        assert!(!is_uuid(b"123e4567-e89b-12d3-a456-42661417400g"));
    }

    #[test]
    fn routes_are_distinct() {
        let routes = [COLLECTION, INTROSPECT, ITEM];
        for (i, a) in routes.iter().enumerate() {
            assert!(is_route(a));
            assert!(routes[i + 1..].iter().all(|b| a != b));
        }
    }

    #[test]
    fn formats_iso8601_gmt() {
        assert_eq!(format_iso8601_gmt(1_700_000_000), "2023-11-14T22:13:20");
    }
}
