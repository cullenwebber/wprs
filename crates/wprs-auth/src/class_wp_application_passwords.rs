//! Port of `wp-includes/class-wp-application-passwords.php` and
//! `wp_is_application_passwords_supported` / `wp_authenticate_application_password`.

use base64::Engine as _;
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value};

use crate::fast_hash::{wp_fast_hash, wp_verify_fast_hash};

/// `WP_Application_Passwords::USERMETA_KEY_APPLICATION_PASSWORDS`.
pub const USERMETA_KEY_APPLICATION_PASSWORDS: &str = "_application_passwords";
/// `WP_Application_Passwords::OPTION_KEY_IN_USE`.
pub const OPTION_KEY_IN_USE: &str = "using_application_passwords";
const DAY_IN_SECONDS: i64 = 86_400;

/// WordPress `WP_Application_Passwords` helper class.
pub struct WpApplicationPasswords;

/// Error returned by [`WpApplicationPasswords`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPasswordError {
    pub code: String,
    pub message: String,
    pub status: u16,
}

impl AppPasswordError {
    pub fn new(code: impl Into<String>, message: impl Into<String>, status: u16) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            status,
        }
    }
}

/// Minimal user metadata needed by [`wp_application_password_created_notification`] (`@since 7.2.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPasswordUserInfo {
    pub id: i64,
    pub display_name: String,
    pub user_email: String,
    pub user_login: String,
}

/// Prepared security notification email sent when an application password is created (`@since 7.2.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPasswordCreatedEmail {
    pub to: String,
    pub subject: String,
    pub message: String,
    pub headers: String,
}

/// Default subject template for WordPress 7.2's `wp_application_password_created_notification()`.
pub const APPLICATION_PASSWORD_CREATED_EMAIL_SUBJECT: &str = "[%s] Application Password Created";

/// Default message body template for WordPress 7.2's `wp_application_password_created_notification()`.
pub const APPLICATION_PASSWORD_CREATED_EMAIL_TEMPLATE: &str = "Hi ###USERNAME###,\n\n\
A new application password was added to your account on ###SITENAME###. This password allows access to your account via the REST API.\n\n\
If you did not expect this, please contact the Site Administrator at\n\
###ADMIN_EMAIL###\n\n\
Application password name: ###APPLICATION_PASSWORD_NAME###\n\
Site: ###SITEURL###\n\n\
You can manage your application passwords in your account settings.\n\n\
This email has been sent to ###EMAIL###\n\n\
Regards,\n\
All at ###SITENAME###\n\
###SITEURL###";

/// Persistence and environment hooks required by [`WpApplicationPasswords`].
pub trait AppPasswordStore: HookContext {
    /// `get_user_meta( $user_id, '_application_passwords', true )`.
    fn get_app_passwords_meta(&mut self, user_id: i64) -> Result<Value, String>;
    /// `update_user_meta( $user_id, '_application_passwords', $passwords )`.
    fn set_app_passwords_meta(&mut self, user_id: i64, passwords: Value) -> Result<bool, String>;
    /// `(bool) get_network_option( get_main_network_id(), 'using_application_passwords' )`.
    fn is_app_passwords_in_use(&mut self) -> Result<bool, String>;
    /// `update_network_option( get_main_network_id(), 'using_application_passwords', true )`.
    fn mark_app_passwords_in_use(&mut self) -> Result<(), String>;
    /// Current Unix timestamp (`time()`).
    fn app_passwords_now(&mut self) -> i64;
    /// Current request remote IP (`$_SERVER['REMOTE_ADDR']`), if any.
    fn app_passwords_remote_ip(&self) -> Option<String>;
    /// Look up user ID by `user_login` or `user_email`.
    /// Returns `(user_id, matched_by_email)`.
    fn lookup_app_password_user(&mut self, username: &str) -> Result<Option<i64>, String>;

    /// Look up user info (`get_userdata( $user_id )`) for the WP 7.2 creation email alert.
    ///
    /// Default returns `Ok(None)` so existing store adapters without mail wiring continue
    /// to compile without breaking changes.
    fn get_app_password_user_info(
        &mut self,
        _user_id: i64,
    ) -> Result<Option<AppPasswordUserInfo>, String> {
        Ok(None)
    }

    /// Site title (`get_option( 'blogname' )`) for the WP 7.2 creation email alert.
    fn app_passwords_site_name(&mut self) -> String {
        String::new()
    }

    /// Site admin email (`get_option( 'admin_email' )`) for the WP 7.2 creation email alert.
    fn app_passwords_admin_email(&mut self) -> String {
        String::new()
    }

    /// Site home URL (`home_url()`) for the WP 7.2 creation email alert.
    fn app_passwords_home_url(&mut self) -> String {
        String::new()
    }

    /// Dispatch the prepared notification email via `wp_mail()`.
    ///
    /// Default is a no-op returning `Ok(false)`.
    fn send_app_password_email(
        &mut self,
        _email: &AppPasswordCreatedEmail,
    ) -> Result<bool, String> {
        Ok(false)
    }
}

/// `wp_get_environment_type()` from `WP_ENVIRONMENT_TYPE` (default `"production"`).
pub fn wp_get_environment_type() -> &'static str {
    match std::env::var("WP_ENVIRONMENT_TYPE").ok().as_deref() {
        Some("local") => "local",
        Some("development") => "development",
        Some("staging") => "staging",
        Some("production") => "production",
        _ => "production",
    }
}

fn key(name: &str) -> Key {
    Key::String(name.as_bytes().to_vec())
}

fn item_str(item: &PhpArray, field: &str) -> Option<String> {
    match item.get(&key(field)) {
        Some(Value::String(b)) => Some(String::from_utf8_lossy(b).into_owned()),
        _ => None,
    }
}

impl WpApplicationPasswords {
    pub const PW_LENGTH: usize = 24;

    /// `wp_is_application_passwords_supported()`:
    /// `is_ssl() || 'local' === wp_get_environment_type()`.
    pub fn is_supported(is_ssl: bool) -> bool {
        is_ssl || wp_get_environment_type() == "local"
    }

    /// Parse an HTTP `Authorization: Basic <base64(user:pass)>` header value.
    pub fn parse_basic_auth_header(header: &[u8]) -> Option<(String, String)> {
        let s = std::str::from_utf8(header).ok()?.trim();
        let (scheme, encoded) = s.split_once(char::is_whitespace)?;
        if !scheme.eq_ignore_ascii_case("basic") {
            return None;
        }
        let encoded = encoded.trim();
        if encoded.is_empty() {
            return None;
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()?;
        let decoded_str = String::from_utf8(decoded).ok()?;
        let (user, pass) = decoded_str.split_once(':')?;
        Some((user.to_owned(), pass.to_owned()))
    }

    /// `WP_Application_Passwords::check_password( $password, $hash )`.
    /// Supports both WP 6.8+ `$generic$` fast hashes and legacy bcrypt/phpass hashes.
    pub fn check_password(password: &[u8], hash: &[u8]) -> bool {
        if hash.starts_with(b"$generic$") {
            wp_verify_fast_hash(password, hash).unwrap_or(false)
        } else {
            crate::pluggable::check_password(password, hash)
        }
    }

    /// `WP_Application_Passwords::chunk_password( $raw_password )`.
    pub fn chunk_password(raw_password: &str) -> String {
        let cleaned: String = raw_password
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let mut out = String::new();
        for (i, ch) in cleaned.chars().enumerate() {
            if i > 0 && i % 4 == 0 {
                out.push(' ');
            }
            out.push(ch);
        }
        out
    }

    /// Stateless helper kept for existing unit/parity checks:
    /// `WP_Application_Passwords::create_new_application_password( $user_id, $args = array() )`.
    pub fn create_new_application_password<C: HookContext>(
        ctx: &mut C,
        user_id: i64,
        name: &str,
        app_id: &str,
        now: i64,
    ) -> Result<(String, PhpArray), AppPasswordError> {
        let sanitized_name = sanitize_name(name);
        if sanitized_name.is_empty() {
            return Err(AppPasswordError::new(
                "application_password_empty_name",
                "An application name is required to create an application password.",
                400,
            ));
        }
        let new_password = random_alnum(Self::PW_LENGTH)?;
        let hashed = wp_fast_hash(new_password.as_bytes());
        let uuid = random_uuid4()?;

        let item = build_item(&uuid, app_id, &sanitized_name, hashed, now);

        do_action(
            ctx,
            "wp_create_application_password",
            &[
                Value::Int(user_id),
                Value::Array(item.clone()),
                Value::String(new_password.as_bytes().to_vec()),
                Value::Array(PhpArray::new()),
            ],
        );

        Ok((new_password, item))
    }

    /// `WP_Application_Passwords::get_user_application_passwords( $user_id )`.
    /// Backfills any entry missing a `uuid` and saves it back, matching WP core.
    pub fn get_user_application_passwords<C: AppPasswordStore>(
        ctx: &mut C,
        user_id: i64,
    ) -> Result<PhpArray, AppPasswordError> {
        let raw = ctx
            .get_app_passwords_meta(user_id)
            .map_err(|e| AppPasswordError::new("db_error", e, 500))?;
        let Value::Array(passwords) = raw else {
            return Ok(PhpArray::new());
        };
        let mut changed = false;
        let mut out = PhpArray::new();
        for (k, val) in passwords.iter() {
            let Value::Array(mut item) = val.clone() else {
                continue;
            };
            if item.get(&key("uuid")).is_none_or(|v| *v == Value::Null) {
                item.insert(key("uuid"), Value::String(random_uuid4()?.into_bytes()));
                changed = true;
            }
            out.insert(k.clone(), Value::Array(item));
        }
        if changed {
            ctx.set_app_passwords_meta(user_id, Value::Array(out.clone()))
                .map_err(|e| AppPasswordError::new("db_error", e, 500))?;
        }
        Ok(out)
    }

    /// `WP_Application_Passwords::get_user_application_password( $user_id, $uuid )`.
    pub fn get_user_application_password<C: AppPasswordStore>(
        ctx: &mut C,
        user_id: i64,
        uuid: &str,
    ) -> Result<Option<PhpArray>, AppPasswordError> {
        let passwords = Self::get_user_application_passwords(ctx, user_id)?;
        for (_, val) in passwords.iter() {
            if let Value::Array(item) = val
                && item_str(item, "uuid").as_deref() == Some(uuid)
            {
                return Ok(Some(item.clone()));
            }
        }
        Ok(None)
    }

    /// `WP_Application_Passwords::application_name_exists_for_user( $user_id, $name )`.
    pub fn application_name_exists_for_user<C: AppPasswordStore>(
        ctx: &mut C,
        user_id: i64,
        name: &str,
    ) -> Result<bool, AppPasswordError> {
        let wanted = name.to_ascii_lowercase();
        let passwords = Self::get_user_application_passwords(ctx, user_id)?;
        for (_, val) in passwords.iter() {
            if let Value::Array(item) = val
                && item_str(item, "name").is_some_and(|n| n.to_ascii_lowercase() == wanted)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Full persistent `WP_Application_Passwords::create_new_application_password( $user_id, $args )`.
    pub fn create_and_save<C: AppPasswordStore>(
        ctx: &mut C,
        user_id: i64,
        name: &str,
        app_id: &str,
    ) -> Result<(String, PhpArray), AppPasswordError> {
        let sanitized_name = sanitize_name(name);
        if sanitized_name.is_empty() {
            return Err(AppPasswordError::new(
                "application_password_empty_name",
                "An application name is required to create an application password.",
                400,
            ));
        }
        let new_password = random_alnum(Self::PW_LENGTH)?;
        let hashed = wp_fast_hash(new_password.as_bytes());
        let uuid = random_uuid4()?;
        let now = ctx.app_passwords_now();
        let item = build_item(&uuid, app_id, &sanitized_name, hashed, now);

        let mut passwords = Self::get_user_application_passwords(ctx, user_id)?;
        let next = next_int_key(&passwords);
        passwords.insert(Key::Int(next), Value::Array(item.clone()));

        let saved = ctx
            .set_app_passwords_meta(user_id, Value::Array(passwords))
            .map_err(|e| AppPasswordError::new("db_error", e, 500))?;
        if !saved {
            return Err(AppPasswordError::new(
                "db_error",
                "Could not save application password.",
                500,
            ));
        }
        if !ctx
            .is_app_passwords_in_use()
            .map_err(|e| AppPasswordError::new("db_error", e, 500))?
        {
            ctx.mark_app_passwords_in_use()
                .map_err(|e| AppPasswordError::new("db_error", e, 500))?;
        }

        let mut args = PhpArray::new();
        args.insert(key("name"), Value::String(sanitized_name.into_bytes()));
        if !app_id.is_empty() {
            args.insert(key("app_id"), Value::String(app_id.as_bytes().to_vec()));
        }
        do_action(
            ctx,
            "wp_create_application_password",
            &[
                Value::Int(user_id),
                Value::Array(item.clone()),
                Value::String(new_password.as_bytes().to_vec()),
                Value::Array(args),
            ],
        );

        // WordPress 7.2 default-filters.php hooks wp_application_password_created_notification()
        // onto wp_create_application_password. Best-effort: mail failure never rolls back creation.
        let _ = wp_application_password_created_notification(ctx, user_id, &item);

        Ok((new_password, item))
    }

    /// `WP_Application_Passwords::update_application_password( $user_id, $uuid, $update )`.
    pub fn update_application_password<C: AppPasswordStore>(
        ctx: &mut C,
        user_id: i64,
        uuid: &str,
        new_name: Option<&str>,
    ) -> Result<PhpArray, AppPasswordError> {
        let mut passwords = Self::get_user_application_passwords(ctx, user_id)?;
        let found = passwords.iter().find_map(|(k, v)| match v {
            Value::Array(item) if item_str(item, "uuid").as_deref() == Some(uuid) => {
                Some((k.clone(), item.clone()))
            }
            _ => None,
        });
        let Some((k, mut item)) = found else {
            return Err(AppPasswordError::new(
                "application_password_not_found",
                "Could not find an application password with that id.",
                404,
            ));
        };

        let mut update_arr = PhpArray::new();
        if let Some(raw) = new_name {
            let sanitized = sanitize_name(raw);
            if !sanitized.is_empty() {
                update_arr.insert(key("name"), Value::String(sanitized.as_bytes().to_vec()));
                if item_str(&item, "name").as_deref() != Some(sanitized.as_str()) {
                    item.insert(key("name"), Value::String(sanitized.into_bytes()));
                    passwords.insert(k, Value::Array(item.clone()));
                    let saved = ctx
                        .set_app_passwords_meta(user_id, Value::Array(passwords))
                        .map_err(|e| AppPasswordError::new("db_error", e, 500))?;
                    if !saved {
                        return Err(AppPasswordError::new(
                            "db_error",
                            "Could not save application password.",
                            500,
                        ));
                    }
                }
            }
        }

        do_action(
            ctx,
            "wp_update_application_password",
            &[
                Value::Int(user_id),
                Value::Array(item.clone()),
                Value::Array(update_arr),
            ],
        );
        Ok(item)
    }

    /// `WP_Application_Passwords::delete_application_password( $user_id, $uuid )`.
    pub fn delete_application_password<C: AppPasswordStore>(
        ctx: &mut C,
        user_id: i64,
        uuid: &str,
    ) -> Result<PhpArray, AppPasswordError> {
        let passwords = Self::get_user_application_passwords(ctx, user_id)?;
        let mut deleted_item = None;
        let mut rest = PhpArray::new();
        for (k, v) in passwords.iter() {
            if deleted_item.is_none()
                && let Value::Array(item) = v
                && item_str(item, "uuid").as_deref() == Some(uuid)
            {
                deleted_item = Some(item.clone());
                continue;
            }
            rest.insert(k.clone(), v.clone());
        }
        let Some(item) = deleted_item else {
            return Err(AppPasswordError::new(
                "application_password_not_found",
                "Could not find an application password with that id.",
                404,
            ));
        };
        let saved = ctx
            .set_app_passwords_meta(user_id, Value::Array(rest))
            .map_err(|e| AppPasswordError::new("db_error", e, 500))?;
        if !saved {
            return Err(AppPasswordError::new(
                "db_error",
                "Could not delete application password.",
                500,
            ));
        }
        do_action(
            ctx,
            "wp_delete_application_password",
            &[Value::Int(user_id), Value::Array(item.clone())],
        );
        Ok(item)
    }

    /// `WP_Application_Passwords::delete_all_application_passwords( $user_id )`.
    pub fn delete_all_application_passwords<C: AppPasswordStore>(
        ctx: &mut C,
        user_id: i64,
    ) -> Result<usize, AppPasswordError> {
        let passwords = Self::get_user_application_passwords(ctx, user_id)?;
        if passwords.is_empty() {
            return Ok(0);
        }
        let saved = ctx
            .set_app_passwords_meta(user_id, Value::Array(PhpArray::new()))
            .map_err(|e| AppPasswordError::new("db_error", e, 500))?;
        if !saved {
            return Err(AppPasswordError::new(
                "db_error",
                "Could not delete application passwords.",
                500,
            ));
        }
        let mut count = 0;
        for (_, v) in passwords.iter() {
            do_action(
                ctx,
                "wp_delete_application_password",
                &[Value::Int(user_id), v.clone()],
            );
            count += 1;
        }
        Ok(count)
    }

    /// `WP_Application_Passwords::record_application_password_usage( $user_id, $uuid )`.
    pub fn record_application_password_usage<C: AppPasswordStore>(
        ctx: &mut C,
        user_id: i64,
        uuid: &str,
    ) -> Result<(), AppPasswordError> {
        let mut passwords = Self::get_user_application_passwords(ctx, user_id)?;
        let found = passwords.iter().find_map(|(k, v)| match v {
            Value::Array(item) if item_str(item, "uuid").as_deref() == Some(uuid) => {
                Some((k.clone(), item.clone()))
            }
            _ => None,
        });
        let Some((k, mut item)) = found else {
            return Err(AppPasswordError::new(
                "application_password_not_found",
                "Could not find an application password with that id.",
                404,
            ));
        };
        let now = ctx.app_passwords_now();
        let last_used = item.get(&key("last_used")).map_or(0, Value::to_int);
        if last_used + DAY_IN_SECONDS > now {
            return Ok(());
        }
        item.insert(key("last_used"), Value::Int(now));
        item.insert(
            key("last_ip"),
            ctx.app_passwords_remote_ip()
                .map_or(Value::Null, |ip| Value::String(ip.into_bytes())),
        );
        passwords.insert(k, Value::Array(item));
        let saved = ctx
            .set_app_passwords_meta(user_id, Value::Array(passwords))
            .map_err(|e| AppPasswordError::new("db_error", e, 500))?;
        if !saved {
            return Err(AppPasswordError::new(
                "db_error",
                "Could not save application password.",
                500,
            ));
        }
        Ok(())
    }

    /// Authenticate a `(username, raw_password)` pair against the user's application passwords.
    /// Returns `Ok(None)` when `using_application_passwords` is false (not in use yet),
    /// `Ok(Some((user_id, matched_item)))` on success, or `Err(AppPasswordError)` on failure.
    pub fn authenticate_application_password<C: AppPasswordStore>(
        ctx: &mut C,
        username: &str,
        raw_password: &str,
        available: bool,
    ) -> Result<Option<(i64, PhpArray)>, AppPasswordError> {
        if !ctx
            .is_app_passwords_in_use()
            .map_err(|e| AppPasswordError::new("db_error", e, 500))?
        {
            return Ok(None);
        }
        let user_id = ctx
            .lookup_app_password_user(username)
            .map_err(|e| AppPasswordError::new("db_error", e, 500))?;
        let Some(user_id) = user_id else {
            let looks_like_email = username.contains('@') && username.contains('.');
            return Err(if looks_like_email {
                AppPasswordError::new(
                    "invalid_email",
                    "<strong>Error:</strong> Unknown email address. Check again or try your username.",
                    401,
                )
            } else {
                AppPasswordError::new(
                    "invalid_username",
                    "<strong>Error:</strong> Unknown username. Check again or try your email address.",
                    401,
                )
            });
        };
        if !available {
            return Err(AppPasswordError::new(
                "application_passwords_disabled",
                "Application passwords are not available.",
                401,
            ));
        }
        let cleaned: Vec<u8> = raw_password
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .collect();
        let passwords = Self::get_user_application_passwords(ctx, user_id)?;
        for (_, val) in passwords.iter() {
            let Value::Array(item) = val else {
                continue;
            };
            let hash = item
                .get(&key("password"))
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            if !Self::check_password(&cleaned, &hash) {
                continue;
            }
            if let Some(uuid) = item_str(item, "uuid") {
                let _ = Self::record_application_password_usage(ctx, user_id, &uuid);
            }
            let mut props = PhpArray::new();
            props.insert(key("ID"), Value::Int(user_id));
            let user_obj = Value::Object {
                class: "WP_User".into(),
                properties: props,
            };
            do_action(
                ctx,
                "application_password_did_authenticate",
                &[user_obj, Value::Array(item.clone())],
            );
            return Ok(Some((user_id, item.clone())));
        }
        Err(AppPasswordError::new(
            "incorrect_password",
            "The provided password is an invalid application password.",
            401,
        ))
    }
}

fn build_item(uuid: &str, app_id: &str, name: &str, hashed: Vec<u8>, now: i64) -> PhpArray {
    let mut item = PhpArray::new();
    item.insert(key("uuid"), Value::String(uuid.as_bytes().to_vec()));
    item.insert(key("app_id"), Value::String(app_id.as_bytes().to_vec()));
    item.insert(key("name"), Value::String(name.as_bytes().to_vec()));
    item.insert(key("password"), Value::String(hashed));
    item.insert(key("created"), Value::Int(now));
    item.insert(key("last_used"), Value::Null);
    item.insert(key("last_ip"), Value::Null);
    item
}

fn next_int_key(list: &PhpArray) -> i64 {
    list.iter()
        .filter_map(|(k, _)| match k {
            Key::Int(n) => Some(*n + 1),
            Key::String(_) => None,
        })
        .max()
        .unwrap_or(0)
        .max(0)
}

fn sanitize_name(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn random_alnum(len: usize) -> Result<String, AppPasswordError> {
    // Reuse rejection-sampled uniform CSPRNG generator (no modulo bias, fails closed on RNG error).
    crate::pluggable::generate_password(len).map_err(|_| {
        AppPasswordError::new(
            "application_password_rng_failed",
            "Could not generate a secure application password.",
            500,
        )
    })
}

fn random_uuid4() -> Result<String, AppPasswordError> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|_| {
        AppPasswordError::new(
            "application_password_rng_failed",
            "Could not generate a secure application password identifier.",
            500,
        )
    })?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    ))
}

/// Sends an automated security alert email to a user when a new application password is created.
///
/// Port of WordPress 7.2 `wp-includes/functions.php::wp_application_password_created_notification()`.
///
/// Honors both WordPress 7.2 filters:
/// - `wp_send_application_password_created_email` (default `true`; receives `($send, $user, $new_item)`)
/// - `wp_application_password_created_email` (receives `($email, $user, $new_item)` where `$email`
///   has `to`, `subject`, `message`, `headers`).
pub fn wp_application_password_created_notification<C: AppPasswordStore>(
    ctx: &mut C,
    user_id: i64,
    new_item: &PhpArray,
) -> Result<Option<AppPasswordCreatedEmail>, String> {
    let Some(user) = ctx.get_app_password_user_info(user_id)? else {
        return Ok(None);
    };

    if !is_valid_email(&user.user_email) {
        return Ok(None);
    }

    let Some(app_name) = item_str(new_item, "name").filter(|n| !n.is_empty()) else {
        return Ok(None);
    };

    let mut user_props = PhpArray::new();
    user_props.insert(key("ID"), Value::Int(user.id));
    user_props.insert(
        key("display_name"),
        Value::String(user.display_name.as_bytes().to_vec()),
    );
    user_props.insert(
        key("user_email"),
        Value::String(user.user_email.as_bytes().to_vec()),
    );
    user_props.insert(
        key("user_login"),
        Value::String(user.user_login.as_bytes().to_vec()),
    );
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
        return Ok(None);
    }

    let raw_site_name = ctx.app_passwords_site_name();
    let site_name = decode_specialchars_quotes(&raw_site_name);
    let admin_email = ctx.app_passwords_admin_email();
    let home_url = ctx.app_passwords_home_url();

    let mut email_arr = PhpArray::new();
    email_arr.insert(
        key("to"),
        Value::String(user.user_email.as_bytes().to_vec()),
    );
    email_arr.insert(
        key("subject"),
        Value::String(
            APPLICATION_PASSWORD_CREATED_EMAIL_SUBJECT
                .as_bytes()
                .to_vec(),
        ),
    );
    email_arr.insert(
        key("message"),
        Value::String(
            APPLICATION_PASSWORD_CREATED_EMAIL_TEMPLATE
                .as_bytes()
                .to_vec(),
        ),
    );
    email_arr.insert(key("headers"), Value::String(Vec::new()));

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

    let to = item_str(&filtered_arr, "to").unwrap_or_else(|| user.user_email.clone());
    let subject_tpl = item_str(&filtered_arr, "subject")
        .unwrap_or_else(|| APPLICATION_PASSWORD_CREATED_EMAIL_SUBJECT.to_owned());
    let raw_message = item_str(&filtered_arr, "message")
        .unwrap_or_else(|| APPLICATION_PASSWORD_CREATED_EMAIL_TEMPLATE.to_owned());
    let headers = item_str(&filtered_arr, "headers").unwrap_or_default();

    let message = raw_message
        .replace("###USERNAME###", &user.display_name)
        .replace("###APPLICATION_PASSWORD_NAME###", &app_name)
        .replace("###ADMIN_EMAIL###", &admin_email)
        .replace("###EMAIL###", &user.user_email)
        .replace("###SITENAME###", &site_name)
        .replace("###SITEURL###", &home_url);

    let subject = sprintf_single_str(&subject_tpl, &site_name);

    let email = AppPasswordCreatedEmail {
        to,
        subject,
        message,
        headers,
    };

    ctx.send_app_password_email(&email)?;

    Ok(Some(email))
}

fn is_valid_email(email: &str) -> bool {
    let trimmed = email.trim();
    if trimmed.len() < 3 || trimmed.contains(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = trimmed.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

fn decode_specialchars_quotes(input: &str) -> String {
    input
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn sprintf_single_str(template: &str, arg: &str) -> String {
    if let Some(pos) = template.find("%s") {
        let mut out = String::with_capacity(template.len() + arg.len());
        out.push_str(&template[..pos]);
        out.push_str(arg);
        out.push_str(&template[pos + 2..]);
        out
    } else {
        template.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;
    use wprs_hooks::{Callback, Hooks};

    #[derive(Default)]
    struct MemStore {
        hooks: Hooks<Self>,
        meta: HashMap<i64, Value>,
        in_use: bool,
        now: i64,
        ip: Option<String>,
        users: HashMap<String, i64>,
        user_infos: HashMap<i64, AppPasswordUserInfo>,
        site_name: String,
        admin_email: String,
        home_url: String,
        sent_emails: Vec<AppPasswordCreatedEmail>,
    }

    impl HookContext for MemStore {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    impl AppPasswordStore for MemStore {
        fn get_app_passwords_meta(&mut self, user_id: i64) -> Result<Value, String> {
            Ok(self.meta.get(&user_id).cloned().unwrap_or(Value::Null))
        }
        fn set_app_passwords_meta(
            &mut self,
            user_id: i64,
            passwords: Value,
        ) -> Result<bool, String> {
            self.meta.insert(user_id, passwords);
            Ok(true)
        }
        fn is_app_passwords_in_use(&mut self) -> Result<bool, String> {
            Ok(self.in_use)
        }
        fn mark_app_passwords_in_use(&mut self) -> Result<(), String> {
            self.in_use = true;
            Ok(())
        }
        fn app_passwords_now(&mut self) -> i64 {
            self.now
        }
        fn app_passwords_remote_ip(&self) -> Option<String> {
            self.ip.clone()
        }
        fn lookup_app_password_user(&mut self, username: &str) -> Result<Option<i64>, String> {
            Ok(self.users.get(username).copied())
        }
        fn get_app_password_user_info(
            &mut self,
            user_id: i64,
        ) -> Result<Option<AppPasswordUserInfo>, String> {
            Ok(self.user_infos.get(&user_id).cloned())
        }
        fn app_passwords_site_name(&mut self) -> String {
            self.site_name.clone()
        }
        fn app_passwords_admin_email(&mut self) -> String {
            self.admin_email.clone()
        }
        fn app_passwords_home_url(&mut self) -> String {
            self.home_url.clone()
        }
        fn send_app_password_email(
            &mut self,
            email: &AppPasswordCreatedEmail,
        ) -> Result<bool, String> {
            self.sent_emails.push(email.clone());
            Ok(true)
        }
    }

    #[test]
    fn parse_basic_auth_header_variants() {
        let encoded = base64::engine::general_purpose::STANDARD.encode("alice:ab12 cd34 ef56");
        let hdr = format!("Basic {encoded}");
        assert_eq!(
            WpApplicationPasswords::parse_basic_auth_header(hdr.as_bytes()),
            Some(("alice".into(), "ab12 cd34 ef56".into()))
        );
        assert_eq!(
            WpApplicationPasswords::parse_basic_auth_header(format!("basic {encoded}").as_bytes()),
            Some(("alice".into(), "ab12 cd34 ef56".into()))
        );
        assert_eq!(
            WpApplicationPasswords::parse_basic_auth_header(b"Bearer token123"),
            None
        );
        assert_eq!(
            WpApplicationPasswords::parse_basic_auth_header(b"Basic not-valid-base64!!!"),
            None
        );
    }

    #[test]
    fn lifecycle_create_authenticate_update_delete() {
        let mut store = MemStore {
            now: 1_700_000_000,
            ip: Some("127.0.0.1".into()),
            ..Default::default()
        };
        store.users.insert("admin".into(), 1);

        // Before any password is created, authentication returns Ok(None).
        assert_eq!(
            WpApplicationPasswords::authenticate_application_password(
                &mut store, "admin", "anything", true
            )
            .unwrap(),
            None
        );

        let (plain, item) =
            WpApplicationPasswords::create_and_save(&mut store, 1, "My CLI App", "").unwrap();
        assert_eq!(plain.len(), WpApplicationPasswords::PW_LENGTH);
        assert!(store.in_use);
        let uuid = item_str(&item, "uuid").unwrap();
        assert!(
            WpApplicationPasswords::application_name_exists_for_user(&mut store, 1, "my cli app")
                .unwrap()
        );

        // Chunked password with spaces authenticates and records usage.
        let chunked = WpApplicationPasswords::chunk_password(&plain);
        assert_eq!(chunked.len(), 24 + 5);
        let (uid, matched) = WpApplicationPasswords::authenticate_application_password(
            &mut store, "admin", &chunked, true,
        )
        .unwrap()
        .expect("should authenticate");
        assert_eq!(uid, 1);
        assert_eq!(item_str(&matched, "uuid").as_deref(), Some(uuid.as_str()));

        let reloaded = WpApplicationPasswords::get_user_application_password(&mut store, 1, &uuid)
            .unwrap()
            .unwrap();
        assert_eq!(
            reloaded.get(&key("last_used")),
            Some(&Value::Int(1_700_000_000))
        );
        assert_eq!(item_str(&reloaded, "last_ip").as_deref(), Some("127.0.0.1"));

        // Wrong password fails with incorrect_password (401).
        let err = WpApplicationPasswords::authenticate_application_password(
            &mut store,
            "admin",
            "wrongpassword1234567890",
            true,
        )
        .unwrap_err();
        assert_eq!(err.code, "incorrect_password");
        assert_eq!(err.status, 401);

        // Update name.
        let updated = WpApplicationPasswords::update_application_password(
            &mut store,
            1,
            &uuid,
            Some("Renamed App"),
        )
        .unwrap();
        assert_eq!(item_str(&updated, "name").as_deref(), Some("Renamed App"));

        // Delete single.
        let deleted =
            WpApplicationPasswords::delete_application_password(&mut store, 1, &uuid).unwrap();
        assert_eq!(item_str(&deleted, "uuid").as_deref(), Some(uuid.as_str()));
        assert!(
            WpApplicationPasswords::get_user_application_password(&mut store, 1, &uuid)
                .unwrap()
                .is_none()
        );

        // Create two and delete all.
        WpApplicationPasswords::create_and_save(&mut store, 1, "App A", "").unwrap();
        WpApplicationPasswords::create_and_save(&mut store, 1, "App B", "").unwrap();
        let count =
            WpApplicationPasswords::delete_all_application_passwords(&mut store, 1).unwrap();
        assert_eq!(count, 2);
        assert!(
            WpApplicationPasswords::get_user_application_passwords(&mut store, 1)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn check_password_supports_legacy_bcrypt_and_phpass_hashes() {
        let bcrypt_hash = crate::pluggable::hash_password(b"LegacyAppPass12345678901").unwrap();
        assert!(WpApplicationPasswords::check_password(
            b"LegacyAppPass12345678901",
            &bcrypt_hash
        ));
        assert!(!WpApplicationPasswords::check_password(
            b"WrongAppPass123456789012",
            &bcrypt_hash
        ));
        let fast = wp_fast_hash(b"FastAppPass1234567890123");
        assert!(WpApplicationPasswords::check_password(
            b"FastAppPass1234567890123",
            &fast
        ));
    }

    fn store_with_user() -> MemStore {
        let mut store = MemStore {
            now: 1_700_000_000,
            site_name: "Tom &amp; Jerry&#039;s Blog".into(),
            admin_email: "admin@example.com".into(),
            home_url: "https://example.com".into(),
            ..Default::default()
        };
        store.user_infos.insert(
            7,
            AppPasswordUserInfo {
                id: 7,
                display_name: "Alice Example".into(),
                user_email: "alice@example.com".into(),
                user_login: "alice".into(),
            },
        );
        store
    }

    #[test]
    fn create_application_password_sends_wp_7_2_security_alert_email() {
        let mut store = store_with_user();
        let (_plain, _item) =
            WpApplicationPasswords::create_and_save(&mut store, 7, "Mobile Sync", "").unwrap();

        assert_eq!(store.sent_emails.len(), 1);
        let email = &store.sent_emails[0];
        assert_eq!(email.to, "alice@example.com");
        assert_eq!(
            email.subject,
            "[Tom & Jerry's Blog] Application Password Created"
        );
        assert!(email.message.contains("Hi Alice Example,"));
        assert!(email.message.contains(
            "A new application password was added to your account on Tom & Jerry's Blog. This password allows access to your account via the REST API."
        ));
        assert!(email.message.contains("admin@example.com"));
        assert!(
            email
                .message
                .contains("Application password name: Mobile Sync")
        );
        assert!(email.message.contains("Site: https://example.com"));
        assert!(
            email
                .message
                .contains("This email has been sent to alice@example.com")
        );
        assert!(email.headers.is_empty());
    }

    #[test]
    fn send_filter_false_suppresses_application_password_email() {
        let mut store = store_with_user();
        store.hooks.add(
            "wp_send_application_password_created_email",
            "suppress",
            10,
            Callback {
                function: Arc::new(|_ctx, _args| Value::Bool(false)),
                accepted_args: 3,
            },
        );

        let (_plain, _item) =
            WpApplicationPasswords::create_and_save(&mut store, 7, "CI Token", "").unwrap();
        assert!(store.sent_emails.is_empty());
    }

    #[test]
    fn email_filter_customizes_to_subject_message_and_headers() {
        let mut store = store_with_user();
        store.hooks.add(
            "wp_application_password_created_email",
            "customize",
            10,
            Callback {
                function: Arc::new(|_ctx, args| {
                    let mut arr = match args.first() {
                        Some(Value::Array(a)) => a.clone(),
                        _ => PhpArray::new(),
                    };
                    arr.insert(key("to"), Value::String(b"security@example.com".to_vec()));
                    arr.insert(
                        key("subject"),
                        Value::String(b"Alert (%s): New App Password".to_vec()),
                    );
                    arr.insert(
                        key("message"),
                        Value::String(
                            b"User ###USERNAME### created ###APPLICATION_PASSWORD_NAME### on ###SITEURL###"
                                .to_vec(),
                        ),
                    );
                    arr.insert(
                        key("headers"),
                        Value::String(b"X-Security-Alert: 1".to_vec()),
                    );
                    Value::Array(arr)
                }),
                accepted_args: 3,
            },
        );

        let (_plain, _item) =
            WpApplicationPasswords::create_and_save(&mut store, 7, "Deploy Bot", "").unwrap();
        assert_eq!(store.sent_emails.len(), 1);
        let email = &store.sent_emails[0];
        assert_eq!(email.to, "security@example.com");
        assert_eq!(
            email.subject,
            "Alert (Tom & Jerry's Blog): New App Password"
        );
        assert_eq!(
            email.message,
            "User Alice Example created Deploy Bot on https://example.com"
        );
        assert_eq!(email.headers, "X-Security-Alert: 1");
    }

    #[test]
    fn invalid_email_or_missing_user_skips_notification() {
        let mut store = store_with_user();
        store.user_infos.insert(
            8,
            AppPasswordUserInfo {
                id: 8,
                display_name: "Bad Email".into(),
                user_email: "not-an-email".into(),
                user_login: "bademail".into(),
            },
        );
        WpApplicationPasswords::create_and_save(&mut store, 8, "App 1", "").unwrap();
        WpApplicationPasswords::create_and_save(&mut store, 999, "App 2", "").unwrap();
        assert!(store.sent_emails.is_empty());
    }

    #[test]
    fn random_generators_produce_valid_alnum_and_uuid4() {
        let pw1 = random_alnum(WpApplicationPasswords::PW_LENGTH).unwrap();
        let pw2 = random_alnum(WpApplicationPasswords::PW_LENGTH).unwrap();
        assert_eq!(pw1.len(), WpApplicationPasswords::PW_LENGTH);
        assert!(pw1.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_ne!(pw1, pw2);

        let u1 = random_uuid4().unwrap();
        let u2 = random_uuid4().unwrap();
        assert_eq!(u1.len(), 36);
        assert_eq!(&u1[14..15], "4");
        assert!(matches!(&u1[19..20], "8" | "9" | "a" | "b"));
        assert_ne!(u1, u2);
    }
}
