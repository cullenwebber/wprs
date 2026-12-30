//! Server-side rendering of `core/loginout` (`wp-includes/blocks/loginout.php`).
use crate::blocks::{attribute, wrap, wrapper};
use crate::comments::esc_html;
use crate::{ThemeContext, ThemeError};
use wprs_blocks::Block;
use wprs_feeds::content;
use wprs_hooks::apply_filters;
use wprs_php::Value;

pub(crate) fn renderers<C: ThemeContext>() -> Vec<crate::blocks::Renderer<C>> {
    vec![crate::blocks::Renderer::new(b"core/loginout", render)]
}

fn unsupported<T>(part: impl Into<String>) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

/// Boolean attribute after `WP_Block_Type::prepare_attributes_for_render()`:
/// `rest_is_boolean()` accepts bools, `0`/`1`, and `"0"`/`"1"`/`"true"`/`"false"`
/// (case-insensitive) without coercing them, while invalid or missing values
/// fall back to the `block.json` default; PHP then evaluates truthiness.
fn bool_attr(block: &Block, name: &str, default: bool) -> bool {
    match attribute(block, &[name]) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Int(0)) => false,
        Some(Value::Int(1)) => true,
        Some(Value::String(s)) if s == b"0" => false,
        Some(Value::String(s))
            if s == b"1" || s.eq_ignore_ascii_case(b"true") || s.eq_ignore_ascii_case(b"false") =>
        {
            true
        }
        _ => default,
    }
}

/// `wp_login_url( $redirect )` (`wp-includes/general-template.php`).
pub(crate) fn login_url<C: ThemeContext>(
    ctx: &mut C,
    siteurl: &[u8],
    redirect: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let mut url = [siteurl, b"/wp-login.php"].concat();
    if !redirect.is_empty() {
        let encoded = wprs_formatting::query_arg::urlencode(redirect);
        url = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"redirect_to".to_vec(), Value::String(encoded))],
            &url,
        )
        .map_err(|error| ThemeError::Unsupported(error.to_string()))?;
    }
    match apply_filters(
        ctx,
        "login_url",
        Value::String(url),
        &[Value::String(redirect.to_vec()), Value::Bool(false)],
    ) {
        Value::String(s) => Ok(s),
        _ => unsupported("non-string login_url"),
    }
}

/// `wp_loginout( $redirect, false )` (`wp-includes/general-template.php`).
pub fn wp_loginout<C: ThemeContext>(
    ctx: &mut C,
    siteurl: &[u8],
    redirect: &[u8],
    logged_in: bool,
) -> Result<Vec<u8>, ThemeError> {
    let link = if logged_in {
        let logout = crate::admin_bar::logout_url(ctx, redirect)?;
        let label = wprs_feeds::i18n::translate(ctx, "Log out")?;
        [
            b"<a href=\"".as_slice(),
            &content::esc_url(ctx, &logout)?,
            b"\">",
            label.as_bytes(),
            b"</a>",
        ]
        .concat()
    } else {
        let login = login_url(ctx, siteurl, redirect)?;
        let label = wprs_feeds::i18n::translate(ctx, "Log in")?;
        [
            b"<a href=\"".as_slice(),
            &content::esc_url(ctx, &login)?,
            b"\">",
            label.as_bytes(),
            b"</a>",
        ]
        .concat()
    };
    match apply_filters(ctx, "loginout", Value::String(link), &[]) {
        Value::String(s) => Ok(s),
        _ => unsupported("non-string loginout"),
    }
}

/// `wp_login_form( $args )` (`wp-includes/general-template.php`).
pub fn wp_login_form<C: ThemeContext>(
    ctx: &mut C,
    args: wprs_php::PhpArray,
) -> Result<Option<Vec<u8>>, ThemeError> {
    use wprs_php::Key;
    let key = |s: &str| Key::from_bytes(s.as_bytes().to_vec());
    let txt = |s: &[u8]| Value::String(s.to_vec());
    let default_redirect = [
        b"http://".as_slice(),
        &ctx.request_host(),
        &ctx.request_uri(),
    ]
    .concat();
    let mut defaults = wprs_php::PhpArray::new();
    let lbl_username = wprs_feeds::i18n::translate(ctx, "Username or Email Address")?;
    let lbl_password = wprs_feeds::i18n::translate(ctx, "Password")?;
    let lbl_remember = wprs_feeds::i18n::translate(ctx, "Remember Me")?;
    let lbl_log_in = wprs_feeds::i18n::translate(ctx, "Log In")?;
    defaults.insert(key("echo"), Value::Bool(true));
    defaults.insert(key("redirect"), txt(&default_redirect));
    defaults.insert(key("form_id"), txt(b"loginform"));
    defaults.insert(key("label_username"), txt(lbl_username.as_bytes()));
    defaults.insert(key("label_password"), txt(lbl_password.as_bytes()));
    defaults.insert(key("label_remember"), txt(lbl_remember.as_bytes()));
    defaults.insert(key("label_log_in"), txt(lbl_log_in.as_bytes()));
    defaults.insert(key("id_username"), txt(b"user_login"));
    defaults.insert(key("id_password"), txt(b"user_pass"));
    defaults.insert(key("id_remember"), txt(b"rememberme"));
    defaults.insert(key("id_submit"), txt(b"wp-submit"));
    defaults.insert(key("remember"), Value::Bool(true));
    defaults.insert(key("value_username"), txt(b""));
    defaults.insert(key("value_remember"), Value::Bool(false));
    defaults.insert(key("required_username"), Value::Bool(false));
    defaults.insert(key("required_password"), Value::Bool(false));

    let filtered_defaults = apply_filters(
        ctx,
        "login_form_defaults",
        Value::Array(defaults.clone()),
        &[],
    );
    let mut merged = match filtered_defaults {
        Value::Array(arr) => arr,
        _ => defaults,
    };
    for (k, v) in args.iter() {
        merged.insert(k.clone(), v.clone());
    }

    let get_bytes = |name: &str| -> Vec<u8> {
        merged
            .get(&key(name))
            .map(Value::to_string_bytes)
            .unwrap_or_default()
    };
    let get_bool = |name: &str| -> bool { merged.get(&key(name)).is_some_and(Value::to_bool) };

    let top = apply_filters(
        ctx,
        "login_form_top",
        txt(b""),
        &[Value::Array(merged.clone())],
    )
    .to_string_bytes();
    let middle = apply_filters(
        ctx,
        "login_form_middle",
        txt(b""),
        &[Value::Array(merged.clone())],
    )
    .to_string_bytes();
    let bottom = apply_filters(
        ctx,
        "login_form_bottom",
        txt(b""),
        &[Value::Array(merged.clone())],
    )
    .to_string_bytes();

    let action = crate::page::site_url(ctx, "wp-login.php")?;
    let form_id = content::esc_attr(ctx, &get_bytes("form_id"))?;
    let id_user = content::esc_attr(ctx, &get_bytes("id_username"))?;
    let lbl_user = esc_html(ctx, &get_bytes("label_username"))?;
    let val_user = content::esc_attr(ctx, &get_bytes("value_username"))?;
    let req_user: &[u8] = if get_bool("required_username") {
        b" required=\"required\""
    } else {
        b""
    };
    let id_pass = content::esc_attr(ctx, &get_bytes("id_password"))?;
    let lbl_pass = esc_html(ctx, &get_bytes("label_password"))?;
    let req_pass: &[u8] = if get_bool("required_password") {
        b" required=\"required\""
    } else {
        b""
    };
    let remember_html = if get_bool("remember") {
        let id_rem = content::esc_attr(ctx, &get_bytes("id_remember"))?;
        let lbl_rem = esc_html(ctx, &get_bytes("label_remember"))?;
        let checked: &[u8] = if get_bool("value_remember") {
            b" checked=\"checked\""
        } else {
            b""
        };
        [
            b"<p class=\"login-remember\"><label><input name=\"rememberme\" type=\"checkbox\" id=\""
                .as_slice(),
            &id_rem,
            b"\" value=\"forever\"",
            checked,
            b" /> ",
            &lbl_rem,
            b"</label></p>",
        ]
        .concat()
    } else {
        Vec::new()
    };
    let id_submit = content::esc_attr(ctx, &get_bytes("id_submit"))?;
    let lbl_submit = content::esc_attr(ctx, &get_bytes("label_log_in"))?;
    let redirect = content::esc_url(ctx, &get_bytes("redirect"))?;

    let direction_style: &[u8] = if wprs_feeds::i18n::is_rtl(ctx)? {
        b" style=\"direction: ltr;\""
    } else {
        b""
    };
    let mut form = Vec::new();
    form.extend_from_slice(b"<form name=\"");
    form.extend_from_slice(&form_id);
    form.extend_from_slice(b"\" id=\"");
    form.extend_from_slice(&form_id);
    form.extend_from_slice(b"\" action=\"");
    form.extend_from_slice(&content::esc_url(ctx, &action)?);
    form.extend_from_slice(b"\" method=\"post\">");
    form.extend_from_slice(&top);
    form.extend_from_slice(b"<p class=\"login-username\">\n\t\t\t\t<label for=\"");
    form.extend_from_slice(&id_user);
    form.extend_from_slice(b"\">");
    form.extend_from_slice(&lbl_user);
    form.extend_from_slice(b"</label>\n\t\t\t\t<input type=\"text\" name=\"log\" id=\"");
    form.extend_from_slice(&id_user);
    form.extend_from_slice(b"\" autocomplete=\"username\" class=\"input\" value=\"");
    form.extend_from_slice(&val_user);
    form.extend_from_slice(b"\" size=\"20\"");
    form.extend_from_slice(req_user);
    form.extend_from_slice(direction_style);
    form.extend_from_slice(b" />\n\t\t\t</p><p class=\"login-password\">\n\t\t\t\t<label for=\"");
    form.extend_from_slice(&id_pass);
    form.extend_from_slice(b"\">");
    form.extend_from_slice(&lbl_pass);
    form.extend_from_slice(b"</label>\n\t\t\t\t<input type=\"password\" name=\"pwd\" id=\"");
    form.extend_from_slice(&id_pass);
    form.extend_from_slice(
        b"\" autocomplete=\"current-password\" spellcheck=\"false\" class=\"input\" value=\"\" size=\"20\"",
    );
    form.extend_from_slice(req_pass);
    form.extend_from_slice(direction_style);
    form.extend_from_slice(b" />\n\t\t\t</p>");
    form.extend_from_slice(&middle);
    form.extend_from_slice(&remember_html);
    form.extend_from_slice(
        b"<p class=\"login-submit\">\n\t\t\t\t<input type=\"submit\" name=\"wp-submit\" id=\"",
    );
    form.extend_from_slice(&id_submit);
    form.extend_from_slice(b"\" class=\"button button-primary\" value=\"");
    form.extend_from_slice(&lbl_submit);
    form.extend_from_slice(b"\" />\n\t\t\t\t<input type=\"hidden\" name=\"redirect_to\" value=\"");
    form.extend_from_slice(&redirect);
    form.extend_from_slice(b"\" />\n\t\t\t</p>");
    form.extend_from_slice(&bottom);
    form.extend_from_slice(b"</form>");

    if get_bool("echo") {
        crate::classic::echo(ctx, form);
        Ok(None)
    } else {
        Ok(Some(form))
    }
}

/// `wp_login_form( array( 'echo' => false ) )` with the block-theme button
/// classes applied to the submit input (`render_block_core_loginout`).
fn login_form<C: ThemeContext>(
    ctx: &mut C,
    _siteurl: &[u8],
    current_url: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let mut args = wprs_php::PhpArray::new();
    args.insert(
        wprs_php::Key::from_bytes(b"echo".to_vec()),
        Value::Bool(false),
    );
    args.insert(
        wprs_php::Key::from_bytes(b"redirect".to_vec()),
        Value::String(current_url.to_vec()),
    );
    let form = wp_login_form(ctx, args)?.unwrap_or_default();
    if crate::classic::loaded(ctx).is_none() {
        Ok(content::replace(
            &form,
            b"class=\"button button-primary\"",
            b"class=\"button button-primary wp-block-button__link wp-element-button\"",
        ))
    } else {
        Ok(form)
    }
}

/// `render_block_core_loginout` (`wp-includes/blocks/loginout.php`).
pub(crate) fn render<C: ThemeContext>(
    ctx: &mut C,
    block: &Block,
    _inner: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    if ctx.hooks().has("site_url", None, None).to_bool() {
        return unsupported("site_url callbacks");
    }
    let Value::String(siteurl) = wprs_options::get(ctx, "siteurl", None)? else {
        return unsupported("non-string siteurl");
    };
    let scheme: &[u8] = if siteurl.starts_with(b"https://") {
        b"https://"
    } else if siteurl.starts_with(b"http://") {
        b"http://"
    } else {
        return unsupported("non-HTTP(S) siteurl for the login link");
    };
    let current_url = [scheme, &ctx.request_host(), &ctx.request_uri()].concat();
    let logged_in = ctx.current_user_id() != 0;
    let redirect: &[u8] = if bool_attr(block, "redirectToCurrent", true) {
        &current_url
    } else {
        b""
    };
    let mut contents = wp_loginout(ctx, &siteurl, redirect, logged_in)?;
    let classes: &[u8] = if !logged_in && bool_attr(block, "displayLoginAsForm", false) {
        contents = login_form(ctx, &siteurl, &current_url)?;
        b"logged-out has-login-form"
    } else if logged_in {
        b"logged-in"
    } else {
        b"logged-out"
    };
    Ok(wrap("div", &wrapper(ctx, block, classes)?, &contents))
}
