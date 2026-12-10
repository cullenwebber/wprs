//! wp-admin/user-edit.php's update action (also profile.php's), with
//! edit_user() and wp_update_user()/wp_insert_user() for an existing user,
//! and wp-admin/user-new.php's form and create-user action.
//!
//! An update that fails edit_user()'s checks re-renders the form under its
//! errors. A changed email sends wp_update_user's "Email Changed" notice.
use super::options::{Request, unslash};
use super::page::{self, Admin, lossy};
use super::routes::Screen;
use super::{Result, require_unhooked};
use crate::{Ctx, login};
use wprs_feeds::Response;
use wprs_model::meta::{self, MetaType};
use wprs_php::{Key, Value};
use wprs_query::{QueryContext as _, Row};

fn int(value: &[u8]) -> i64 {
    Value::String(value.to_vec()).to_int()
}

fn field(row: &Row, name: &str) -> Vec<u8> {
    wprs_feeds::content::field(row, name)
}

fn can(ctx: &mut Ctx, cap: &str, args: &[Value]) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), args).map_err(|e| e.to_string())
}

/// PHP addslashes().
fn addslashes(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    for b in value {
        match b {
            b'\'' | b'"' | b'\\' => out.extend([b'\\', *b]),
            0 => out.extend(b"\\0"),
            _ => out.push(*b),
        }
    }
    out
}

/// PHP trim()'s default character list.
fn trim(value: &[u8]) -> Vec<u8> {
    wprs_auth::pluggable::php_trim(value).to_vec()
}

fn fmt_err(e: impl std::fmt::Debug) -> String {
    format!("user field filters: {e:?}")
}

/// sanitize_text_field() of a (slashed) string.
fn text_field(ctx: &mut Ctx, value: &[u8]) -> Result<Vec<u8>> {
    Ok(
        wprs_formatting::text::sanitize_text_field(ctx, Value::String(value.to_vec()))
            .map_err(fmt_err)?
            .to_string_bytes(),
    )
}

/// wp_filter_kses( $data ) under `$hook`: addslashes( wp_kses( stripslashes() ) ).
fn filter_kses(ctx: &mut Ctx, hook: &str, slashed: &[u8]) -> Result<Vec<u8>> {
    let kept = wprs_formatting::kses::kses_context(
        ctx,
        &unslash(slashed),
        &Value::String(hook.as_bytes().to_vec()),
    )
    .map_err(fmt_err)?;
    Ok(addslashes(&kept))
}

/// The pre_user_{display_name,first_name,last_name,nickname} defaults on a
/// slashed value: sanitize_text_field, wp_filter_kses, _wp_specialchars.
fn pre_user_name(ctx: &mut Ctx, hook: &str, slashed: &[u8]) -> Result<Vec<u8>> {
    require_unhooked(ctx, hook)?;
    let value = text_field(ctx, slashed)?;
    let value = filter_kses(ctx, hook, &value)?;
    wprs_formatting::escaping::specialchars(ctx, &value, &Value::Int(0), &Value::Bool(false), false)
        .map_err(fmt_err)
}

/// The fields a request's $_POST carries, slashed.
fn post(request: &Request, name: &str) -> Result<Option<Vec<u8>>> {
    match request.post.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => Ok(Some(s.clone())),
        _ => Ok(None),
    }
}

/// PHP empty() of a string.
fn empty(value: &[u8]) -> bool {
    value.is_empty() || value == b"0"
}

fn user_row(ctx: &mut Ctx, id: i64) -> Result<Option<Row>> {
    if id <= 0 {
        return Ok(None);
    }
    let p = ctx.table_prefix();
    Ok(ctx
        .query_rows(&format!("SELECT * FROM {p}users WHERE ID = {id} LIMIT 1"))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next())
}

/// get_user_meta( $id, $key, true ) as text.
fn meta_text(ctx: &mut Ctx, id: u64, key: &str) -> Result<Vec<u8>> {
    Ok(match page::user_meta(ctx, id, key)? {
        None => Vec::new(),
        Some(Value::String(s)) => s,
        Some(Value::Int(n)) => n.to_string().into_bytes(),
        Some(Value::Float(f)) => Value::Float(f).to_string_bytes(),
        Some(Value::Bool(true)) => b"1".to_vec(),
        Some(_) => Vec::new(),
    })
}

/// Sanitize a posted `url` field the way edit_user() does: empty or `http://`
/// becomes empty; otherwise `sanitize_url()` with an `http://` prefix when no
/// allowed protocol is present.
fn sanitize_posted_url(ctx: &mut Ctx, url: Vec<u8>) -> Result<Vec<u8>> {
    if empty(&url) || url == b"http://" {
        return Ok(Vec::new());
    }
    let sanitized = match wprs_formatting::url::esc_url_raw(ctx, Value::String(url), Value::Null)
        .map_err(|e| format!("sanitize_url: {e:?}"))?
    {
        Value::String(s) => s,
        _ => Vec::new(),
    };
    let protocols = wprs_formatting::protocols::allowed_protocols(ctx)
        .map_err(|e| format!("allowed protocols: {e:?}"))?;
    let lower = sanitized.to_ascii_lowercase();
    let has_protocol = protocols.iter().any(|(_, p)| match p {
        Value::String(p) => {
            lower.starts_with(&p.to_ascii_lowercase()) && lower.get(p.len()) == Some(&b':')
        }
        _ => false,
    });
    if has_protocol {
        Ok(sanitized)
    } else {
        Ok([b"http://".as_slice(), &sanitized].concat())
    }
}

/// pre_user_url: wp_strip_all_tags, sanitize_url, wp_filter_kses.
fn prepare_user_url(ctx: &mut Ctx, raw_url: Vec<u8>) -> Result<Vec<u8>> {
    let url = wprs_formatting::text::strip_all_tags::<std::convert::Infallible>(
        &Value::String(raw_url),
        false,
    )
    .map_err(fmt_err)?;
    let url = match wprs_formatting::url::esc_url_raw(ctx, Value::String(url), Value::Null)
        .map_err(|e| format!("sanitize_url: {e:?}"))?
    {
        Value::String(s) => s,
        _ => Vec::new(),
    };
    filter_kses(ctx, "pre_user_url", &url)
}

fn valid_locale(value: &[u8]) -> bool {
    !value.is_empty()
        && value.len() <= 20
        && value
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

/// The values edit_user() collects for an update, slashed as $_POST is.
#[derive(Default)]
struct Edit {
    role: Option<Vec<u8>>,
    user_email: Option<Vec<u8>>,
    /// The new plain password (edit_user's $pass1), hashed by wp_update_user.
    user_pass: Option<Vec<u8>>,
    user_url: Option<Vec<u8>>,
    first_name: Option<Vec<u8>>,
    last_name: Option<Vec<u8>>,
    nickname: Option<Vec<u8>>,
    display_name: Option<Vec<u8>>,
    description: Option<Vec<u8>>,
    locale: Option<Vec<u8>>,
    rich_editing: Vec<u8>,
    syntax_highlighting: Vec<u8>,
    infinite_scrolling: Vec<u8>,
    admin_color: Vec<u8>,
    show_admin_bar_front: Vec<u8>,
    comment_shortcuts: Vec<u8>,
    use_ssl: bool,
}

const MSG_INVALID_EMAIL: &str = "<strong>Error:</strong> The email address is not correct.";

/// What edit_user() produced instead of an update.
enum Failure {
    /// A wp_die() page.
    Die(Response),
    /// The WP_Error messages user-edit.php prints above the form.
    Errors(Vec<&'static str>),
}

/// edit_user( $user_id ) for an existing user: the auth cookies to set when
/// the update ran. The branches that mail in a user locale refuse before the
/// first write.
fn edit_user(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
    user_id: i64,
    old: &Row,
) -> Result<std::result::Result<Vec<String>, Failure>> {
    for hook in [
        "check_passwords",
        "illegal_user_logins",
        "user_profile_update_errors",
        "user_contactmethods",
        "wp_set_password",
        "pre_user_login",
        "pre_user_nicename",
        "pre_user_email",
        "pre_user_url",
        "pre_user_description",
        "wp_pre_insert_user_data",
        "insert_user_meta",
        "insert_custom_user_meta",
        "profile_update",
        "clean_user_cache",
        "editable_roles",
        "update_user_metadata",
        "update_user_meta",
        "updated_user_meta",
        "add_user_metadata",
        "add_user_meta",
        "added_user_meta",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let mut edit = Edit::default();
    // edit_user()'s WP_Error messages, in the order they are added.
    let mut errors: Vec<&'static str> = Vec::new();
    // $_POST is slashed in WordPress: pass1 and pass2 are hashed and compared slashed.
    let pass1 = post(request, "pass1")?
        .map(|p| addslashes(&trim(&p)))
        .unwrap_or_default();
    let pass2 = post(request, "pass2")?
        .map(|p| addslashes(&trim(&p)))
        .unwrap_or_default();
    if let Some(role) = post(request, "role")?
        && admin.can(ctx, "promote_users")?
        && can(ctx, "promote_user", &[Value::Int(user_id)])?
    {
        let new_role = text_field(ctx, &role)?;
        let roles = super::users::editable_roles(ctx)?;
        let known = roles
            .iter()
            .find(|(r, _, _)| r.as_bytes() == new_role.as_slice());
        if !empty(&new_role) && known.is_none() {
            return Ok(Err(Failure::Die(super::screens::die(
                ctx,
                admin,
                "Sorry, you are not allowed to give users that role.",
                None,
                403,
            )?)));
        }
        let promotes = known.is_some_and(|(_, _, caps)| {
            caps.get(&Key::from_bytes(b"promote_users".to_vec()))
                .is_some_and(Value::to_bool)
        });
        let current = i64::try_from(admin.user_id).map_err(|_| "user IDs past i64")?;
        if current != user_id || promotes {
            edit.role = Some(new_role);
        }
    }
    if let Some(email) = post(request, "email")? {
        let email = unslash(&email);
        if wprs_formatting::email::is_email(ctx, &email).to_bool() {
            edit.user_email = Some(email);
        } else {
            errors.push(MSG_INVALID_EMAIL);
        }
    }
    if let Some(url) = post(request, "url")? {
        edit.user_url = Some(sanitize_posted_url(ctx, url)?);
    }
    for (name, slot) in [
        ("first_name", &mut edit.first_name),
        ("last_name", &mut edit.last_name),
        ("nickname", &mut edit.nickname),
        ("display_name", &mut edit.display_name),
    ] {
        if let Some(value) = post(request, name)? {
            *slot = Some(text_field(ctx, &value)?);
        }
    }
    if let Some(description) = post(request, "description")? {
        edit.description = Some(trim(&description));
    }
    if let Some(locale) = post(request, "locale")? {
        let locale = text_field(ctx, &locale)?;
        let locale = match locale.as_slice() {
            b"site-default" => Vec::new(),
            b"" => b"en_US".to_vec(),
            other => {
                let languages = super::profile::available_languages(ctx)?;
                let candidate = unslash(other);
                if candidate == b"en_US"
                    || languages
                        .iter()
                        .any(|l| l.as_bytes() == candidate.as_slice())
                {
                    locale
                } else {
                    Vec::new()
                }
            }
        };
        edit.locale = Some(locale);
    }
    let flag = |request: &Request, name: &str, on: &[u8]| -> Result<bool> {
        Ok(post(request, name)?.is_some_and(|v| v == on))
    };
    edit.rich_editing = if flag(request, "rich_editing", b"false")? {
        b"false".to_vec()
    } else {
        b"true".to_vec()
    };
    edit.syntax_highlighting = if flag(request, "syntax_highlighting", b"false")? {
        b"false".to_vec()
    } else {
        b"true".to_vec()
    };
    edit.infinite_scrolling = if flag(request, "infinite_scrolling", b"false")? {
        b"false".to_vec()
    } else {
        b"true".to_vec()
    };
    edit.admin_color = match post(request, "admin_color")? {
        Some(color) => text_field(ctx, &color)?,
        None => b"modern".to_vec(),
    };
    edit.show_admin_bar_front = if post(request, "admin_bar_front")?.is_some() {
        b"true".to_vec()
    } else {
        b"false".to_vec()
    };
    edit.comment_shortcuts = if flag(request, "comment_shortcuts", b"true")? {
        b"true".to_vec()
    } else {
        Vec::new()
    };
    edit.use_ssl = post(request, "use_ssl")?.is_some_and(|v| !empty(&v));
    // The nickname check.
    if edit.nickname.as_ref().is_none_or(|n| empty(n)) {
        errors.push("<strong>Error:</strong> Please enter a nickname.");
    }
    // The password checks: a backslash, then the two fields differing.
    if unslash(&pass1).contains(&b'\\') {
        errors.push("<strong>Error:</strong> Passwords may not contain the character \"\\\".");
    }
    if pass1 != pass2 {
        errors.push("<strong>Error:</strong> Passwords do not match. Please enter the same password in both password fields.");
    }
    if !empty(&pass1) {
        // $user->user_pass = $pass1 (the trimmed, slashed $_POST value).
        edit.user_pass = Some(pass1.clone());
    }
    // The email checks: only a valid address was copied from $_POST.
    let old_email = field(old, "user_email");
    match &edit.user_email {
        None => errors.push("<strong>Error:</strong> Please enter an email address."),
        Some(email) => {
            if let Some(owner) =
                wprs_model::user::email_exists(ctx, email).map_err(|e| e.to_string())?
                && owner as i64 != user_id
            {
                errors.push("<strong>Error:</strong> This email is already registered. Please choose another one.");
            }
        }
    }
    if !errors.is_empty() {
        return Ok(Err(Failure::Errors(errors)));
    }
    let email = edit
        .user_email
        .clone()
        .ok_or("edit_user() without an email after its checks")?;
    // wp_update_user(): an email that differs from the slashed stored one
    // sends the email change notice to the old address.
    let new_email = if email != addslashes(&old_email) {
        Some(unslash(&email))
    } else {
        None
    };
    if let Err(msg) = update_user(ctx, user_id, old, &edit, new_email.as_deref())? {
        return Ok(Err(Failure::Errors(vec![msg])));
    }
    if edit.user_pass.is_some() {
        send_password_change_email(ctx, old)?;
    }
    if let Some(new_email) = new_email {
        send_email_change_email(ctx, old, &new_email)?;
    }
    // wp_update_user(): a changed password of the signed-in user re-issues
    // their auth cookies (clear, then set with the current session token).
    let mut cookies = Vec::new();
    if edit.user_pass.is_some()
        && user_id == i64::try_from(admin.user_id).map_err(|_| "user IDs past i64")?
    {
        let uid = u64::try_from(user_id).map_err(|_| "negative user ID")?;
        cookies = wprs_rest::auth_cookies::refresh(ctx, uid).map_err(|e| e.to_string())?;
    }
    Ok(Ok(cookies))
}

/// wp_update_user() then wp_insert_user()'s update branch, for the fields
/// edit_user() sets. `$user` merges the slashed stored fields under the
/// edited ones.
fn update_user(
    ctx: &mut Ctx,
    user_id: i64,
    old: &Row,
    edit: &Edit,
    new_email: Option<&[u8]>,
) -> Result<std::result::Result<(), &'static str>> {
    let uid = u64::try_from(user_id).map_err(|_| "negative user ID")?;
    let stored = |ctx: &mut Ctx, key: &str| -> Result<Vec<u8>> {
        Ok(addslashes(&meta_text(ctx, uid, key)?))
    };
    let raw_login = field(old, "user_login");
    let sanitized_login =
        wprs_formatting::slug::sanitize_user::<_, std::convert::Infallible>(ctx, &raw_login, true)
            .map_err(fmt_err)?;
    let trimmed_login = trim(&sanitized_login);
    let login = if trimmed_login.is_empty() {
        raw_login.clone()
    } else {
        trimmed_login
    };
    // The nicename: sanitize_user(), sanitize_title() of the stored one,
    // deduplicating with -2, -3, ... if another user holds it.
    let old_nicename = field(old, "user_nicename");
    let nicename_base = if old_nicename.is_empty() {
        String::from_utf8_lossy(&login)
            .chars()
            .take(50)
            .collect::<String>()
            .into_bytes()
    } else {
        wprs_formatting::slug::sanitize_user::<_, std::convert::Infallible>(
            ctx,
            &old_nicename,
            true,
        )
        .map_err(fmt_err)?
    };
    let mut nicename = wprs_formatting::slug::sanitize_title::<_, std::convert::Infallible>(
        ctx,
        &nicename_base,
        b"",
    )
    .map_err(fmt_err)?;
    if nicename.is_empty() {
        nicename = old_nicename.clone();
    }
    if String::from_utf8_lossy(&nicename).chars().count() > 50 {
        nicename = String::from_utf8_lossy(&nicename)
            .chars()
            .take(50)
            .collect::<String>()
            .into_bytes();
    }
    let p = ctx.table_prefix();
    let nicename_taken = |ctx: &mut Ctx, candidate: &[u8]| -> Result<bool> {
        let taken = ctx
            .query_column(&format!(
                "SELECT ID FROM {p}users WHERE user_nicename = '{}' AND user_login != '{}' LIMIT 1",
                lossy(&wprs_db::esc_sql(candidate)),
                lossy(&wprs_db::esc_sql(&raw_login))
            ))
            .map_err(|e| e.to_string())?;
        Ok(!taken.is_empty())
    };
    if !nicename.is_empty() && nicename_taken(ctx, &nicename)? {
        let mut suffix = 2usize;
        loop {
            let suffix_text = suffix.to_string();
            let base_len = 49usize.saturating_sub(suffix_text.len());
            let mut candidate: Vec<u8> = String::from_utf8_lossy(&nicename)
                .chars()
                .take(base_len)
                .collect::<String>()
                .into_bytes();
            candidate.push(b'-');
            candidate.extend_from_slice(suffix_text.as_bytes());
            if !nicename_taken(ctx, &candidate)? {
                nicename = candidate;
                break;
            }
            suffix += 1;
        }
    }
    // pre_user_url: wp_strip_all_tags, sanitize_url, wp_filter_kses.
    let raw_url = match &edit.user_url {
        Some(url) => url.clone(),
        None => addslashes(&field(old, "user_url")),
    };
    let url = prepare_user_url(ctx, raw_url)?;
    if String::from_utf8_lossy(&url).chars().count() > 100 {
        return Ok(Err("User URL may not be longer than 100 characters."));
    }
    // Meta values, slashed until update_user_meta() unslashes them.
    let nickname = match &edit.nickname {
        Some(n) if !empty(n) => n.clone(),
        _ => addslashes(&login),
    };
    let nickname = pre_user_name(ctx, "pre_user_nickname", &nickname)?;
    let text = |ctx: &mut Ctx, edited: &Option<Vec<u8>>, key: &str| -> Result<Vec<u8>> {
        let value = match edited {
            Some(v) => v.clone(),
            None => stored(ctx, key)?,
        };
        Ok(if empty(&value) { Vec::new() } else { value })
    };
    let first_name = text(ctx, &edit.first_name, "first_name")?;
    let first_name = pre_user_name(ctx, "pre_user_first_name", &first_name)?;
    let last_name = text(ctx, &edit.last_name, "last_name")?;
    let last_name = pre_user_name(ctx, "pre_user_last_name", &last_name)?;
    let display_name = match &edit.display_name {
        Some(d) if !empty(d) => d.clone(),
        Some(_) => addslashes(&login),
        None => {
            let d = addslashes(&field(old, "display_name"));
            if empty(&d) { addslashes(&login) } else { d }
        }
    };
    let display_name = pre_user_name(ctx, "pre_user_display_name", &display_name)?;
    let description = text(ctx, &edit.description, "description")?;
    let description = filter_kses(ctx, "pre_user_description", &description)?;
    let or_true = |v: &[u8]| {
        if empty(v) {
            b"true".to_vec()
        } else {
            v.to_vec()
        }
    };
    let comment_shortcuts = if empty(&edit.comment_shortcuts) || edit.comment_shortcuts == b"false"
    {
        b"false".to_vec()
    } else {
        b"true".to_vec()
    };
    let admin_color = if empty(&edit.admin_color) {
        b"modern".to_vec()
    } else {
        edit.admin_color.clone()
    };
    let admin_color: Vec<u8> = admin_color
        .into_iter()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'_' | b'.' | b'-' | b'@'))
        .collect();
    let locale = match &edit.locale {
        Some(l) => l.clone(),
        None => stored(ctx, "locale")?,
    };
    let meta_values: Vec<(&str, Vec<u8>)> = vec![
        ("nickname", nickname),
        ("first_name", first_name),
        ("last_name", last_name),
        ("description", description),
        ("rich_editing", or_true(&edit.rich_editing)),
        ("syntax_highlighting", or_true(&edit.syntax_highlighting)),
        ("infinite_scrolling", or_true(&edit.infinite_scrolling)),
        ("comment_shortcuts", comment_shortcuts),
        ("admin_color", admin_color),
        (
            "use_ssl",
            if edit.use_ssl {
                b"1".to_vec()
            } else {
                b"0".to_vec()
            },
        ),
        ("show_admin_bar_front", or_true(&edit.show_admin_bar_front)),
        ("locale", locale),
    ];
    // The users row: wp_unslash() of the compacted fields. A changed email
    // (pre_user_email) clears the activation key; the password is unchanged.
    let display_name = unslash(&display_name);
    let url = unslash(&url);
    let mut email_set = String::new();
    if nicename != old_nicename && !nicename.is_empty() {
        email_set.push_str(&format!(
            ", `user_nicename` = '{}'",
            lossy(&wprs_db::esc_sql(&nicename))
        ));
    }
    match new_email {
        Some(email) => {
            let email = wprs_model::user::pre_user_email(ctx, email).map_err(|e| e.to_string())?;
            email_set.push_str(&format!(
                ", `user_email` = '{}', `user_activation_key` = ''",
                lossy(&wprs_db::esc_sql(&email))
            ));
        }
        None => {
            if let Some(submitted) = &edit.user_email {
                let clean = wprs_model::user::pre_user_email(ctx, &unslash(submitted))
                    .map_err(|e| e.to_string())?;
                if clean != field(old, "user_email") {
                    email_set.push_str(&format!(
                        ", `user_email` = '{}'",
                        lossy(&wprs_db::esc_sql(&clean))
                    ));
                }
            }
        }
    }
    if let Some(password) = &edit.user_pass {
        // wp_update_user(): wp_hash_password() of the new password, then the
        // wp_set_password action (refused when hooked).
        let hash = wprs_auth::pluggable::hash_password(password).map_err(|_| "password hash")?;
        email_set.push_str(&format!(
            ", `user_pass` = '{}'",
            lossy(&wprs_db::esc_sql(&hash))
        ));
        if new_email.is_none() {
            email_set.push_str(", `user_activation_key` = ''");
        }
    }
    ctx.query_rows(&format!(
        "UPDATE `{p}users` SET `user_url` = '{}', `display_name` = '{}'{email_set} WHERE `ID` = {user_id}",
        lossy(&wprs_db::esc_sql(&url)),
        lossy(&wprs_db::esc_sql(&display_name))
    ))
    .map_err(|e| e.to_string())?;
    for (key, value) in meta_values {
        meta::update(
            ctx,
            MetaType::User,
            uid,
            key.as_bytes(),
            Value::String(unslash(&value)),
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(role) = &edit.role {
        wprs_model::user::set_role(ctx, uid, role).map_err(|e| e.to_string())?;
    }
    // profile_update: default_password_nag_edit_user clears default_password_nag
    // when the user's password is changed.
    if edit.user_pass.is_some() {
        meta::delete(ctx, MetaType::User, uid, b"default_password_nag")
            .map_err(|e| e.to_string())?;
        let prefixed = format!("{p}default_password_nag");
        meta::delete(ctx, MetaType::User, uid, prefixed.as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(Ok(()))
}

/// user.php::send_confirmation_on_profile_email() for a valid, unused new
/// address (`email` is the slashed $_POST value, as the source uses it).
fn send_confirmation_on_profile_email(ctx: &mut Ctx, old: &Row, email: &[u8]) -> Result<()> {
    use wprs_mail::notify::{Quotes, wp_specialchars_decode};
    // The errors land in the global $errors, which edit_user()'s return
    // value replaces: the profile saves with its current email, silently.
    if !wprs_formatting::email::is_email(ctx, email).to_bool() {
        return Ok(());
    }
    if wprs_model::user::email_exists(ctx, email)
        .map_err(|e| e.to_string())?
        .is_some()
    {
        delete_new_email_meta(ctx, int(&field(old, "ID")))?;
        return Ok(());
    }
    for hook in [
        "update_user_metadata",
        "add_user_metadata",
        "sanitize_user_meta__new_email",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let user_id = u64::try_from(int(&field(old, "ID"))).map_err(|_| "negative user ID")?;
    // md5( $_POST['email'] . time() . wp_rand() ).
    let mut random = [0u8; 4];
    getrandom::fill(&mut random).map_err(|_| "random source".to_string())?;
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let seed = [
        email,
        now.to_string().as_bytes(),
        u32::from_le_bytes(random).to_string().as_bytes(),
    ]
    .concat();
    let hash = wprs_php::functions::md5_hex(&seed);
    let mut pending = wprs_php::PhpArray::new();
    pending.insert(
        Key::from_bytes(b"hash".to_vec()),
        Value::String(hash.clone().into_bytes()),
    );
    pending.insert(
        Key::from_bytes(b"newemail".to_vec()),
        Value::String(email.to_vec()),
    );
    meta::update(
        ctx,
        MetaType::User,
        user_id,
        b"_new_email",
        Value::Array(pending.clone()),
    )
    .map_err(|e| e.to_string())?;
    let sitename =
        wp_specialchars_decode(&super::page::option_bytes(ctx, "blogname")?, Quotes::Both);
    let admin_url = login::admin_url(ctx, &format!("profile.php?newuseremail={hash}"), "admin")?;
    let admin_url = page::esc_url(ctx, &admin_url)?;
    let home = login::home_url(ctx, "")?;
    let email_text = b"Howdy ###USERNAME###,\n\nYou recently requested to have the email address on your account changed.\n\nIf this is correct, please click on the following link to change it:\n###ADMIN_URL###\n\nYou can safely ignore and delete this email if you do not want to\ntake this action.\n\nThis email has been sent to ###EMAIL###\n\nRegards,\nAll at ###SITENAME###\n###SITEURL###".to_vec();
    let mut content = wprs_mail::notify::value_to_bytes(wprs_hooks::apply_filters(
        ctx,
        "new_user_email_content",
        Value::String(email_text),
        &[Value::Array(pending)],
    ));
    for (needle, with) in [
        (b"###USERNAME###".as_slice(), field(old, "user_login")),
        (b"###ADMIN_URL###", admin_url.into_bytes()),
        (b"###EMAIL###", email.to_vec()),
        (b"###SITENAME###", sitename.clone()),
        (b"###SITEURL###", home),
    ] {
        content = str_replace(&content, needle, &with);
    }
    let subject = [b"[".as_slice(), &sitename, b"] Email Change Request"].concat();
    wprs_mail::wp_mail(
        ctx,
        Value::String(email.to_vec()),
        Value::String(subject),
        Value::String(content),
        Value::String(Vec::new()),
        Value::Array(wprs_php::PhpArray::new()),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// delete_user_meta( $user_id, '_new_email' ).
fn delete_new_email_meta(ctx: &mut Ctx, user_id: i64) -> Result<()> {
    for hook in [
        "delete_user_metadata",
        "delete_user_meta",
        "deleted_user_meta",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let p = ctx.table_prefix();
    ctx.query_rows(&format!(
        "DELETE FROM `{p}usermeta` WHERE `user_id` = {user_id} AND `meta_key` = '_new_email'"
    ))
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Redirect to `profile.php?error=new-email` so WordPress's standard error
/// notice is displayed when email confirmation fails.
fn redirect_new_email_error(ctx: &mut Ctx, admin: &Admin) -> Result<Response> {
    let location = login::admin_url(ctx, "profile.php", "admin")?;
    let location = super::terms::add_args(
        ctx,
        &[("error", Value::String(b"new-email".to_vec()))],
        &location,
    )?;
    let headers = page::response_headers(ctx, admin)?;
    login::redirect(ctx, headers, location, 302)
}

/// user-edit.php's newuseremail branch: wp_update_user( { ID, user_email
/// => esc_html( trim( newemail ) ) } ), delete the _new_email meta and
/// redirect.
fn confirm_new_email(
    ctx: &mut Ctx,
    admin: &Admin,
    user_id: i64,
    old: &Row,
    newemail: &[u8],
) -> Result<Response> {
    for hook in [
        "pre_user_login",
        "pre_user_nicename",
        "pre_user_email",
        "pre_user_url",
        "pre_user_display_name",
        "pre_user_nickname",
        "pre_user_first_name",
        "pre_user_last_name",
        "pre_user_description",
        "wp_pre_insert_user_data",
        "insert_user_meta",
        "insert_custom_user_meta",
        "profile_update",
        "wp_update_user",
        "clean_user_cache",
        "update_user_metadata",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let p = ctx.table_prefix();
    // esc_html( trim( $new_email['newemail'] ) ).
    let new_email = page::esc_html(ctx, &trim(newemail))?.into_bytes();
    let stored = wprs_model::user::pre_user_email(ctx, &new_email).map_err(|e| e.to_string())?;
    if stored.is_empty()
        || wprs_model::user::email_exists(ctx, &stored)
            .map_err(|e| e.to_string())?
            .is_some_and(|owner| owner as i64 != user_id)
    {
        return redirect_new_email_error(ctx, admin);
    }
    ctx.query_rows(&format!(
        "UPDATE `{p}users` SET `user_email` = '{}', `user_activation_key` = '' WHERE `ID` = {user_id}",
        lossy(&wprs_db::esc_sql(&stored))
    ))
    .map_err(|e| e.to_string())?;
    send_email_change_email(ctx, old, &new_email)?;
    delete_new_email_meta(ctx, user_id)?;
    let location = login::admin_url(ctx, "profile.php", "admin")?;
    let location = super::terms::add_args(
        ctx,
        &[("updated", Value::String(b"true".to_vec()))],
        &location,
    )?;
    let headers = page::response_headers(ctx, admin)?;
    login::redirect(ctx, headers, location, 302)
}

enum CreateFailure {
    Die(&'static str),
    Errors(Vec<String>),
}

/// edit_user() for a new user (user-new.php createuser on a single site):
/// validates all fields, runs wp_insert_user(), saves optional profile
/// fields/meta and locale, and sends new user notifications.
fn create_user_inner(
    ctx: &mut Ctx,
    can_promote: bool,
    request: &Request,
) -> Result<std::result::Result<u64, CreateFailure>> {
    for hook in [
        "check_passwords",
        "user_profile_update_errors",
        "edit_user_created_user",
        "validate_username",
        "illegal_user_logins",
        "editable_roles",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let mut role = None;
    if let Some(posted) = post(request, "role")?
        && can_promote
    {
        let new_role = text_field(ctx, &posted)?;
        let roles = super::users::editable_roles(ctx)?;
        if !empty(&new_role)
            && !roles
                .iter()
                .any(|(r, _, _)| r.as_bytes() == new_role.as_slice())
        {
            return Ok(Err(CreateFailure::Die(
                "Sorry, you are not allowed to give users that role.",
            )));
        }
        role = Some(new_role);
    }
    let mut errors: Vec<String> = Vec::new();
    let raw_login = post(request, "user_login")?.unwrap_or_default();
    // sanitize_user( wp_unslash( $_POST['user_login'] ), true ).
    let login = wprs_formatting::slug::sanitize_user::<_, std::convert::Infallible>(
        ctx,
        &unslash(&raw_login),
        true,
    )
    .map_err(fmt_err)?;
    // validate_username( $_POST['user_login'] ) of the slashed value.
    let strict =
        wprs_formatting::slug::sanitize_user::<_, std::convert::Infallible>(ctx, &raw_login, true)
            .map_err(fmt_err)?;
    if trim(&raw_login).is_empty() {
        errors.push("<strong>Error:</strong> Please enter a username.".to_string());
    } else if login.is_empty() || strict != raw_login || strict.is_empty() {
        errors.push("<strong>Error:</strong> This username is invalid because it uses illegal characters. Please enter a valid username.".to_string());
    } else if login.len() > 60 {
        errors.push(
            "<strong>Error:</strong> Username may not be longer than 60 characters.".to_string(),
        );
    } else if wprs_model::user::username_exists(ctx, &login)
        .map_err(|e| e.to_string())?
        .is_some()
    {
        errors.push("<strong>Error:</strong> This username is already registered. Please choose another one.".to_string());
    }
    let email = unslash(&post(request, "email")?.unwrap_or_default());
    if trim(&email).is_empty() {
        errors.push("<strong>Error:</strong> Please enter an email address.".to_string());
    } else if !wprs_formatting::email::is_email(ctx, &email).to_bool() {
        errors.push(MSG_INVALID_EMAIL.to_string());
    } else if wprs_model::user::email_exists(ctx, &email)
        .map_err(|e| e.to_string())?
        .is_some()
    {
        errors
            .push("<strong>Error:</strong> This email address is already registered.".to_string());
    }
    // $_POST is slashed in WordPress: pass1 and pass2 are hashed and compared slashed.
    let pass1 = post(request, "pass1")?
        .map(|p| addslashes(&trim(&p)))
        .unwrap_or_default();
    let pass2 = post(request, "pass2")?
        .map(|p| addslashes(&trim(&p)))
        .unwrap_or_default();
    if pass1.is_empty() {
        errors.push("<strong>Error:</strong> Please enter a password.".to_string());
    }
    if unslash(&pass1).contains(&b'\\') {
        errors.push(
            "<strong>Error:</strong> Passwords may not contain the character \"\\\".".to_string(),
        );
    }
    if pass1 != pass2 {
        errors.push(
            "<strong>Error:</strong> Please enter the same password in both password fields."
                .to_string(),
        );
    }
    let user_url = if let Some(url) = post(request, "url")? {
        let sanitized = sanitize_posted_url(ctx, url)?;
        let prepared = prepare_user_url(ctx, sanitized)?;
        if String::from_utf8_lossy(&prepared).chars().count() > 100 {
            errors.push(
                "<strong>Error:</strong> User URL may not be longer than 100 characters."
                    .to_string(),
            );
            Vec::new()
        } else {
            unslash(&prepared)
        }
    } else {
        Vec::new()
    };
    if !errors.is_empty() {
        return Ok(Err(CreateFailure::Errors(errors)));
    }
    let first_name = if let Some(v) = post(request, "first_name")? {
        let v = text_field(ctx, &v)?;
        if empty(&v) {
            Vec::new()
        } else {
            unslash(&pre_user_name(ctx, "pre_user_first_name", &v)?)
        }
    } else {
        Vec::new()
    };
    let last_name = if let Some(v) = post(request, "last_name")? {
        let v = text_field(ctx, &v)?;
        if empty(&v) {
            Vec::new()
        } else {
            unslash(&pre_user_name(ctx, "pre_user_last_name", &v)?)
        }
    } else {
        Vec::new()
    };
    let nickname = if let Some(v) = post(request, "nickname")? {
        let v = text_field(ctx, &v)?;
        if empty(&v) {
            Vec::new()
        } else {
            unslash(&pre_user_name(ctx, "pre_user_nickname", &v)?)
        }
    } else {
        Vec::new()
    };
    let display_name = if let Some(v) = post(request, "display_name")? {
        let v = text_field(ctx, &v)?;
        if empty(&v) {
            Vec::new()
        } else {
            unslash(&pre_user_name(ctx, "pre_user_display_name", &v)?)
        }
    } else {
        Vec::new()
    };
    let description = if let Some(v) = post(request, "description")? {
        let v = trim(&v);
        if empty(&v) {
            Vec::new()
        } else {
            unslash(&filter_kses(ctx, "pre_user_description", &v)?)
        }
    } else {
        Vec::new()
    };
    let locale = if let Some(v) = post(request, "locale")? {
        let loc = unslash(&text_field(ctx, &v)?);
        match loc.as_slice() {
            b"site-default" => Vec::new(),
            b"" => b"en_US".to_vec(),
            other if valid_locale(other) => other.to_vec(),
            _ => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let notify_user = request
        .post
        .get(&Key::from_bytes(b"send_user_notification".to_vec()))
        .is_some();
    // wp_insert_user( $user ): the password is edit_user's (slashed) $pass1.
    let user_id = match wprs_model::user::insert_user(ctx, &login, &pass1, &email) {
        Ok(id) => id,
        Err(wprs_model::ModelError::Invalid(_, msg)) => {
            return Ok(Err(CreateFailure::Errors(vec![format!(
                "<strong>Error:</strong> {msg}"
            )])));
        }
        Err(e) => return Err(e.to_string()),
    };
    // Save optional user meta fields.
    for (key, value) in [
        ("first_name", &first_name),
        ("last_name", &last_name),
        ("nickname", &nickname),
        ("description", &description),
    ] {
        if !value.is_empty() {
            meta::update(
                ctx,
                MetaType::User,
                user_id,
                key.as_bytes(),
                Value::String(value.clone()),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    let resolved_display_name = if !display_name.is_empty() {
        display_name
    } else if !first_name.is_empty() && !last_name.is_empty() {
        [first_name.as_slice(), b" ", last_name.as_slice()].concat()
    } else if !first_name.is_empty() {
        first_name
    } else if !last_name.is_empty() {
        last_name
    } else {
        login.clone()
    };
    if !user_url.is_empty() || resolved_display_name != login {
        let p = ctx.table_prefix();
        ctx.query_rows(&format!(
            "UPDATE `{p}users` SET `user_url` = '{}', `display_name` = '{}' WHERE `ID` = {user_id}",
            lossy(&wprs_db::esc_sql(&user_url)),
            lossy(&wprs_db::esc_sql(&resolved_display_name))
        ))
        .map_err(|e| e.to_string())?;
    }
    // user_register's admin-filters.php callback (wp-admin only):
    // WP_Internal_Pointers::dismiss_pointers_for_new_users.
    meta::add(
        ctx,
        MetaType::User,
        user_id,
        b"dismissed_wp_pointers",
        Value::String(Vec::new()),
        false,
    )
    .map_err(|e| e.to_string())?;
    if let Some(role) = role {
        wprs_model::user::set_role(ctx, user_id, &role).map_err(|e| e.to_string())?;
    }
    // do_action( 'edit_user_created_user', $user_id, $notify ).
    crate::login::register::wp_new_user_notification(ctx, user_id, notify_user)?;
    // Persist user locale after notifications so require_site_locale does not
    // reject non-en_US locales on newly created users.
    if !locale.is_empty() {
        meta::update(
            ctx,
            MetaType::User,
            user_id,
            b"locale",
            Value::String(locale),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(Ok(user_id))
}

/// Creates a user from POST parameters (the create path of `edit_user()`).
/// Returns `Ok(Ok(user_id))` on success, or `Ok(Err(message))` when the
/// requested role is not editable or validation fails (for AJAX callers).
pub(crate) fn create_user_id(
    ctx: &mut Ctx,
    can_promote: bool,
    request: &Request,
) -> Result<std::result::Result<u64, &'static str>> {
    match create_user_inner(ctx, can_promote, request)? {
        Ok(id) => Ok(Ok(id)),
        Err(CreateFailure::Die(msg)) => Ok(Err(msg)),
        Err(CreateFailure::Errors(_)) => Ok(Err("Could not create user.")),
    }
}

fn create_user(ctx: &mut Ctx, admin: &mut Admin, request: &Request) -> Result<Response> {
    let can_promote = admin.can(ctx, "promote_users")?;
    let user_id = match create_user_inner(ctx, can_promote, request)? {
        Ok(id) => id,
        Err(CreateFailure::Die(msg)) => return super::screens::die(ctx, admin, msg, None, 403),
        Err(CreateFailure::Errors(errors)) => return new_user_form(ctx, admin, request, &errors),
    };
    let location = if admin.can(ctx, "list_users")? {
        format!("users.php?update=add&id={user_id}").into_bytes()
    } else {
        b"user-new.php?update=add".to_vec()
    };
    let headers = page::response_headers(ctx, admin)?;
    login::redirect(ctx, headers, location, 302)
}

fn row_to_slashed_user_array(old: &Row) -> wprs_php::PhpArray {
    let mut arr = wprs_php::PhpArray::new();
    for (col, val) in old {
        if let Some(bytes) = val {
            arr.insert(
                Key::from_bytes(col.as_bytes().to_vec()),
                Value::String(addslashes(bytes)),
            );
        }
    }
    arr
}

/// wp_update_user()'s password change notice: "[site] Password Changed" to
/// the user's (old) address.
pub fn send_password_change_email(ctx: &mut Ctx, old: &Row) -> Result<()> {
    use wprs_mail::notify::{
        Quotes, email_array, email_field_bytes, email_field_value, sprintf_one,
        wp_specialchars_decode,
    };
    let user_arr = row_to_slashed_user_array(old);
    let user_val = Value::Array(user_arr.clone());
    let userdata_val = Value::Array(user_arr);
    let send = wprs_hooks::apply_filters(
        ctx,
        "send_password_change_email",
        Value::Bool(true),
        &[user_val.clone(), userdata_val.clone()],
    )
    .to_bool();
    if !send {
        return Ok(());
    }
    let blog_name =
        wp_specialchars_decode(&super::page::option_bytes(ctx, "blogname")?, Quotes::Both);
    let login = addslashes(&field(old, "user_login"));
    let email = addslashes(&field(old, "user_email"));
    let admin_email = super::page::option_bytes(ctx, "admin_email")?;
    let home = crate::login::home_url(ctx, "")?;
    let pass_change_text = b"Hi ###USERNAME###,\n\nThis notice confirms that your password was changed on ###SITENAME###.\n\nIf you did not change your password, please contact the Site Administrator at\n###ADMIN_EMAIL###\n\nThis email has been sent to ###EMAIL###\n\nRegards,\nAll at ###SITENAME###\n###SITEURL###".to_vec();
    let defaults = email_array(
        email.clone(),
        b"[%s] Password Changed".to_vec(),
        pass_change_text.clone(),
        Vec::new(),
    );
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "password_change_email",
        Value::Array(defaults),
        &[user_val, userdata_val],
    );
    let to = email_field_value(&filtered, "to", Value::String(email.clone()));
    let subject_tpl = email_field_bytes(&filtered, "subject", b"[%s] Password Changed".to_vec());
    let mut message = email_field_bytes(&filtered, "message", pass_change_text);
    let headers = email_field_value(&filtered, "headers", Value::String(Vec::new()));
    for (needle, with) in [
        (b"###USERNAME###".as_slice(), login.as_slice()),
        (b"###ADMIN_EMAIL###", &admin_email),
        (b"###EMAIL###", &email),
        (b"###SITENAME###", &blog_name),
        (b"###SITEURL###", &home),
    ] {
        message = str_replace(&message, needle, with);
    }
    let subject = sprintf_one(&subject_tpl, &blog_name);
    wprs_mail::wp_mail(
        ctx,
        to,
        Value::String(subject),
        Value::String(message),
        headers,
        Value::Array(wprs_php::PhpArray::new()),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// wp_update_user()'s email change notice: "[site] Email Changed" to the
/// old address.
pub fn send_email_change_email(ctx: &mut Ctx, old: &Row, new_email: &[u8]) -> Result<()> {
    use wprs_mail::notify::{
        Quotes, email_array, email_field_bytes, email_field_value, sprintf_one,
        wp_specialchars_decode,
    };
    let user_arr = row_to_slashed_user_array(old);
    let mut userdata_arr = user_arr.clone();
    userdata_arr.insert(
        Key::from_bytes(b"user_email".to_vec()),
        Value::String(new_email.to_vec()),
    );
    let user_val = Value::Array(user_arr);
    let userdata_val = Value::Array(userdata_arr);
    let send = wprs_hooks::apply_filters(
        ctx,
        "send_email_change_email",
        Value::Bool(true),
        &[user_val.clone(), userdata_val.clone()],
    )
    .to_bool();
    if !send {
        return Ok(());
    }
    let blog_name =
        wp_specialchars_decode(&super::page::option_bytes(ctx, "blogname")?, Quotes::Both);
    // $user is add_magic_quotes() of the stored row.
    let login = addslashes(&field(old, "user_login"));
    let old_email = addslashes(&field(old, "user_email"));
    let admin_email = super::page::option_bytes(ctx, "admin_email")?;
    let home = crate::login::home_url(ctx, "")?;
    let email_change_text = b"Hi ###USERNAME###,\n\nThis notice confirms that your email address on ###SITENAME### was changed to ###NEW_EMAIL###.\n\nIf you did not change your email, please contact the Site Administrator at\n###ADMIN_EMAIL###\n\nThis email has been sent to ###EMAIL###\n\nRegards,\nAll at ###SITENAME###\n###SITEURL###".to_vec();
    let defaults = email_array(
        old_email.clone(),
        b"[%s] Email Changed".to_vec(),
        email_change_text.clone(),
        Vec::new(),
    );
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "email_change_email",
        Value::Array(defaults),
        &[user_val, userdata_val],
    );
    let to = email_field_value(&filtered, "to", Value::String(old_email.clone()));
    let subject_tpl = email_field_bytes(&filtered, "subject", b"[%s] Email Changed".to_vec());
    let mut message = email_field_bytes(&filtered, "message", email_change_text);
    let headers = email_field_value(&filtered, "headers", Value::String(Vec::new()));
    for (needle, with) in [
        (b"###USERNAME###".as_slice(), login.as_slice()),
        (b"###ADMIN_EMAIL###", &admin_email),
        (b"###NEW_EMAIL###", new_email),
        (b"###EMAIL###", &old_email),
        (b"###SITENAME###", &blog_name),
        (b"###SITEURL###", &home),
    ] {
        message = str_replace(&message, needle, with);
    }
    let subject = sprintf_one(&subject_tpl, &blog_name);
    wprs_mail::wp_mail(
        ctx,
        to,
        Value::String(subject),
        Value::String(message),
        headers,
        Value::Array(wprs_php::PhpArray::new()),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn str_replace(text: &[u8], needle: &[u8], with: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with(needle) {
            out.extend_from_slice(with);
            i += needle.len();
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    out
}

/// The screens this module serves.
pub(crate) const SCREENS: &[Screen] = &[
    Screen::get_post("user-edit.php", serve),
    Screen::get_post("user-new.php", |ctx, _, query| user_new(ctx, query)),
];

/// user-edit.php (and profile.php through it): the update action, and the
/// die pages a GET reaches before the form.
pub(crate) fn serve(ctx: &mut Ctx, pagenow: &'static str, query: &str) -> Result<Response> {
    let request = Request::parse(ctx, query)?;
    let mut admin = match super::screens::bootstrap(ctx, pagenow, "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    for hook in [
        "personal_options_update",
        "edit_user_profile_update",
        "wp_is_application_passwords_available",
        "wp_is_application_passwords_available_for_user",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let request_text = |name: &str| -> Result<Vec<u8>> {
        match request.request_value(name) {
            Some(Value::String(s)) => Ok(s),
            _ => Ok(Vec::new()),
        }
    };
    let action = request_text("action")?;
    let action = if empty(&action) {
        Vec::new()
    } else {
        text_field(ctx, &action)?
    };
    let raw_id = request_text("user_id")?;
    let mut user_id = if empty(&raw_id) {
        0
    } else {
        Value::String(raw_id).to_int().abs()
    };
    let current = i64::try_from(admin.user_id).map_err(|_| "user IDs past i64")?;
    let profile = pagenow == "profile.php" || user_id == current;
    if user_id == 0 && profile {
        user_id = current;
    }
    let old = if user_id == 0 {
        None
    } else {
        user_row(ctx, user_id)?
    };
    let Some(old) = old else {
        return super::screens::die(ctx, &admin, "Invalid user ID.", None, 500);
    };
    // sanitize_url( $_REQUEST['wp_http_referer'] ), then remove_query_arg(
    // array( 'update', 'delete_count', 'user_id' ) ).
    let referer = request_text("wp_http_referer")?;
    let referer = if empty(&referer) {
        Vec::new()
    } else {
        let clean =
            match wprs_formatting::url::esc_url_raw(ctx, Value::String(referer), Value::Null)
                .map_err(|e| format!("sanitize_url: {e:?}"))?
            {
                Value::String(s) => s,
                _ => Vec::new(),
            };
        super::terms::remove_args(ctx, &["update", "delete_count", "user_id"], &clean)?
    };
    if profile && let Some(link) = request.get.get(&Key::from_bytes(b"newuseremail".to_vec())) {
        // The emailed link: hash_equals() against the stored _new_email.
        let Value::String(link) = link.clone() else {
            return redirect_new_email_error(ctx, &admin);
        };
        if !empty(&link) {
            let stored = page::user_meta(ctx, current as u64, "_new_email")?;
            let pending = match &stored {
                Some(Value::Array(pending)) => Some((
                    pending.get(&Key::from_bytes(b"hash".to_vec())).cloned(),
                    pending.get(&Key::from_bytes(b"newemail".to_vec())).cloned(),
                )),
                _ => None,
            };
            return match pending {
                Some((Some(Value::String(hash)), Some(Value::String(newemail))))
                    if wprs_auth::cookie::constant_time_eq(&hash, &link) =>
                {
                    confirm_new_email(ctx, &admin, current, &old, &newemail)
                }
                _ => redirect_new_email_error(ctx, &admin),
            };
        }
    }
    if profile
        && let Some(Value::String(dismiss)) = request.get.get(&Key::from_bytes(b"dismiss".to_vec()))
        && *dismiss == format!("{current}_new_email").into_bytes()
    {
        if let Some(response) = super::terms::check_admin_referer(
            ctx,
            &admin,
            &request,
            &format!("dismiss-{current}_new_email"),
            "_wpnonce",
        )? {
            return Ok(response);
        }
        delete_new_email_meta(ctx, current)?;
        let location = login::admin_url(ctx, "profile.php", "admin")?;
        let location = super::terms::add_args(
            ctx,
            &[("updated", Value::String(b"true".to_vec()))],
            &location,
        )?;
        let headers = page::response_headers(ctx, &admin)?;
        return login::redirect(ctx, headers, location, 302);
    }
    if action == b"update" {
        if let Some(response) = super::terms::check_admin_referer(
            ctx,
            &admin,
            &request,
            &format!("update-user_{user_id}"),
            "_wpnonce",
        )? {
            return Ok(response);
        }
        if !can(ctx, "edit_user", &[Value::Int(user_id)])? {
            return super::screens::die(
                ctx,
                &admin,
                "Sorry, you are not allowed to edit this user.",
                None,
                500,
            );
        }
        let mut request = request;
        if profile {
            // send_confirmation_on_profile_email (personal_options_update):
            // a different email stores _new_email, mails a confirmation to
            // the new address and puts the current one back in $_POST.
            if let Some(email) = post(&request, "email")?
                && email != field(&old, "user_email")
            {
                send_confirmation_on_profile_email(ctx, &old, &email)?;
                request.post.insert(
                    Key::from_bytes(b"email".to_vec()),
                    Value::String(field(&old, "user_email")),
                );
            }
        }
        let cookies = match edit_user(ctx, &mut admin, &request, user_id, &old)? {
            Ok(cookies) => cookies,
            Err(Failure::Die(response)) => return Ok(response),
            // The update case falls through to the form on validation errors.
            Err(Failure::Errors(errors)) => {
                return super::screens::user_edit_form(
                    ctx,
                    admin,
                    user_id as u64,
                    profile,
                    &referer,
                    query,
                    &errors,
                );
            }
        };
        if !ctx.plugin_extensions.meta_boxes.is_empty() {
            let boxes = ctx.plugin_extensions.meta_boxes_for("user");
            for mb in boxes {
                if let Some(save) = mb.save_post {
                    save(ctx, user_id, &request.post);
                }
            }
        }
        // add_query_arg( 'updated', true, get_edit_user_link( $user_id ) ).
        require_unhooked(ctx, "get_edit_user_link")?;
        require_unhooked(ctx, "edit_profile_url")?;
        let link = if user_id == current {
            login::admin_url(ctx, "profile.php", "admin")?
        } else {
            let base = login::admin_url(ctx, "user-edit.php", "admin")?;
            super::terms::add_args(ctx, &[("user_id", Value::Int(user_id))], &base)?
        };
        let mut location = super::terms::add_args(ctx, &[("updated", Value::Bool(true))], &link)?;
        if !referer.is_empty() {
            let encoded = wprs_formatting::query_arg::urlencode(&referer);
            location = super::terms::add_args(
                ctx,
                &[("wp_http_referer", Value::String(encoded))],
                &location,
            )?;
        }
        let mut headers = page::response_headers(ctx, &admin)?;
        headers.extend(cookies.into_iter().map(|c| ("Set-Cookie".to_string(), c)));
        return login::redirect(ctx, headers, location, 302);
    }
    if !can(ctx, "edit_user", &[Value::Int(user_id)])? {
        return super::screens::die(
            ctx,
            &admin,
            "Sorry, you are not allowed to edit this user.",
            None,
            500,
        );
    }
    super::screens::user_edit_form(ctx, admin, user_id as u64, profile, &referer, query, &[])
}

/// user-new.php's single-site Add User screen.
fn new_user_form(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
    errors: &[String],
) -> Result<Response> {
    for hook in ["user_new_form_tag", "user_new_form", "random_password"] {
        require_unhooked(ctx, hook)?;
    }
    admin.title = "Add User".into();
    admin.parent_file = "users.php".into();
    admin.submenu_file = Some("user-new.php".into());
    admin.screen.id = "user".into();
    admin.screen.base = "user".into();
    admin.screen_action = "add".into();
    admin.screen.add_help(("overview".into(), "Overview".into(), concat!(
        "<p>To add a new user to your site, fill in the form on this screen and click the Add User button at the bottom.</p>",
        "<p>New users are automatically assigned a password, which they can change after logging in. You can view or edit the assigned password by clicking the Show Password button. The username cannot be changed once the user has been added.</p>",
        "<p>By default, new users will receive an email letting them know they&#8217;ve been added as a user for your site. This email will also contain a password reset link. Uncheck the box if you do not want to send the new user a welcome email.</p>",
        "<p>Remember to click the Add User button at the bottom of this screen when you are finished.</p>",
    ).into()));
    admin.screen.add_help(("user-roles".into(), "User Roles".into(), concat!(
        "<p>Here is a basic overview of the different user roles and the permissions associated with each one:</p><ul>",
        "<li>Subscribers can read comments/comment/receive newsletters, etc. but cannot create regular site content.</li>",
        "<li>Contributors can write and manage their posts but not publish posts or upload media files.</li>",
        "<li>Authors can publish and manage their own posts, and are able to upload files.</li>",
        "<li>Editors can publish posts, manage posts as well as manage other people&#8217;s posts, etc.</li>",
        "<li>Administrators have access to all the administration features.</li></ul>",
    ).into()));
    admin
        .screen
        .set_help_sidebar(super::profile::user_help_sidebar(
            "users-add-new-screen",
            "Documentation on Adding New Users",
        ));
    admin.enqueue_script("wp-ajax-response")?;
    admin.enqueue_script("user-profile")?;

    let menu = super::menu::output(ctx, admin)?;
    let mut body = page::header(ctx, admin, &menu)?;
    let mut notices = String::new();
    if !errors.is_empty() {
        notices.push_str("<div class=\"error\"><ul>");
        for err in errors {
            notices.push_str(&format!("<li>{err}</li>"));
        }
        notices.push_str("</ul></div>");
    } else if matches!(request.get.get_bytes(b"update"), Some(Value::String(update)) if update == b"add")
    {
        notices.push_str(
            r#"<div id="message" class="notice updated is-dismissible"><p>User added.</p></div>"#,
        );
    }
    let nonce = super::profile::nonce_field(ctx, "create-user", "_wpnonce_create-user")?;
    let languages = super::profile::available_languages(ctx)?;
    let password =
        wprs_auth::pluggable::generate_password_special(24).map_err(|e| e.to_string())?;
    let password = page::esc_attr(ctx, password.as_bytes())?;
    let creating = !errors.is_empty();
    let posted_attr = |ctx: &mut Ctx, name: &str| -> Result<String> {
        if !creating {
            return Ok(String::new());
        }
        match post(request, name)? {
            Some(v) => page::esc_attr(ctx, &unslash(&v)),
            None => Ok(String::new()),
        }
    };
    let val_login = posted_attr(ctx, "user_login")?;
    let val_email = posted_attr(ctx, "email")?;
    let val_first = posted_attr(ctx, "first_name")?;
    let val_last = posted_attr(ctx, "last_name")?;
    let val_url = posted_attr(ctx, "url")?;
    let notify_checked = if !creating
        || request
            .post
            .get(&Key::from_bytes(b"send_user_notification".to_vec()))
            .is_some()
    {
        " checked='checked'"
    } else {
        ""
    };
    let language_row = if !languages.is_empty() {
        let selected_locale = if creating {
            post(request, "locale")?
                .map(|v| lossy(&unslash(&v)))
                .unwrap_or_else(|| "site-default".to_string())
        } else {
            "site-default".to_string()
        };
        let dropdown =
            super::profile::dropdown_languages(ctx, "locale", "locale", &selected_locale, true)?;
        format!(
            r#"<tr class="form-field user-language-wrap">
            <th scope="row"><label for="locale">Language<span class="dashicons dashicons-translation" aria-hidden="true"></span></label></th>
            <td>{dropdown}</td>
        </tr>"#
        )
    } else {
        String::new()
    };
    let roles = if admin.can(ctx, "promote_users")? {
        let selected_role = if creating {
            match post(request, "role")? {
                Some(r) => lossy(&unslash(&r)),
                None => lossy(&page::option_bytes(ctx, "default_role")?),
            }
        } else {
            lossy(&page::option_bytes(ctx, "default_role")?)
        };
        let options = super::users::dropdown_roles(ctx, &selected_role)?;
        format!(
            r#"<tr class="form-field">
            <th scope="row"><label for="role">Role</label></th>
            <td><select name="role" id="role">{options}</select></td>
        </tr>"#
        )
    } else {
        String::new()
    };
    let content = format!(
        r#"
<div class="wrap">
<h1 id="add-new-user">
Add User</h1>
{notices}
<div id="ajax-response"></div>
<p>Create a brand new user and add them to this site.</p>
<form method="post" name="createuser" id="createuser" class="validate" novalidate="novalidate">
<input name="action" type="hidden" value="createuser" />
{nonce}
<table class="form-table" role="presentation">
    <tr class="form-field form-required">
        <th scope="row"><label for="user_login">Username <span class="description">(required)</span></label></th>
        <td><input name="user_login" type="text" id="user_login" class="ltr" value="{val_login}" aria-required="true" autocapitalize="none" autocorrect="off" autocomplete="off" maxlength="60" /></td>
    </tr>
    <tr class="form-field form-required">
        <th scope="row"><label for="email">Email <span class="description">(required)</span></label></th>
        <td><input name="email" type="email" id="email" value="{val_email}" /></td>
    </tr>
    <tr class="form-field">
        <th scope="row"><label for="first_name">First Name </label></th>
        <td><input name="first_name" type="text" id="first_name" value="{val_first}" /></td>
    </tr>
    <tr class="form-field">
        <th scope="row"><label for="last_name">Last Name </label></th>
        <td><input name="last_name" type="text" id="last_name" value="{val_last}" /></td>
    </tr>
    <tr class="form-field">
        <th scope="row"><label for="url">Website</label></th>
        <td><input name="url" type="url" id="url" class="code" value="{val_url}" /></td>
    </tr>
    {language_row}
    <tr class="form-field form-required user-pass1-wrap">
        <th scope="row"><label for="pass1">
            Password
            <span class="description hide-if-js">(required)</span>
        </label></th>
        <td>
            <input type="hidden" value=" " /><!-- #24364 workaround -->
            <button type="button" class="button wp-generate-pw hide-if-no-js">Generate password</button>
            <div class="wp-pwd">
                <div class="password-input-wrapper">
                    <input type="password" name="pass1" id="pass1" class="regular-text ltr" autocomplete="new-password" spellcheck="false" data-reveal="1" data-pw="{password}" aria-describedby="pass-strength-result" />
                    <div style="display:none" id="pass-strength-result" aria-live="polite"></div>
                </div>
                <button type="button" class="button wp-hide-pw user-new-password-toggle hide-if-no-js" data-toggle="0" aria-label="Hide password">
                    <span class="dashicons dashicons-hidden" aria-hidden="true"></span>
                    <span class="text">Hide</span>
                </button>
            </div>
        </td>
    </tr>
    <tr class="form-field form-required user-pass2-wrap hide-if-js">
        <th scope="row"><label for="pass2">Repeat Password <span class="description">(required)</span></label></th>
        <td>
            <input type="password" name="pass2" id="pass2" autocomplete="new-password" spellcheck="false" aria-describedby="pass2-desc" />
            <p class="description" id="pass2-desc">Type the password again.</p>
        </td>
    </tr>
    <tr class="pw-weak">
        <th>Confirm Password</th>
        <td><label>
            <input type="checkbox" name="pw_weak" class="pw-checkbox" />
            Confirm use of weak password
        </label></td>
    </tr>
    <tr>
        <th scope="row">Send User Notification</th>
        <td>
            <input type="checkbox" name="send_user_notification" id="send_user_notification" value="1"{notify_checked} />
            <label for="send_user_notification">Send the new user an email about their account</label>
        </td>
    </tr>
    {roles}
</table>
<p class="submit"><input type="submit" name="createuser" id="createusersub" class="button button-primary" value="Add User" /></p>
</form>
</div>
"#
    );
    body.extend(content.into_bytes());
    body.extend(page::footer(ctx, admin)?);
    let headers = page::response_headers(ctx, admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// user-new.php: permissions, form rendering, and the createuser submission.
pub(crate) fn user_new(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let request = Request::parse(ctx, query)?;
    let admin = match super::screens::bootstrap(ctx, "user-new.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let mut admin = admin;
    if !admin.can(ctx, "create_users")? {
        return super::terms::permission_die(
            ctx,
            &admin,
            "Sorry, you are not allowed to create users.",
        );
    }
    let action = match request.request_value("action") {
        Some(Value::String(a)) => a,
        _ => Vec::new(),
    };
    match action.as_slice() {
        b"adduser" => {
            if let Some(response) = super::terms::check_admin_referer(
                ctx,
                &admin,
                &request,
                "add-user",
                "_wpnonce_add-user",
            )? {
                return Ok(response);
            }
            super::screens::die(
                ctx,
                &admin,
                "You cannot add users to this network.",
                None,
                400,
            )
        }
        b"createuser" => {
            if let Some(response) = super::terms::check_admin_referer(
                ctx,
                &admin,
                &request,
                "create-user",
                "_wpnonce_create-user",
            )? {
                return Ok(response);
            }
            if !admin.can(ctx, "create_users")? {
                return super::terms::permission_die(
                    ctx,
                    &admin,
                    "Sorry, you are not allowed to create users.",
                );
            }
            create_user(ctx, &mut admin, &request)
        }
        _ => new_user_form(ctx, &mut admin, &request, &[]),
    }
}
