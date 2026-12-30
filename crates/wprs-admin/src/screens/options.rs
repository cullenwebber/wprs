//! wp-admin/options.php: the settings form handler (action=update) for the
//! General Settings page.
use super::page::{Admin, lossy, option};
use super::{Result, require_unhooked};
use crate::Ctx;
use wprs_feeds::Response;
use wprs_php::{Key, PhpArray, Value};

fn get(array: &PhpArray, name: &str) -> Option<Value> {
    array
        .get(&Key::from_bytes(name.as_bytes().to_vec()))
        .cloned()
}

fn bytes(array: &PhpArray, name: &str) -> Option<Vec<u8>> {
    match get(array, name) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

/// PHP empty() of a request string.
fn empty(value: Option<&Vec<u8>>) -> bool {
    value.is_none_or(|v| v.is_empty() || v == b"0")
}

/// stripslashes() for values wp_magic_quotes() slashed.
pub fn unslash(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    let mut i = 0;
    while i < value.len() {
        if value[i] == b'\\' {
            i += 1;
            match value.get(i) {
                Some(b'0') => out.push(0),
                Some(&b) => out.push(b),
                None => {}
            }
        } else {
            out.push(value[i]);
        }
        i += 1;
    }
    out
}

/// stripslashes_deep() for values wp_magic_quotes() slashed.
fn unslash_value(value: Value) -> Value {
    match value {
        Value::String(v) => Value::String(unslash(&v)),
        Value::Array(arr) => {
            let mut out = PhpArray::new();
            for (k, v) in arr.iter() {
                out.insert(k.clone(), unslash_value(v.clone()));
            }
            Value::Array(out)
        }
        other => other,
    }
}

/// Write an option directly when core's `sanitize_option` refuses a dependent
/// core option (such as non-empty `WPLANG`).
fn save_option_direct(ctx: &mut Ctx, name: &str, value: Value) -> Result<bool> {
    use wprs_options::{OptionsContext as _, OptionsWriteContext as _};
    let bytes = wprs_php::storage::encode_stored(&value)
        .map_err(|_| "Could not encode option value".to_string())?;
    let existing = ctx
        .option_value(name.as_bytes())
        .map_err(|e| e.to_string())?;
    let changed = match existing {
        Some(old) if old == bytes => false,
        Some(_) => ctx
            .update_option_row(name.as_bytes(), &bytes, None)
            .map_err(|e| e.to_string())?,
        None => ctx
            .insert_option_row(name.as_bytes(), &bytes, b"auto")
            .map_err(|e| e.to_string())?,
    };
    if changed {
        ctx.cache().invalidate_shared_options();
        let _ = ctx
            .cache()
            .delete(&Value::String(b"alloptions".to_vec()), b"options");
        let _ = ctx
            .cache()
            .delete(&Value::String(b"notoptions".to_vec()), b"options");
        let _ = ctx
            .cache()
            .delete(&Value::String(name.as_bytes().to_vec()), b"options");
    }
    Ok(changed)
}

/// PHP trim()'s default character list.
pub fn trim(value: &[u8]) -> &[u8] {
    let ws = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0B);
    let start = value.iter().position(|b| !ws(b)).unwrap_or(value.len());
    let end = value.iter().rposition(|b| !ws(b)).map_or(start, |e| e + 1);
    &value[start..end]
}

/// The base options of the General Settings page in $allowed_options['general'].
const GENERAL_BASE: [&str; 10] = [
    "blogname",
    "blogdescription",
    "site_icon",
    "gmt_offset",
    "date_format",
    "time_format",
    "start_of_week",
    "timezone_string",
    "WPLANG",
    "new_admin_email",
];

/// $allowed_options['reading'] for a UTF-8 site.
const READING: [&str; 7] = [
    "posts_per_page",
    "posts_per_rss",
    "rss_use_excerpt",
    "show_on_front",
    "page_on_front",
    "page_for_posts",
    "blog_public",
];

/// $allowed_options['discussion'].
const DISCUSSION: [&str; 25] = [
    "default_pingback_flag",
    "default_ping_status",
    "default_comment_status",
    "comments_notify",
    "moderation_notify",
    "comment_moderation",
    "require_name_email",
    "comment_previously_approved",
    "comment_max_links",
    "moderation_keys",
    "disallowed_keys",
    "show_avatars",
    "avatar_rating",
    "avatar_default",
    "close_comments_for_old_posts",
    "close_comments_days_old",
    "thread_comments",
    "thread_comments_depth",
    "page_comments",
    "comments_per_page",
    "default_comments_page",
    "comment_order",
    "comment_registration",
    "show_comments_cookies_opt_in",
    "wp_notes_notify",
];

/// $allowed_options['media'] on a single site without custom upload paths.
const MEDIA: [&str; 11] = [
    "thumbnail_size_w",
    "thumbnail_size_h",
    "thumbnail_crop",
    "medium_size_w",
    "medium_size_h",
    "large_size_w",
    "large_size_h",
    "image_default_size",
    "image_default_align",
    "image_default_link_type",
    "uploads_use_yearmonth_folders",
];

/// $allowed_options['writing'] with post-by-email configuration on.
const WRITING: [&str; 8] = [
    "default_category",
    "default_email_category",
    "default_link_category",
    "default_post_format",
    "mailserver_url",
    "mailserver_port",
    "mailserver_login",
    "mailserver_pass",
];

/// The request arguments, the POST form slashed as wp_magic_quotes() does.
pub struct Request {
    pub get: PhpArray,
    pub post: PhpArray,
}

impl Request {
    pub fn parse(ctx: &Ctx, query: &str) -> Result<Self> {
        Self::parse_with_lists(ctx, query, &[])
    }
    /// parse() supporting both scalar and bracketed array fields.
    pub fn parse_with_lists(ctx: &Ctx, query: &str, _lists: &[&str]) -> Result<Self> {
        let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
        let post = if ctx.method == "POST" && !ctx.rest_body.0.is_empty() {
            let media_type = ctx
                .rest_body
                .1
                .as_ref()
                .and_then(|v| v.split(|b| *b == b';').next())
                .map(|v| v.trim_ascii().to_ascii_lowercase())
                .unwrap_or_default();
            if media_type == b"application/x-www-form-urlencoded" {
                crate::login::add_magic_quotes(wprs_php::functions::parse_str_arrays(
                    &ctx.rest_body.0,
                ))
            } else if media_type == b"multipart/form-data" {
                let ct = ctx.rest_body.1.as_deref().unwrap_or_default();
                if let Ok(parsed) =
                    wprs_rest::media_writes::parse_multipart_files(&ctx.rest_body.0, ct, b"")
                {
                    let mut raw = PhpArray::new();
                    for (name, value) in parsed.fields {
                        raw.insert(Key::from_bytes(name), Value::String(value));
                    }
                    crate::login::add_magic_quotes(raw)
                } else {
                    PhpArray::new()
                }
            } else {
                PhpArray::new()
            }
        } else {
            PhpArray::new()
        };
        Ok(Self { get, post })
    }
    /// $_REQUEST (request_order "GP": POST overrides GET).
    pub fn request(&self, name: &str) -> Option<Vec<u8>> {
        bytes(&self.post, name).or_else(|| bytes(&self.get, name))
    }
    /// $_REQUEST[ $name ] as bytes, slashed as wp_magic_quotes() leaves it, for
    /// callers that wp_unslash() it exactly once.
    pub fn request_slashed(&self, name: &str) -> Option<Vec<u8>> {
        match self.request_value_slashed(name) {
            Some(Value::String(s)) => Some(s),
            _ => None,
        }
    }
    /// $_REQUEST[ $name ] with any value type.
    pub fn request_value(&self, name: &str) -> Option<Value> {
        get(&self.post, name).or_else(|| get(&self.get, name))
    }
    /// $_REQUEST[ $name ] as wp_magic_quotes() leaves it: the POST half is
    /// held slashed already, the GET half is slashed here, so callers can
    /// wp_unslash() it exactly once.
    pub fn request_value_slashed(&self, name: &str) -> Option<Value> {
        get(&self.post, name).or_else(|| self.get_value_slashed(name))
    }
    /// $_GET[ $name ] as wp_magic_quotes() leaves it (slashed), so callers
    /// can wp_unslash() it exactly once.
    pub fn get_value_slashed(&self, name: &str) -> Option<Value> {
        let value = get(&self.get, name)?;
        let mut one = PhpArray::new();
        one.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
        crate::login::add_magic_quotes(one)
            .iter()
            .next()
            .map(|(_, v)| v.clone())
    }
}

/// What options.php does once admin.php has run: Ok(response) for the
/// redirect or a wp_die() page.
pub fn handle(ctx: &mut Ctx, admin: &mut Admin, request: &mut Request) -> Result<Response> {
    admin.title = "Settings".into();
    admin.parent_file = "options-general.php".into();
    let sanitize_ident = |ctx: &mut Ctx, raw: Option<Vec<u8>>| -> Option<Vec<u8>> {
        let raw = raw.filter(|v| !v.is_empty())?;
        let unslashed = unslash(&raw);
        let cleaned =
            match wprs_formatting::text::sanitize_text_field(ctx, Value::String(unslashed.clone()))
            {
                Ok(v) => v.to_string_bytes(),
                Err(_) => unslashed,
            };
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    };
    let action = sanitize_ident(ctx, request.request_slashed("action"));
    let option_page = sanitize_ident(ctx, request.request_slashed("option_page"))
        .map_or("options".to_string(), |v| lossy(&v));
    require_unhooked(ctx, &format!("option_page_capability_{option_page}"))?;
    if !admin.can(ctx, "manage_options")? {
        return super::screens::die(
            ctx,
            admin,
            "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to manage options for this site.</p>",
            None,
            403,
        );
    }
    // Admin email change requests.
    match get(&request.get, "adminhash") {
        None | Some(Value::Null) => {}
        Some(Value::String(hash)) if empty(Some(&hash)) => {}
        Some(Value::String(hash)) => return confirm_admin_email(ctx, admin, &hash),
        Some(_) => {}
    }
    if matches!(get(&request.get, "dismiss"), Some(Value::String(d)) if d == b"new_admin_email") {
        // check_admin_referer( 'dismiss-' . get_current_blog_id() . '-new_admin_email' ).
        require_unhooked(ctx, "check_admin_referer")?;
        if !verify_nonce(ctx, request, "dismiss-1-new_admin_email")? {
            let referer = raw_referer(ctx, request);
            return nonce_ays(ctx, admin, referer.as_deref());
        }
        wprs_options::delete(ctx, "adminhash").map_err(|e| e.to_string())?;
        wprs_options::delete(ctx, "new_admin_email").map_err(|e| e.to_string())?;
        let location = crate::login::admin_url(ctx, "options-general.php?updated=true", "admin")?;
        let headers = super::page::response_headers(ctx, admin)?;
        return crate::login::redirect(ctx, headers, location, 302);
    }
    for hook in [
        "whitelist_options",
        "allowed_options",
        "enable_post_by_email_configuration",
    ] {
        require_unhooked(ctx, hook)?;
    }
    if action.as_deref() != Some(b"update") {
        return all_settings(ctx, admin, request);
    }
    let unregistered = option_page == "options" && get(&request.post, "option_page").is_none();
    // check_admin_referer( 'update-options' | "{$option_page}-options" ).
    require_unhooked(ctx, "check_admin_referer")?;
    let referer = raw_referer(ctx, request);
    let nonce_action = if unregistered {
        "update-options".to_string()
    } else {
        format!("{option_page}-options")
    };
    if !verify_nonce(ctx, request, &nonce_action)? {
        return nonce_ays(ctx, admin, referer.as_deref());
    }
    let options: Option<Vec<String>> = match option_page.as_str() {
        "general" => {
            let mut list: Vec<String> = GENERAL_BASE.iter().map(|s| (*s).to_string()).collect();
            if !ctx.wp_constants.contains_key("WP_SITEURL") {
                list.push("siteurl".into());
            }
            if !ctx.wp_constants.contains_key("WP_HOME") {
                list.push("home".into());
            }
            list.push("users_can_register".into());
            list.push("default_role".into());
            Some(list)
        }
        "reading" => {
            let mut list: Vec<String> = READING.iter().map(|s| (*s).to_string()).collect();
            let charset = super::page::option_bytes(ctx, "blog_charset")?;
            if !(charset.eq_ignore_ascii_case(b"utf-8") || charset.eq_ignore_ascii_case(b"utf8")) {
                list.push("blog_charset".into());
            }
            Some(list)
        }
        "discussion" => Some(DISCUSSION.iter().map(|s| (*s).to_string()).collect()),
        "media" => {
            let mut list: Vec<String> = MEDIA.iter().map(|s| (*s).to_string()).collect();
            if custom_upload_paths(ctx)? {
                list.push("upload_path".into());
                list.push("upload_url_path".into());
            }
            Some(list)
        }
        "writing" => {
            let mut list: Vec<String> = WRITING.iter().map(|s| (*s).to_string()).collect();
            if option(ctx, "initial_db_version")?.to_int() < 32453 {
                list.push("use_smilies".into());
                list.push("use_balanceTags".into());
            }
            if option(ctx, "blog_public")? == Value::String(b"1".to_vec()) {
                list.push("ping_sites".into());
            }
            Some(list)
        }
        "misc" | "privacy" => None,
        "options" => bytes(&request.post, "page_options").map(|raw| {
            unslash(&raw)
                .split(|&b| b == b',')
                .map(|part| lossy(trim(part)))
                .collect()
        }),
        _ => {
            let escaped = super::page::esc_html(ctx, option_page.as_bytes())?;
            return super::screens::die(
                ctx,
                admin,
                &format!(
                    "<strong>Error:</strong> The <code>{escaped}</code> options page is not in the allowed options list."
                ),
                None,
                500,
            );
        }
    };
    let post = &mut request.post;
    let set = |post: &mut PhpArray, name: &str, value: Vec<u8>| {
        post.insert(
            Key::from_bytes(name.as_bytes().to_vec()),
            Value::String(value),
        );
    };
    let general = option_page == "general";
    // Custom date and time formats.
    for name in ["date_format", "time_format"] {
        if !general {
            break;
        }
        let custom = format!("{name}_custom");
        if !empty(bytes(post, name).as_ref())
            && bytes(post, &custom).is_some()
            && unslash(&bytes(post, name).unwrap_or_default()) == br"\c\u\s\t\o\m"
        {
            let value = bytes(post, &custom).unwrap_or_default();
            set(post, name, value);
        }
    }
    let mut settings_errors: Vec<(&str, &str, &str, &str)> = Vec::new();
    // Map UTC+- timezones to gmt_offsets and set timezone_string to empty.
    let timezone = bytes(post, "timezone_string").filter(|_| general);
    if !empty(timezone.as_ref())
        && timezone
            .as_ref()
            .is_some_and(|t| t.starts_with(b"UTC+") || t.starts_with(b"UTC-"))
    {
        let tz = timezone.unwrap_or_default();
        // preg_replace( '/UTC\+?/', '', $tz ).
        let mut offset = Vec::with_capacity(tz.len());
        let mut i = 0;
        while i < tz.len() {
            if tz[i..].starts_with(b"UTC+") {
                i += 4;
            } else if tz[i..].starts_with(b"UTC") {
                i += 3;
            } else {
                offset.push(tz[i]);
                i += 1;
            }
        }
        set(post, "gmt_offset", offset);
        set(post, "timezone_string", Vec::new());
    } else if let Some(zone) = timezone {
        // isset() and not in_array( ..., timezone_identifiers_list( ALL_WITH_BC ), true ):
        // reset to the current value and add an error under the
        // settings_updated code (so the redirect shows only this message).
        if !super::general::valid_timezone(&String::from_utf8_lossy(&zone)) {
            let current = super::page::option_bytes(ctx, "timezone_string")?;
            if !empty(Some(&current)) {
                set(post, "timezone_string", current);
            } else {
                let offset = super::page::option_bytes(ctx, "gmt_offset")?;
                set(post, "gmt_offset", offset);
                set(post, "timezone_string", Vec::new());
            }
            settings_errors.push((
                "general",
                "settings_updated",
                "The timezone you have entered is not valid. Please select a valid timezone.",
                "error",
            ));
        }
    }
    if general && let Some(lang) = bytes(post, "WPLANG") {
        let unslashed = unslash(&lang);
        let trimmed = trim(&unslashed);
        if trimmed == b"en_US" {
            set(post, "WPLANG", Vec::new());
        } else {
            let clean: Vec<u8> = trimmed
                .iter()
                .copied()
                .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                .collect();
            set(post, "WPLANG", clean);
        }
    }
    // update_option() for each allowed option. Every refusal happens before
    // the first write, so an unported branch never leaves a partial save.
    if let Some(allowed) = options.filter(|list| !list.is_empty()) {
        let mut updates: Vec<(&str, Value, bool)> = Vec::new();
        for name in &allowed {
            let mut value = match get(post, name) {
                Some(Value::String(v)) => Value::String(unslash(trim(&v))),
                Some(Value::Array(arr)) => unslash_value(Value::Array(arr)),
                Some(other) => other,
                None => Value::Null,
            };
            let old = option(ctx, name)?;
            match name.as_str() {
                "page_on_front" => {
                    // update_home_siteurl() flushes the rewrite rules whenever
                    // update_option() reports a change (absint() against the
                    // stored string almost always does).
                    super::permalink::require_flush_unhooked(ctx)?;
                }
                "siteurl" | "home" => {
                    let valid = matches!(
                        &value,
                        Value::String(s) if s.starts_with(b"http://") || s.starts_with(b"https://")
                    );
                    if !valid {
                        // Never overwrite siteurl/home with an empty or non-HTTP(S) URL.
                        continue;
                    }
                    if let Value::String(ref mut new) = value {
                        while new.last() == Some(&b'/') {
                            new.pop();
                        }
                        if Value::String(new.clone()) != old {
                            super::permalink::require_flush_unhooked(ctx)?;
                        }
                    }
                }
                _ => {}
            }
            let direct = match wprs_formatting::sanitize_option(ctx, name, value.clone()) {
                Ok(_) => false,
                Err(wprs_formatting::SanitizeError::Unsupported(_)) => true,
                Err(other) => return Err(other.to_string()),
            };
            updates.push((name.as_str(), value, direct));
        }
        for (name, value, direct) in updates {
            let old_home = match name {
                "home" => Some(option(ctx, "home")?),
                _ => None,
            };
            let changed = if direct {
                save_option_direct(ctx, name, value)?
            } else {
                wprs_options::update(ctx, name, value, &Value::Null).map_err(|e| e.to_string())?
            };
            if changed && matches!(name, "page_on_front" | "siteurl" | "home") {
                super::permalink::flush_rewrite_rules(ctx)?;
            }
            if changed && let Some(old) = old_home {
                let new = option(ctx, "home")?;
                wprs_options::update_https_migration_required(ctx, &old, &new)
                    .map_err(|e| e.to_string())?;
            }
            if changed && name == "new_admin_email" {
                // The add_/update_option_new_admin_email action's default callback.
                let value = option(ctx, "new_admin_email")?;
                update_option_new_admin_email(ctx, &value)?;
            }
            // delete_get_calendar_cache() for start_of_week and gmt_offset only
            // clears the request's object cache entry.
        }
    } else {
        settings_errors.push((
            "general",
            "settings_updated",
            "Settings save failed.",
            "error",
        ));
    }
    // If no settings errors were registered add a general 'updated' message.
    if settings_errors.is_empty() {
        settings_errors.push(("general", "settings_updated", "Settings saved.", "success"));
    }
    let mut errors = PhpArray::new();
    for (index, (setting, code, message, kind)) in settings_errors.into_iter().enumerate() {
        let mut error = PhpArray::new();
        for (key, value) in [
            ("setting", setting),
            ("code", code),
            ("message", message),
            ("type", kind),
        ] {
            error.insert(
                Key::from_bytes(key.as_bytes().to_vec()),
                Value::String(value.as_bytes().to_vec()),
            );
        }
        errors.insert(Key::Int(index as i64), Value::Array(error));
    }
    wprs_options::transients::set(
        ctx,
        "settings_errors",
        Value::Array(errors),
        &Value::Int(30),
    )
    .map_err(|e| e.to_string())?;
    // Redirect back to the settings page that was submitted.
    let referer = wp_get_referer(ctx, referer)?.unwrap_or_else(|| ctx.request_uri.clone());
    let goback = wprs_formatting::query_arg::add_query_arg(
        ctx,
        &[(
            b"settings-updated".to_vec(),
            Value::String(b"true".to_vec()),
        )],
        &referer,
    )
    .map_err(|e| e.to_string())?;
    let mut headers = super::page::response_headers(ctx, admin)?;
    // admin-header.php has not run on a 302 redirect, so PHP keeps its default
    // UTF-8 Content-Type rather than the site's blog_charset.
    for (name, value) in &mut headers {
        if name.eq_ignore_ascii_case("Content-Type") {
            *value = "text/html; charset=UTF-8".into();
        }
    }
    crate::login::redirect(ctx, headers, goback, 302)
}

/// wp_get_raw_referer() from the form field or the HTTP Referer header.
fn raw_referer(ctx: &Ctx, request: &Request) -> Option<Vec<u8>> {
    nonce_ays_referer(ctx, request)
}

/// The referer wp_nonce_ays() hands to wp_get_referer(): `_wp_http_referer`
/// unslashed once, else the HTTP Referer header.
pub fn nonce_ays_referer(ctx: &Ctx, request: &Request) -> Option<Vec<u8>> {
    request
        .request_slashed("_wp_http_referer")
        .filter(|v| !v.is_empty())
        .map(|v| unslash(&v))
        .or_else(|| ctx.http_referer.clone())
}

/// wp_get_referer() for an admin-relative referer.
fn wp_get_referer(ctx: &mut Ctx, referer: Option<Vec<u8>>) -> Result<Option<Vec<u8>>> {
    let Some(referer) = referer else {
        return Ok(None);
    };
    if referer == ctx.request_uri {
        return Ok(None);
    }
    Ok(crate::login_post::wp_validate_redirect(ctx, &referer)?.filter(|r| !r.is_empty()))
}

/// wp_verify_nonce( $_REQUEST['_wpnonce'], $action ) for the current user.
pub fn verify_nonce(ctx: &mut Ctx, request: &Request, action: &str) -> Result<bool> {
    verify_nonce_field(ctx, request, "_wpnonce", action)
}

/// wp_verify_nonce( $_REQUEST[ $field ], $action ) for the current user.
pub fn verify_nonce_field(
    ctx: &mut Ctx,
    request: &Request,
    field: &str,
    action: &str,
) -> Result<bool> {
    let Some(nonce) = request.request(field) else {
        return Ok(false);
    };
    let siteurl = super::page::option_bytes(ctx, "siteurl")?;
    let names = wprs_auth::cookie::CookieNames::new(&siteurl);
    let cookie = ctx
        .cookies
        .iter()
        .find(|(n, _)| n == names.logged_in.as_bytes())
        .map(|(_, v)| v.clone());
    let token = wprs_auth::cookie::session_token(cookie.as_deref());
    let user = ctx.current_user;
    let result = wprs_auth::cookie::wp_verify_nonce(
        ctx,
        &unslash(&nonce),
        &Value::String(action.as_bytes().to_vec()),
        user,
        &token,
    )
    .map_err(|e| e.to_string())?;
    Ok(result.is_some())
}

/// wp_nonce_ays( $action ) for an action other than log-out.
pub fn nonce_ays(ctx: &mut Ctx, admin: &Admin, referer: Option<&[u8]>) -> Result<Response> {
    let mut html = String::from("The link you followed has expired.");
    if let Some(referer) = wp_get_referer(ctx, referer.map(<[u8]>::to_vec))? {
        // remove_query_arg( 'updated', wp_get_referer() ), then
        // wp_validate_redirect( sanitize_url( ... ) ) with the '' fallback.
        let removed = super::terms::remove_args(ctx, &["updated"], &referer)?;
        let sanitized =
            match wprs_formatting::url::sanitize_url(ctx, Value::String(removed), Value::Null) {
                Ok(Value::String(v)) => v,
                Ok(other) => other.to_string_bytes(),
                Err(e) => return Err(e.to_string()),
            };
        let validated =
            crate::login_post::wp_validate_redirect(ctx, &sanitized)?.unwrap_or_default();
        let url = super::page::esc_url(ctx, &validated)?;
        html.push_str(&format!("</p><p><a href=\"{url}\">Please try again.</a>"));
    }
    super::screens::die(ctx, admin, &html, Some("An error occurred."), 403)
}

/// wp-admin/includes/misc.php::update_option_new_admin_email( $old, $value ):
/// stores the confirmation hash in `adminhash` and mails the confirmation
/// link to the new address.
fn update_option_new_admin_email(ctx: &mut Ctx, value: &Value) -> Result<()> {
    let admin_email = option(ctx, "admin_email")?;
    let Value::String(email) = value else {
        return Ok(());
    };
    if admin_email == *value || !wprs_formatting::email::is_email(ctx, email).to_bool() {
        return Ok(());
    }
    // md5( $value . time() . wp_rand() ).
    let mut random = [0u8; 4];
    getrandom::fill(&mut random).map_err(|_| "random source".to_string())?;
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let seed = [
        email.as_slice(),
        now.to_string().as_bytes(),
        u32::from_le_bytes(random).to_string().as_bytes(),
    ]
    .concat();
    let hash = wprs_php::functions::md5_hex(&seed);
    let mut stored = PhpArray::new();
    stored.insert(
        Key::from_bytes(b"hash".to_vec()),
        Value::String(hash.clone().into_bytes()),
    );
    stored.insert(
        Key::from_bytes(b"newemail".to_vec()),
        Value::String(email.clone()),
    );
    wprs_options::update(
        ctx,
        "adminhash",
        Value::Array(stored.clone()),
        &Value::Bool(false),
    )
    .map_err(|e| e.to_string())?;
    // switch_to_user_locale( get_current_user_id() ): en_US, checked in
    // handle() before the first write.
    let (login, _) = current_login_and_locale(ctx)?;
    let admin_url =
        crate::login::admin_url(ctx, &format!("options.php?adminhash={hash}"), "admin")?;
    let admin_url = super::page::esc_url(ctx, &admin_url)?;
    let home = crate::login::home_url(ctx, "")?;
    let blogname = option(ctx, "blogname")?.to_string_bytes();
    let site_name =
        wprs_mail::notify::wp_specialchars_decode(&blogname, wprs_mail::notify::Quotes::Both);
    let email_text = b"Howdy,\n\nA site administrator (###USERNAME###) recently requested to have the\nadministration email address changed on this site:\n###SITEURL###\n\nTo confirm this change, please click on the following link:\n###ADMIN_URL###\n\nYou can safely ignore and delete this email if you do not want to\ntake this action.\n\nThis email has been sent to ###EMAIL###\n\nRegards,\nAll at ###SITENAME###\n###SITEURL###"
        .to_vec();
    let content = wprs_mail::notify::value_to_bytes(wprs_hooks::apply_filters(
        ctx,
        "new_admin_email_content",
        Value::String(email_text),
        &[Value::Array(stored)],
    ));
    let content = str_replace(content, b"###USERNAME###", &login);
    let content = str_replace(content, b"###ADMIN_URL###", admin_url.as_bytes());
    let content = str_replace(content, b"###EMAIL###", email);
    let content = str_replace(content, b"###SITENAME###", &site_name);
    let content = str_replace(content, b"###SITEURL###", &home);
    let site_title = if blogname.is_empty() {
        match wprs_formatting::url_parse::wp_parse_url(&home, 1) {
            Value::String(host) => host,
            _ => Vec::new(),
        }
    } else {
        site_name
    };
    let subject = [b"[".as_slice(), &site_title, b"] New Admin Email Address"].concat();
    let subject = wprs_mail::notify::value_to_bytes(wprs_hooks::apply_filters(
        ctx,
        "new_admin_email_subject",
        Value::String(subject),
        &[],
    ));
    wprs_mail::wp_mail(
        ctx,
        Value::String(email.clone()),
        Value::String(subject),
        Value::String(content),
        Value::String(Vec::new()),
        Value::Array(PhpArray::new()),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// The current user's login and `locale` user meta.
pub fn current_login_and_locale(ctx: &mut Ctx) -> Result<(Vec<u8>, Vec<u8>)> {
    use wprs_query::QueryContext;
    let prefix = ctx.table_prefix();
    let user = ctx.current_user;
    let rows = ctx
        .query_rows(&format!(
            "SELECT u.user_login, (SELECT meta_value FROM {prefix}usermeta WHERE user_id = u.ID AND meta_key = 'locale' ORDER BY umeta_id LIMIT 1) AS locale FROM {prefix}users u WHERE u.ID = {user} LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    let column = |name: &str| {
        rows.first()
            .and_then(|row| wprs_query::wp_query::post_field(row, name))
            .unwrap_or_default()
            .to_vec()
    };
    Ok((column("user_login"), column("locale")))
}

/// wp-admin/options.php's `$_GET['adminhash']` branch: the emailed
/// confirmation link of update_option_new_admin_email().
fn confirm_admin_email(ctx: &mut Ctx, admin: &Admin, hash: &[u8]) -> Result<Response> {
    let details = option(ctx, "adminhash")?;
    let mut redirect = "options-general.php?updated=false";
    if let Value::Array(details) = &details
        && let Some(Value::String(stored)) = details.get(&Key::from_bytes(b"hash".to_vec()))
    {
        let newemail = details
            .get(&Key::from_bytes(b"newemail".to_vec()))
            .cloned()
            .unwrap_or(Value::Null);
        if wprs_auth::cookie::constant_time_eq(stored, hash) && newemail.to_bool() {
            let old = option(ctx, "admin_email")?;
            let changed = wprs_options::update(ctx, "admin_email", newemail, &Value::Null)
                .map_err(|e| e.to_string())?;
            if changed {
                // The update_option_admin_email action's callback
                // (wp-admin/includes/admin-filters.php).
                let new = option(ctx, "admin_email")?;
                wp_site_admin_email_change_notification(ctx, &old, &new)?;
            }
            wprs_options::delete(ctx, "adminhash").map_err(|e| e.to_string())?;
            wprs_options::delete(ctx, "new_admin_email").map_err(|e| e.to_string())?;
            redirect = "options-general.php?updated=true";
        }
    }
    let location = crate::login::admin_url(ctx, redirect, "admin")?;
    let headers = super::page::response_headers(ctx, admin)?;
    crate::login::redirect(ctx, headers, location, 302)
}

/// wp-includes/functions.php::wp_site_admin_email_change_notification().
fn wp_site_admin_email_change_notification(ctx: &mut Ctx, old: &Value, new: &Value) -> Result<()> {
    let old = old.to_string_bytes();
    let new = new.to_string_bytes();
    let send = !empty(Some(&old)) && old != b"you@example.com";
    let send = wprs_hooks::apply_filters(
        ctx,
        "send_site_admin_email_change_email",
        Value::Bool(send),
        &[Value::String(old.clone()), Value::String(new.clone())],
    )
    .to_bool();
    if !send {
        return Ok(());
    }
    let blogname = option(ctx, "blogname")?.to_string_bytes();
    let site_name =
        wprs_mail::notify::wp_specialchars_decode(&blogname, wprs_mail::notify::Quotes::Both);
    let home = crate::login::home_url(ctx, "")?;
    let email_change_text = b"Hi,\n\nThis notice confirms that the admin email address was changed on ###SITENAME###.\n\nThe new admin email address is ###NEW_EMAIL###.\n\nThis email has been sent to ###OLD_EMAIL###\n\nRegards,\nAll at ###SITENAME###\n###SITEURL###"
        .to_vec();
    let defaults = wprs_mail::notify::email_array(
        old.clone(),
        b"[%s] Admin Email Changed".to_vec(),
        email_change_text.clone(),
        Vec::new(),
    );
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "site_admin_email_change_email",
        Value::Array(defaults),
        &[Value::String(old.clone()), Value::String(new.clone())],
    );
    let to = wprs_mail::notify::email_field_value(&filtered, "to", Value::String(old.clone()));
    let subject_tpl = wprs_mail::notify::email_field_bytes(
        &filtered,
        "subject",
        b"[%s] Admin Email Changed".to_vec(),
    );
    let message = wprs_mail::notify::email_field_bytes(&filtered, "message", email_change_text);
    let headers =
        wprs_mail::notify::email_field_value(&filtered, "headers", Value::String(Vec::new()));
    let message = str_replace(message, b"###OLD_EMAIL###", &old);
    let message = str_replace(message, b"###NEW_EMAIL###", &new);
    let message = str_replace(message, b"###SITENAME###", &site_name);
    let message = str_replace(message, b"###SITEURL###", &home);
    let subject = wprs_mail::notify::sprintf_one(&subject_tpl, &site_name);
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

/// str_replace() of one byte string.
fn str_replace(text: Vec<u8>, needle: &[u8], with: &[u8]) -> Vec<u8> {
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

/// get_option( 'upload_url_path' ) || ( get_option( 'upload_path' ) &&
/// 'wp-content/uploads' !== get_option( 'upload_path' ) ).
pub fn custom_upload_paths(ctx: &mut Ctx) -> Result<bool> {
    let url_path = option(ctx, "upload_url_path")?;
    let path = super::page::option_bytes(ctx, "upload_path")?;
    Ok(url_path.to_bool()
        || (Value::String(path.clone()).to_bool() && path != b"wp-content/uploads"))
}

/// _wp_connectors_mask_api_key().
fn mask_api_key(key: &[u8]) -> Vec<u8> {
    if key.len() <= 4 {
        return key.to_vec();
    }
    let bullets = (key.len() - 4).min(16);
    let mut out = Vec::with_capacity(bullets * 3 + 4);
    for _ in 0..bullets {
        out.extend_from_slice("\u{2022}".as_bytes());
    }
    out.extend_from_slice(&key[key.len() - 4..]);
    out
}

/// options.php after admin-header.php: the All Settings screen.
fn all_settings(ctx: &mut Ctx, admin: &mut Admin, request: &Request) -> Result<Response> {
    use crate::admin::page;
    use wprs_query::QueryContext as _;
    if get(&request.get, "page").is_some() {
        return super::screens::access_denied(ctx);
    }
    admin.settings_updated = get(&request.get, "settings-updated").is_some_and(|v| v.to_bool());
    let menu_html = super::menu::output(ctx, admin)?;
    let mut body = page::header(ctx, admin, &menu_html)?;
    let mut out = String::from(
        "\n<div class=\"wrap\">\n\t<h1>All Settings</h1>\n\n\t<div class=\"notice notice-warning\"><p><strong>Warning:</strong> This page allows direct access to your site settings. You can break things here. Please be cautious!</p></div>\t<form name=\"form\" action=\"options.php\" method=\"post\" id=\"all-options\">\n\t\t",
    );
    out.push_str(&super::profile::nonce_field(
        ctx,
        "options-options",
        "_wpnonce",
    )?);
    out.push_str("\t\t<input type=\"hidden\" name=\"action\" value=\"update\" />\n\t\t<input type=\"hidden\" name=\"option_page\" value=\"options\" />\n\t\t<table class=\"form-table\" role=\"presentation\">\n");
    let p = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!("SELECT * FROM {p}options ORDER BY option_name"))
        .map_err(|e| e.to_string())?;
    let site_url_constant = ctx.wp_constants.contains_key("WP_SITEURL");
    let home_constant = ctx.wp_constants.contains_key("WP_HOME");
    let mut to_update: Vec<String> = Vec::new();
    for row in &rows {
        let name = wprs_feeds::content::field(row, "option_name");
        let raw = wprs_feeds::content::field(row, "option_value");
        if name.is_empty() {
            continue;
        }
        let mut disabled =
            (name == b"home" && home_constant) || (name == b"siteurl" && site_url_constant);
        // is_serialized() is "decodes to a structure" for the JSON storage
        // (SPEC 5.3); a serialized string is a stored JSON string.
        let value = match wprs_php::storage::decode_stored(&raw) {
            Value::Array(_) | Value::Object { .. } => {
                disabled = true;
                b"SERIALIZED DATA".to_vec()
            }
            Value::String(string)
                if name.starts_with(b"connectors_") && name.ends_with(b"_api_key") =>
            {
                disabled = true;
                mask_api_key(&string)
            }
            Value::String(string) => {
                to_update.push(lossy(&name));
                string
            }
            Value::Null => {
                to_update.push(lossy(&name));
                Vec::new()
            }
            Value::Bool(b) => {
                to_update.push(lossy(&name));
                if b { b"1".to_vec() } else { Vec::new() }
            }
            Value::Int(n) => {
                to_update.push(lossy(&name));
                n.to_string().into_bytes()
            }
            Value::Float(f) => {
                to_update.push(lossy(&name));
                f.to_string().into_bytes()
            }
        };
        let class = if disabled {
            "all-options disabled"
        } else {
            "all-options"
        };
        let attr = page::esc_attr(ctx, &name)?;
        let label = page::esc_html(ctx, &name)?;
        out.push_str(&format!(
            "<tr>\n\t<th scope=\"row\"><label for=\"{attr}\">{label}</label></th>\n<td>\n\t"
        ));
        if value.contains(&b'\n') {
            let text = super::edit::esc_textarea(&value)?;
            out.push_str(&format!(
                "\t\t<textarea class=\"{class}\" name=\"{attr}\" id=\"{attr}\" cols=\"30\" rows=\"5\">{}</textarea>\n\t",
                lossy(&text)
            ));
        } else {
            let value = page::esc_attr(ctx, &value)?;
            out.push_str(&format!(
                "\t\t<input class=\"regular-text {class}\" type=\"text\" name=\"{attr}\" id=\"{attr}\" value=\"{value}\"{} />\n\t",
                if disabled { " disabled='disabled'" } else { "" }
            ));
        }
        out.push_str("</td>\n</tr>\n");
    }
    let page_options = page::esc_attr(ctx, to_update.join(",").as_bytes())?;
    out.push_str(&format!(
        "</table>\n\n<input type=\"hidden\" name=\"page_options\" value=\"{page_options}\" />\n\n<p class=\"submit\"><input type=\"submit\" name=\"Update\" id=\"Update\" class=\"button button-primary\" value=\"Save Changes\"  /></p>\n\n</form>\n</div>\n\n"
    ));
    body.extend(out.into_bytes());
    body.extend(page::footer(ctx, admin)?);
    let headers = page::response_headers(ctx, admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}
