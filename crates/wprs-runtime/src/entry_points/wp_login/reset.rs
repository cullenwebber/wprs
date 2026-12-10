//! wp-login.php?action=rp / resetpass: the reset-key cookie and its
//! redirect, check_password_reset_key, the reset form and reset_password
//! (wp_set_password, the default_password_nag meta and the administrator
//! notification email, wp_password_change_notification).
use super::{
    Ctx, Login, Result, WpError, admin_notice, esc_attr, esc_url, filter, lossy, option_bytes,
    require_unhooked, site_url, unsupported, wp_login_url,
};
use wprs_feeds::Response;
use wprs_hooks::apply_filters;
use wprs_model::{Field, RowContext};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext;

fn k(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

/// What the action does before the page is rendered.
pub(super) enum Prepared {
    Respond(Response),
    Page(State),
}

/// The reset form or the completion page.
pub(super) struct State {
    rp_login: Vec<u8>,
    rp_key: Vec<u8>,
    errors: WpError,
    done: bool,
}

fn rawurlencode(value: &[u8]) -> String {
    let mut out = String::new();
    for &byte in value {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn stripslashes(value: &[u8]) -> Vec<u8> {
    wprs_formatting::comment::stripslashes(value)
}

fn string(map: &PhpArray, name: &str) -> Result<Option<Vec<u8>>> {
    match map.get(&k(name)) {
        None => Ok(None),
        Some(Value::String(v)) => Ok(Some(v.clone())),
        Some(_) => unsupported(&format!("non-string {name}")),
    }
}

/// A user row looked up by login, as get_user_by( 'login', $login ).
fn user_row(ctx: &mut Ctx, login: &[u8]) -> Result<Option<wprs_query::Row>> {
    use wprs_auth::cookie::SessionStore;
    let Some(user) = ctx.user_by_login(login).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!(
            "SELECT * FROM {prefix}users WHERE ID = {} LIMIT 1",
            user.id
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

fn field(row: &wprs_query::Row, name: &str) -> Vec<u8> {
    wprs_query::wp_query::post_field(row, name)
        .unwrap_or_default()
        .to_vec()
}

/// user.php::check_password_reset_key: Ok(user) or the WP_Error code.
fn check_password_reset_key(
    ctx: &mut Ctx,
    key: &[u8],
    login: &[u8],
) -> Result<std::result::Result<wprs_query::Row, &'static str>> {
    let key: Vec<u8> = key
        .iter()
        .copied()
        .filter(u8::is_ascii_alphanumeric)
        .collect();
    if key.is_empty() || key == b"0" || login.is_empty() || login == b"0" {
        return Ok(Err("invalid_key"));
    }
    let Some(user) = user_row(ctx, login)? else {
        return Ok(Err("invalid_key"));
    };
    let duration =
        apply_filters(ctx, "password_reset_expiration", Value::Int(86_400), &[]).to_int();
    let activation = field(&user, "user_activation_key");
    let (pass_key, expiration) = match activation.iter().position(|b| *b == b':') {
        Some(at) => (
            activation[at + 1..].to_vec(),
            Some(Value::String(activation[..at].to_vec()).to_int() + duration),
        ),
        None => (activation.clone(), None),
    };
    if pass_key.is_empty() || pass_key == b"0" {
        return Ok(Err("invalid_key"));
    }
    let Some(correct) = wprs_auth::fast_hash::wp_verify_fast_hash(&key, &pass_key) else {
        return unsupported("legacy phpass password reset keys");
    };
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    // A zero expiration (the `0:` form) is falsy in PHP.
    let expiration = expiration.filter(|e| *e != 0);
    if correct && expiration.is_some_and(|e| now < e) {
        return Ok(Ok(user));
    } else if correct && expiration.is_some() {
        return Ok(Err("expired_key"));
    }
    if wprs_auth::cookie::constant_time_eq(&activation, &key) || (correct && expiration.is_none()) {
        require_unhooked(ctx, "password_reset_key_expired")?;
        return Ok(Err("expired_key"));
    }
    Ok(Err("invalid_key"))
}

fn format_rp_set_cookie(rp_cookie: &str, value: &str, path: &str, secure: bool) -> String {
    let secure_attr = if secure { "; Secure" } else { "" };
    format!("{rp_cookie}={value}; path={path}{secure_attr}; HttpOnly; SameSite=Lax")
}

fn format_rp_clear_cookie(rp_cookie: &str, expires: &str, path: &str, secure: bool) -> String {
    let secure_attr = if secure { "; Secure" } else { "" };
    format!(
        "{rp_cookie}=%20; expires={expires}; Max-Age=0; path={path}{secure_attr}; HttpOnly; SameSite=Lax"
    )
}

/// The cookie, key check, validation and reset_password() steps.
pub(super) fn prepare(
    ctx: &mut Ctx,
    query_get: &PhpArray,
    post: &PhpArray,
    headers: &mut Vec<(String, String)>,
    secure_cookie: bool,
) -> Result<Prepared> {
    for hook in [
        "validate_password_reset",
        "password_reset",
        "after_password_reset",
        "wp_set_password",
        "resetpass_form",
        "password_hint",
        "wp_hash_password_algorithm",
        "wp_hash_password_options",
        "update_user_metadata",
        "add_user_metadata",
        "sanitize_user_meta_default_password_nag",
        "random_password",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let uri = ctx.request_uri.clone();
    let rp_path = stripslashes(uri.split(|b| *b == b'?').next().unwrap_or_default());
    let site = option_bytes(ctx, "siteurl")?;
    let rp_cookie = format!(
        "wp-resetpass-{}",
        wprs_auth::cookie::CookieNames::new(&site).hash
    );
    let rp_secure = secure_cookie || ctx.is_ssl() || site.starts_with(b"https://");
    if query_get.get(&k("key")).is_some() && query_get.get(&k("login")).is_some() {
        let login = string(query_get, "login")?.unwrap_or_default();
        let key = string(query_get, "key")?.unwrap_or_default();
        let value = [stripslashes(&login), b":".to_vec(), stripslashes(&key)].concat();
        headers.push((
            "Set-Cookie".into(),
            format_rp_set_cookie(
                &rp_cookie,
                &rawurlencode(&value),
                &lossy(&rp_path),
                rp_secure,
            ),
        ));
        // wp_safe_redirect( remove_query_arg( array( 'key', 'login' ) ) ).
        let location = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[
                (b"key".to_vec(), Value::Bool(false)),
                (b"login".to_vec(), Value::Bool(false)),
            ],
            &uri,
        )
        .map_err(|e| format!("{e:?}"))?;
        let admin = super::admin_url(ctx, "", "admin")?;
        let location = crate::login_post::safe_redirect(ctx, &location, &admin)?;
        return super::redirect(ctx, std::mem::take(headers), location, 302).map(Prepared::Respond);
    }
    let cookie = ctx
        .cookies
        .iter()
        .find(|(name, _)| *name == rp_cookie.as_bytes())
        .map(|(_, value)| value.clone());
    let mut rp_login = Vec::new();
    let mut rp_key = Vec::new();
    let user = match cookie {
        Some(value)
            if value
                .iter()
                .position(|b| *b == b':')
                .is_some_and(|at| at > 0) =>
        {
            // $_COOKIE is slashed by wp_magic_quotes; wp_unslash restores it.
            let at = value.iter().position(|b| *b == b':').expect("checked");
            rp_login = value[..at].to_vec();
            rp_key = value[at + 1..].to_vec();
            let mut user = check_password_reset_key(ctx, &rp_key, &rp_login)?;
            if post.get(&k("pass1")).is_some() {
                let Some(posted) = string(post, "rp_key")? else {
                    return unsupported("hash_equals with a missing rp_key");
                };
                if !wprs_auth::cookie::constant_time_eq(&rp_key, &posted) {
                    user = Err("invalid_key");
                }
            }
            user
        }
        _ => Err("invalid_key"),
    };
    let user = match user {
        Ok(user) => user,
        Err(code) => {
            let past = wprs_auth::cookie::AuthContext::now(ctx) - 31_536_000;
            let expires = std::time::UNIX_EPOCH
                + std::time::Duration::from_secs(u64::try_from(past).map_err(|_| "clock")?);
            headers.push((
                "Set-Cookie".into(),
                format_rp_clear_cookie(
                    &rp_cookie,
                    &httpdate::fmt_http_date(expires),
                    &lossy(&rp_path),
                    rp_secure,
                ),
            ));
            let error = if code == "expired_key" {
                "expiredkey"
            } else {
                "invalidkey"
            };
            let location = site_url(
                ctx,
                &format!("wp-login.php?action=lostpassword&error={error}"),
                None,
            )?;
            return super::redirect(ctx, std::mem::take(headers), location, 302)
                .map(Prepared::Respond);
        }
    };
    let mut errors = WpError::default();
    // $_POST stays slashed here, as in wp-login.php.
    let mut pass1 = string(post, "pass1")?;
    if pass1.as_ref().is_some_and(|p| !p.is_empty() && p != b"0") {
        let trimmed = wprs_auth::pluggable::php_trim(pass1.as_ref().expect("set")).to_vec();
        if trimmed.is_empty() || trimmed == b"0" {
            errors.add(
                "password_reset_empty_space",
                super::tr(ctx, "The password cannot be a space or all spaces.")?.into_bytes(),
                false,
            );
        }
        pass1 = Some(trimmed);
    }
    if let Some(p1) = pass1.as_ref().filter(|p| !p.is_empty() && *p != b"0") {
        let pass2 = string(post, "pass2")?.unwrap_or_default();
        if wprs_auth::pluggable::php_trim(&pass2) != p1.as_slice() {
            errors.add(
                "password_reset_mismatch",
                super::tr(ctx, "<strong>Error:</strong> The passwords do not match.")?.into_bytes(),
                false,
            );
        }
    }
    let done = !errors.has_errors() && pass1.as_ref().is_some_and(|p| !p.is_empty() && p != b"0");
    if done {
        reset_password(ctx, &user, pass1.as_ref().expect("set"))?;
    }
    Ok(Prepared::Page(State {
        rp_login,
        rp_key,
        errors,
        done,
    }))
}

/// user.php::reset_password.
fn reset_password(ctx: &mut Ctx, user: &wprs_query::Row, password: &[u8]) -> Result<()> {
    let id = Value::String(field(user, "ID")).to_int();
    let hash = wprs_auth::pluggable::hash_password(password).map_err(|e| e.to_string())?;
    ctx.query_rows("START TRANSACTION")
        .map_err(|e| e.to_string())?;
    let result = (|| -> Result<()> {
        ctx.update_rows(
            "users",
            &[
                ("user_pass", Field::Text(hash)),
                ("user_activation_key", Field::text(b"")),
            ],
            &[("ID", Field::Int(id))],
        )
        .map_err(|e| e.to_string())?;
        // update_user_meta( $id, 'default_password_nag', false ).
        let existing = ctx
            .select_column(
                "usermeta",
                "umeta_id",
                &[
                    ("user_id", Field::Int(id)),
                    ("meta_key", Field::text(b"default_password_nag")),
                ],
                "umeta_id",
            )
            .map_err(|e| e.to_string())?;
        if existing.is_empty() {
            ctx.insert_row(
                "usermeta",
                &[
                    ("user_id", Field::Int(id)),
                    ("meta_key", Field::text(b"default_password_nag")),
                    ("meta_value", Field::text(b"")),
                ],
            )
            .map_err(|e| e.to_string())?;
        } else {
            ctx.update_rows(
                "usermeta",
                &[("meta_value", Field::text(b""))],
                &[
                    ("user_id", Field::Int(id)),
                    ("meta_key", Field::text(b"default_password_nag")),
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        // Explicitly clear all stored session_tokens on password reset.
        ctx.delete_rows(
            "usermeta",
            &[
                ("user_id", Field::Int(id)),
                ("meta_key", Field::text(b"session_tokens")),
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            ctx.query_rows("COMMIT").map_err(|e| e.to_string())?;
            // clean_user_cache and the meta cache: the request object cache.
            ctx.cache.flush();
            // do_action( 'after_password_reset' ): its default callback.
            wp_password_change_notification(ctx, user)
        }
        Err(error) => {
            let _ = ctx.query_rows("ROLLBACK");
            Err(error)
        }
    }
}

/// pluggable.php::wp_password_change_notification( $user ): tells the site
/// administrator, unless the user is the administrator.
fn wp_password_change_notification(ctx: &mut Ctx, user: &wprs_query::Row) -> Result<()> {
    let admin_email = option_bytes(ctx, "admin_email")?;
    if field(user, "user_email").eq_ignore_ascii_case(&admin_email) {
        return Ok(());
    }
    // switch_to_user_locale( $admin_user->ID ) / switch_to_locale( get_locale() ):
    // only the site locale (en_US) is ported.
    let escaped = String::from_utf8(wprs_db::esc_sql(&admin_email))
        .map_err(|_| "non-UTF-8 admin_email".to_string())?;
    let prefix = ctx.table_prefix();
    let admin_locale = ctx
        .query_rows(&format!(
            "SELECT m.meta_value FROM {prefix}users u JOIN {prefix}usermeta m ON m.user_id = u.ID AND m.meta_key = 'locale' WHERE u.user_email = '{escaped}' ORDER BY u.ID, m.umeta_id LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .first()
        .map(|row| field(row, "meta_value"))
        .unwrap_or_default();
    if !admin_locale.is_empty() && admin_locale != b"en_US" {
        return unsupported("notification emails in an administrator locale");
    }
    let user_login = field(user, "user_login");
    let user_email = field(user, "user_email");
    let user_id = Value::String(field(user, "ID")).to_int().max(0) as u64;
    let message = [
        b"Password changed for user: ".as_slice(),
        &user_login,
        b"\r\n",
    ]
    .concat();
    let blogname = option_bytes(ctx, "blogname")?;
    let blogname =
        wprs_mail::notify::wp_specialchars_decode(&blogname, wprs_mail::notify::Quotes::Both);
    let defaults = wprs_mail::notify::email_array(
        admin_email.clone(),
        b"[%s] Password Changed".to_vec(),
        message.clone(),
        Vec::new(),
    );
    let user_obj = wprs_mail::notify::wp_user_object(user_id, &user_login, &user_email);
    let filtered = apply_filters(
        ctx,
        "wp_password_change_notification_email",
        Value::Array(defaults),
        &[user_obj, Value::String(blogname.clone())],
    );
    let to = wprs_mail::notify::email_field_value(&filtered, "to", Value::String(admin_email));
    let subject_tpl = wprs_mail::notify::email_field_bytes(
        &filtered,
        "subject",
        b"[%s] Password Changed".to_vec(),
    );
    let subject = wprs_mail::notify::sprintf_one(&subject_tpl, &blogname);
    let subject =
        wprs_mail::notify::wp_specialchars_decode(&subject, wprs_mail::notify::Quotes::None);
    let message = wprs_mail::notify::email_field_bytes(&filtered, "message", message);
    let headers =
        wprs_mail::notify::email_field_value(&filtered, "headers", Value::String(Vec::new()));
    wprs_mail::wp_mail(
        ctx,
        to,
        Value::String(subject),
        Value::String(message),
        headers,
        Value::Array(PhpArray::new()),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

impl Login {
    /// The reset form, or the completion notice after reset_password().
    pub(super) fn reset_password(&mut self, ctx: &mut Ctx, state: State) -> Result<()> {
        if state.done {
            let login = wp_login_url(ctx)?;
            let login = esc_url(ctx, &login)?;
            let login_str = lossy(&login);
            let done_msg = super::tr(ctx, "Your password has been reset.")?;
            let login_lbl = super::tr(ctx, "Log in")?;
            let message = format!("{done_msg} <a href=\"{login_str}\">{login_lbl}</a>");
            let notice = admin_notice(
                message.as_bytes(),
                "info",
                "",
                &["message", "reset-pass"],
                true,
            )?;
            let title_done = super::tr(ctx, "Password Reset")?;
            self.header(ctx, &title_done, &notice, &WpError::default())?;
            return self.footer(ctx, "");
        }
        self.scripts.enqueue("utils").map_err(|e| e.to_string())?;
        self.scripts
            .enqueue("user-profile")
            .map_err(|e| e.to_string())?;
        let enter_msg = super::tr(ctx, "Enter your new password below or generate one.")?;
        let notice = admin_notice(
            enter_msg.as_bytes(),
            "info",
            "",
            &["message", "reset-pass"],
            true,
        )?;
        let title_reset = super::tr(ctx, "Reset Password")?;
        self.header(ctx, &title_reset, &notice, &state.errors)?;
        let action = site_url(ctx, "wp-login.php?action=resetpass", Some("login_post"))?;
        let action = esc_url(ctx, &action)?;
        let login = esc_attr(ctx, &state.rp_login)?;
        let generated =
            wprs_auth::pluggable::generate_password_special(16).map_err(|e| e.to_string())?;
        let generated = esc_attr(ctx, generated.as_bytes())?;
        let lbl_new_pw = super::tr(ctx, "New password")?;
        let lbl_hide_pw_raw = super::tr(ctx, "Hide password")?;
        let lbl_hide_pw = esc_attr(ctx, lbl_hide_pw_raw.as_bytes())?;
        let lbl_strength = super::tr(ctx, "Strength indicator")?;
        let lbl_weak = super::tr(ctx, "Confirm use of weak password")?;
        let lbl_confirm = super::tr(ctx, "Confirm new password")?;
        let lbl_generate = super::tr(ctx, "Generate Password")?;
        let lbl_save_raw = super::tr(ctx, "Save Password")?;
        let lbl_save = esc_attr(ctx, lbl_save_raw.as_bytes())?;
        let lbl_login = super::tr(ctx, "Log in")?;
        let default_hint = super::tr(
            ctx,
            "Hint: The password should be at least twelve characters long. To make it stronger, use upper and lower case letters, numbers, and symbols like ! \" ? $ % ^ &amp; ).",
        )?;
        self.w("\n\t\t<form name=\"resetpassform\" id=\"resetpassform\" action=\"");
        self.wb(&action);
        self.w("\" method=\"post\" autocomplete=\"off\">\n\t\t\t<input type=\"hidden\" id=\"user_login\" value=\"");
        self.wb(&login);
        self.w("\" autocomplete=\"off\" />\n\n\t\t\t<div class=\"user-pass1-wrap\">\n\t\t\t\t<p>\n\t\t\t\t\t<label for=\"pass1\">");
        self.w(&lbl_new_pw);
        self.w("</label>\n\t\t\t\t</p>\n\n\t\t\t\t<div class=\"wp-pwd\">\n\t\t\t\t\t<input type=\"password\" name=\"pass1\" id=\"pass1\" class=\"input password-input ltr\" size=\"24\" value=\"\" autocomplete=\"new-password\" spellcheck=\"false\" data-reveal=\"1\" data-pw=\"");
        self.wb(&generated);
        self.w("\" aria-describedby=\"pass-strength-result\" />\n\n\t\t\t\t\t<button type=\"button\" class=\"button button-secondary wp-hide-pw hide-if-no-js\" data-toggle=\"0\" aria-label=\"");
        self.wb(&lbl_hide_pw);
        self.w("\">\n\t\t\t\t\t\t<span class=\"dashicons dashicons-hidden\" aria-hidden=\"true\"></span>\n\t\t\t\t\t</button>\n\t\t\t\t\t<div id=\"pass-strength-result\" class=\"hide-if-no-js\" aria-live=\"polite\">");
        self.w(&lbl_strength);
        self.w("</div>\n\t\t\t\t</div>\n\t\t\t\t<div class=\"pw-weak\">\n\t\t\t\t\t<input type=\"checkbox\" name=\"pw_weak\" id=\"pw-weak\" class=\"pw-checkbox\" />\n\t\t\t\t\t<label for=\"pw-weak\">");
        self.w(&lbl_weak);
        self.w("</label>\n\t\t\t\t</div>\n\t\t\t</div>\n\n\t\t\t<p class=\"user-pass2-wrap\">\n\t\t\t\t<label for=\"pass2\">");
        self.w(&lbl_confirm);
        self.w("</label>\n\t\t\t\t<input type=\"password\" name=\"pass2\" id=\"pass2\" class=\"input\" size=\"20\" value=\"\" autocomplete=\"new-password\" spellcheck=\"false\" />\n\t\t\t</p>\n\n\t\t\t<p class=\"description indicator-hint\">");
        let hint = filter(ctx, "password_hint", default_hint.as_bytes(), &[])?;
        self.wb(&hint);
        self.w("</p>\n\n\t\t\t\t\t\t<input type=\"hidden\" name=\"rp_key\" value=\"");
        let key = esc_attr(ctx, &state.rp_key)?;
        self.wb(&key);
        self.w("\" />\n\t\t\t<p class=\"submit reset-pass-submit\">\n\t\t\t\t<button type=\"button\" class=\"button wp-generate-pw hide-if-no-js skip-aria-expanded\">");
        self.w(&lbl_generate);
        self.w("</button>\n\t\t\t\t<input type=\"submit\" name=\"wp-submit\" id=\"wp-submit\" class=\"button button-primary button-large\" value=\"");
        self.wb(&lbl_save);
        self.w("\" />\n\t\t\t</p>\n\t\t</form>\n\n\t\t<p id=\"nav\">\n\t\t\t<a class=\"wp-login-log-in\" href=\"");
        let login_url = wp_login_url(ctx)?;
        let login_url = esc_url(ctx, &login_url)?;
        self.wb(&login_url);
        self.w("\">");
        self.w(&lbl_login);
        self.w("</a>\n\t\t\t");
        self.register_nav(ctx)?;
        self.w("\t\t</p>\n\t\t");
        self.footer(ctx, "pass1")
    }
}

#[cfg(test)]
mod tests {
    use super::{format_rp_clear_cookie, format_rp_set_cookie};

    #[test]
    fn resetpass_cookie_adds_secure_flag_on_https() {
        let http = format_rp_set_cookie("wp-resetpass-abc", "u%3Ak", "/wp-login.php", false);
        assert_eq!(
            http,
            "wp-resetpass-abc=u%3Ak; path=/wp-login.php; HttpOnly; SameSite=Lax"
        );
        let https = format_rp_set_cookie("wp-resetpass-abc", "u%3Ak", "/wp-login.php", true);
        assert_eq!(
            https,
            "wp-resetpass-abc=u%3Ak; path=/wp-login.php; Secure; HttpOnly; SameSite=Lax"
        );

        let clear_http = format_rp_clear_cookie(
            "wp-resetpass-abc",
            "Thu, 01 Jan 1970 00:00:00 GMT",
            "/wp-login.php",
            false,
        );
        assert!(!clear_http.contains("; Secure"));
        assert!(clear_http.contains("; HttpOnly; SameSite=Lax"));
        let clear_https = format_rp_clear_cookie(
            "wp-resetpass-abc",
            "Thu, 01 Jan 1970 00:00:00 GMT",
            "/wp-login.php",
            true,
        );
        assert!(clear_https.contains("; Secure; HttpOnly; SameSite=Lax"));
    }
}
