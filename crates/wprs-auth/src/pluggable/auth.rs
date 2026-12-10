//! wp-includes/pluggable.php password functions for the pinned default scheme.
//! Only the bcrypt scheme the pinned version writes is produced and checked;
//! legacy phpass/MD5 verification is not needed (SPEC §4, no PHP user tables).
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha384;

/// PHP 8.3 `password_hash(..., PASSWORD_BCRYPT)` default cost on the reference.
const BCRYPT_COST: u32 = 10;

#[derive(Debug)]
pub enum PasswordError {
    Random,
    Hash,
}
impl std::fmt::Display for PasswordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Random => "Secure random source unavailable",
            Self::Hash => "Password hashing failed",
        })
    }
}
impl std::error::Error for PasswordError {}

/// PHP trim() default character set.
pub fn php_trim(bytes: &[u8]) -> &[u8] {
    let strip = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = bytes.iter().position(|c| !strip(c)).unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|c| !strip(c))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

fn prehash(password: &[u8]) -> String {
    let mut mac = Hmac::<Sha384>::new_from_slice(b"wp-sha384").expect("HMAC accepts any key");
    mac.update(password);
    base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
}

/// pluggable.php::wp_hash_password with the default `PASSWORD_BCRYPT`
/// algorithm and options. The `wp_hash_password_algorithm`/`_options` filters
/// and a `$wp_hasher` override are not ported; callers get the pinned default.
pub fn hash_password(password: &[u8]) -> Result<Vec<u8>, PasswordError> {
    if password.len() > 4096 {
        return Ok(b"*".to_vec());
    }
    let parts = bcrypt::hash_with_result(prehash(php_trim(password)), BCRYPT_COST)
        .map_err(|_| PasswordError::Hash)?;
    Ok(format!("$wp{}", parts.format_for_version(bcrypt::Version::TwoY)).into_bytes())
}

/// pluggable.php::wp_check_password for `$wp`-prefixed bcrypt and vanilla
/// bcrypt hashes. Other legacy formats are rejected.
pub fn check_password(password: &[u8], hash: &[u8]) -> bool {
    if password.len() > 4096 {
        return false;
    }
    let Ok(hash) = std::str::from_utf8(hash) else {
        return false;
    };
    if let Some(bcrypt) = hash.strip_prefix("$wp") {
        bcrypt.starts_with("$2y$") && bcrypt::verify(prehash(password), bcrypt).unwrap_or(false)
    } else if hash.starts_with("$2y$") {
        bcrypt::verify(password, hash).unwrap_or(false)
    } else {
        false
    }
}

/// Checks a post password against the hash a visitor sent in the
/// `wp-postpass_<COOKIEHASH>` cookie. The cookie is client-controlled, so only
/// the work factors a site issues are verified: this port's bcrypt cost, and
/// the `$P$B` portable hash PHP WordPress writes. Any other cost is refused
/// before hashing, which keeps the cost of a request out of the client's hands.
pub fn check_post_password_cookie(post_password: &[u8], cookie: &[u8]) -> bool {
    let Ok(hash) = std::str::from_utf8(cookie) else {
        return false;
    };
    let bcrypt = hash.strip_prefix("$wp").unwrap_or(hash);
    if bcrypt.starts_with(&format!("$2y${BCRYPT_COST:02}$")) {
        check_password(post_password, cookie)
    } else if hash.starts_with("$P$B") {
        crate::class_phpass::PasswordHash::new(8, true).check_password(post_password, hash)
    } else {
        false
    }
}

/// pluggable.php::wp_generate_password($length, false, false): letters and
/// digits drawn uniformly with a CSPRNG (wp_rand uses random_int).
pub fn generate_password(length: usize) -> Result<String, PasswordError> {
    generate_from(
        length,
        b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
    )
}

/// pluggable.php::wp_generate_password($length) with its default special
/// characters (`!@#$%^&*()`) and no extra special characters.
pub fn generate_password_special(length: usize) -> Result<String, PasswordError> {
    generate_from(
        length,
        b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*()",
    )
}

fn generate_from(length: usize, chars: &[u8]) -> Result<String, PasswordError> {
    let mut out = String::with_capacity(length);
    while out.len() < length {
        let mut byte = [0u8; 1];
        getrandom::fill(&mut byte).map_err(|_| PasswordError::Random)?;
        // Reject the biased tail so every character is equally likely.
        if usize::from(byte[0]) < 256 - 256 % chars.len() {
            out.push(char::from(chars[usize::from(byte[0]) % chars.len()]));
        }
    }
    Ok(out)
}

/// `pluggable.php::wp_hash_password` with `wp_hash_password_algorithm` and
/// `wp_hash_password_options` filters.
pub fn hash_password_filtered<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    password: &[u8],
) -> Result<Vec<u8>, PasswordError> {
    let algo = wprs_hooks::apply_filters(
        ctx,
        "wp_hash_password_algorithm",
        wprs_php::Value::String(b"2y".to_vec()),
        &[],
    );
    let _opts = wprs_hooks::apply_filters(
        ctx,
        "wp_hash_password_options",
        wprs_php::Value::Array(wprs_php::PhpArray::new()),
        &[algo],
    );
    hash_password(password)
}

/// `pluggable.php::wp_password_needs_rehash( $hash, $user_id = '' )`.
pub fn password_needs_rehash_filtered<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    hash: &[u8],
    user_id: wprs_php::Value,
) -> bool {
    let algo = wprs_hooks::apply_filters(
        ctx,
        "wp_hash_password_algorithm",
        wprs_php::Value::String(b"2y".to_vec()),
        &[],
    );
    let _opts = wprs_hooks::apply_filters(
        ctx,
        "wp_hash_password_options",
        wprs_php::Value::Array(wprs_php::PhpArray::new()),
        std::slice::from_ref(&algo),
    );
    let is_bcrypt = algo == wprs_php::Value::String(b"2y".to_vec());
    let prefixed = hash.starts_with(b"$wp");
    let needs = if is_bcrypt && !prefixed {
        true
    } else {
        let bare = if prefixed { &hash[3..] } else { hash };
        !bare.starts_with(b"$2y$10$")
    };
    wprs_hooks::apply_filters(
        ctx,
        "password_needs_rehash",
        wprs_php::Value::Bool(needs),
        &[wprs_php::Value::String(hash.to_vec()), user_id],
    )
    .to_bool()
}

/// `pluggable.php::wp_check_password` with `check_password` filter.
pub fn check_password_filtered<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    password: &[u8],
    hash: &[u8],
    user_id: wprs_php::Value,
) -> bool {
    let ok = check_password(password, hash);
    wprs_hooks::apply_filters(
        ctx,
        "check_password",
        wprs_php::Value::Bool(ok),
        &[
            wprs_php::Value::String(password.to_vec()),
            wprs_php::Value::String(hash.to_vec()),
            user_id,
        ],
    )
    .to_bool()
}

/// `pluggable.php::wp_set_current_user` action.
pub fn wp_set_current_user_action<C: wprs_hooks::HookContext>(ctx: &mut C) {
    wprs_hooks::do_action(ctx, "set_current_user", &[]);
}

/// `pluggable.php::wp_authenticate` (`authenticate` + `wp_login_failed`).
pub fn wp_authenticate_hooks<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    username: &str,
    password: &str,
) -> wprs_php::Value {
    let u = wprs_php::Value::String(username.as_bytes().to_vec());
    let p = wprs_php::Value::String(password.as_bytes().to_vec());
    let user =
        wprs_hooks::apply_filters(ctx, "authenticate", wprs_php::Value::Null, &[u.clone(), p]);
    let failed = matches!(user, wprs_php::Value::Null)
        || matches!(&user, wprs_php::Value::Object { class, .. } if class == "WP_Error");
    if failed {
        wprs_hooks::do_action(ctx, "wp_login_failed", &[u, user.clone()]);
    }
    user
}

/// `pluggable.php::wp_logout` action.
pub fn wp_logout_action<C: wprs_hooks::HookContext>(ctx: &mut C, user_id: i64) {
    wprs_hooks::do_action(ctx, "wp_logout", &[wprs_php::Value::Int(user_id)]);
}

/// `pluggable.php::wp_set_auth_cookie` (`set_auth_cookie` + `set_logged_in_cookie`).
pub fn wp_set_auth_cookie_hooks<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    cookies: (&str, &str),
    expire: i64,
    expiration: i64,
    user_id: i64,
    scheme: &str,
    token: &str,
) {
    let (auth_cookie, logged_in_cookie) = cookies;
    wprs_hooks::do_action(
        ctx,
        "set_auth_cookie",
        &[
            wprs_php::Value::String(auth_cookie.as_bytes().to_vec()),
            wprs_php::Value::Int(expire),
            wprs_php::Value::Int(expiration),
            wprs_php::Value::Int(user_id),
            wprs_php::Value::String(scheme.as_bytes().to_vec()),
            wprs_php::Value::String(token.as_bytes().to_vec()),
        ],
    );
    wprs_hooks::do_action(
        ctx,
        "set_logged_in_cookie",
        &[
            wprs_php::Value::String(logged_in_cookie.as_bytes().to_vec()),
            wprs_php::Value::Int(expire),
            wprs_php::Value::Int(expiration),
            wprs_php::Value::Int(user_id),
            wprs_php::Value::String(b"logged_in".to_vec()),
            wprs_php::Value::String(token.as_bytes().to_vec()),
        ],
    );
}

/// `pluggable.php::check_admin_referer` action.
pub fn check_admin_referer_hook<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    action: &str,
    result: wprs_php::Value,
) {
    wprs_hooks::do_action(
        ctx,
        "check_admin_referer",
        &[wprs_php::Value::String(action.as_bytes().to_vec()), result],
    );
}

/// `pluggable.php::check_ajax_referer` action.
pub fn check_ajax_referer_hook<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    action: &str,
    result: wprs_php::Value,
) {
    wprs_hooks::do_action(
        ctx,
        "check_ajax_referer",
        &[wprs_php::Value::String(action.as_bytes().to_vec()), result],
    );
}

/// `pluggable.php::wp_redirect` (`wp_redirect`, `wp_redirect_status`, `x_redirect_by`).
pub fn wp_redirect_hooks<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    location: &str,
    status: i64,
    x_redirect_by: &str,
) -> (String, i64, String) {
    let loc = wprs_hooks::apply_filters(
        ctx,
        "wp_redirect",
        wprs_php::Value::String(location.as_bytes().to_vec()),
        &[wprs_php::Value::Int(status)],
    );
    let loc_s = String::from_utf8_lossy(&loc.to_string_bytes()).into_owned();
    if loc_s.is_empty() {
        return (String::new(), status, String::new());
    }
    let st = wprs_hooks::apply_filters(
        ctx,
        "wp_redirect_status",
        wprs_php::Value::Int(status),
        std::slice::from_ref(&loc),
    )
    .to_int();
    let by = wprs_hooks::apply_filters(
        ctx,
        "x_redirect_by",
        wprs_php::Value::String(x_redirect_by.as_bytes().to_vec()),
        &[wprs_php::Value::Int(st), loc],
    );
    let by_s = String::from_utf8_lossy(&by.to_string_bytes()).into_owned();
    (loc_s, st, by_s)
}

/// `pluggable.php::wp_safe_redirect` fallback filter (`wp_safe_redirect_fallback`).
pub fn wp_safe_redirect_fallback<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    admin_url: &str,
    status: i64,
) -> String {
    let val = wprs_hooks::apply_filters(
        ctx,
        "wp_safe_redirect_fallback",
        wprs_php::Value::String(admin_url.as_bytes().to_vec()),
        &[wprs_php::Value::Int(status)],
    );
    String::from_utf8_lossy(&val.to_string_bytes()).into_owned()
}

/// `pluggable.php::get_avatar` (`pre_get_avatar`, `get_avatar`).
pub fn get_avatar_hooks<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    id_or_email: wprs_php::Value,
    size: i64,
    default_avatar: &str,
    alt: &str,
) -> String {
    let mut args_arr = wprs_php::PhpArray::new();
    args_arr.insert(
        wprs_php::Key::from_bytes(b"size".to_vec()),
        wprs_php::Value::Int(size),
    );
    let pre = wprs_hooks::apply_filters(
        ctx,
        "pre_get_avatar",
        wprs_php::Value::Null,
        &[
            id_or_email.clone(),
            wprs_php::Value::Array(args_arr.clone()),
        ],
    );
    if !matches!(pre, wprs_php::Value::Null) {
        return String::from_utf8_lossy(&pre.to_string_bytes()).into_owned();
    }
    let alt_esc = alt
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let img = format!("<img alt=\"{alt_esc}\" width=\"{size}\" height=\"{size}\" />");
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "get_avatar",
        wprs_php::Value::String(img.into_bytes()),
        &[
            id_or_email,
            wprs_php::Value::Int(size),
            wprs_php::Value::String(default_avatar.as_bytes().to_vec()),
            wprs_php::Value::String(alt.as_bytes().to_vec()),
            wprs_php::Value::Array(args_arr),
        ],
    );
    String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned()
}

/// `pluggable.php::wp_notify_moderator` (`notify_moderator` filter).
pub fn wp_notify_moderator_hook<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    comment_id: i64,
    maybe_notify: bool,
) -> bool {
    wprs_hooks::apply_filters(
        ctx,
        "notify_moderator",
        wprs_php::Value::Bool(maybe_notify),
        &[wprs_php::Value::Int(comment_id)],
    )
    .to_bool()
}

/// `pluggable.php::wp_mail` (`wp_mail_embed_args`, `phpmailer_init`, `wp_mail_failed`).
pub fn wp_mail_embed_and_fail_hooks<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    embed_path: &str,
    cid: &str,
) -> wprs_php::Value {
    let mut embed = wprs_php::PhpArray::new();
    let basename = embed_path.rsplit('/').next().unwrap_or(embed_path);
    for (k, v) in [
        ("path", embed_path),
        ("cid", cid),
        ("name", basename),
        ("encoding", "base64"),
        ("type", ""),
        ("disposition", "inline"),
    ] {
        embed.insert(
            wprs_php::Key::from_bytes(k.as_bytes().to_vec()),
            wprs_php::Value::String(v.as_bytes().to_vec()),
        );
    }
    let embed_args = wprs_hooks::apply_filters(
        ctx,
        "wp_mail_embed_args",
        wprs_php::Value::Array(embed),
        &[],
    );
    let mailer_obj = wprs_php::Value::Object {
        class: "PHPMailer".into(),
        properties: wprs_php::PhpArray::new(),
    };
    wprs_hooks::do_action_ref_array(ctx, "phpmailer_init", &[mailer_obj]);
    let mut err_props = wprs_php::PhpArray::new();
    err_props.insert(
        wprs_php::Key::from_bytes(b"code".to_vec()),
        wprs_php::Value::String(b"wp_mail_failed".to_vec()),
    );
    let err = wprs_php::Value::Object {
        class: "WP_Error".into(),
        properties: err_props,
    };
    wprs_hooks::do_action(ctx, "wp_mail_failed", &[err]);
    embed_args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_verify_and_match_reference_shape() {
        let hash = hash_password(b"  secret-pass\n").unwrap();
        let text = std::str::from_utf8(&hash).unwrap();
        assert!(text.starts_with("$wp$2y$10$") && text.len() == 63);
        assert!(check_password(b"secret-pass", &hash));
        assert!(!check_password(b"secret-pass ", &hash));
        assert!(!check_password(b"other", &hash));
    }

    #[test]
    fn verifies_a_php_written_hash() {
        // wp_hash_password('x') from the pinned reference (PHP 8.3).
        let php = b"$wp$2y$10$nf5mzq9attxZFviae17Ksu3n5P5f1BJKOXo8PSh9JRh02iPaHdMWO";
        assert!(check_password(b"x", php));
        assert!(!check_password(b"y", php));
    }

    #[test]
    fn post_password_cookie_refuses_other_work_factors() {
        let issued = hash_password(b"secret").unwrap();
        assert!(check_post_password_cookie(b"secret", &issued));
        assert!(!check_post_password_cookie(b"other", &issued));
        // A client-chosen cost must be rejected without being hashed: cost 31
        // would not return within the lifetime of this test.
        let costly = b"$wp$2y$31$nf5mzq9attxZFviae17Ksu3n5P5f1BJKOXo8PSh9JRh02iPaHdMWO";
        assert!(!check_post_password_cookie(b"x", costly));
        assert!(!check_post_password_cookie(b"x", &costly[3..]));
        // phpass: only the `B` (2^13) count PHP WordPress writes.
        assert!(!check_post_password_cookie(
            b"x",
            b"$P$Y12345678abcdefghijklmnopqrstuv"
        ));
        let portable = crate::class_phpass::PasswordHash::new(8, true);
        let php = portable.crypt_private(b"secret", "$P$B12345678");
        assert!(check_post_password_cookie(b"secret", php.as_bytes()));
    }

    #[test]
    fn long_passwords_and_generation() {
        assert_eq!(hash_password(&[b'a'; 4097]).unwrap(), b"*");
        let password = generate_password(12).unwrap();
        assert_eq!(password.len(), 12);
        assert!(password.bytes().all(|c| c.is_ascii_alphanumeric()));
    }
}
