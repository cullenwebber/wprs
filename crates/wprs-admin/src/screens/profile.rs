//! wp-admin/profile.php through wp-admin/user-edit.php (IS_PROFILE_PAGE):
//! the current user's profile form.
use super::page::{
    Admin, esc_attr, esc_html, esc_url, lossy, nonce, option, option_bytes, user_meta, user_option,
};
use super::{Result, require_unhooked};
use crate::Ctx;
use wprs_auth::cookie::AuthContext as _;
use wprs_php::Key;
use wprs_php::Value;
use wprs_query::{QueryContext as _, Row};

fn key_text(key: &Key) -> String {
    match key {
        Key::Int(n) => n.to_string(),
        Key::String(s) => lossy(s),
    }
}

/// The users-table columns WP_User::__get reads from `$this->data`.
const USER_COLUMNS: &[&str] = &[
    "ID",
    "user_login",
    "user_pass",
    "user_nicename",
    "user_email",
    "user_url",
    "user_registered",
    "user_activation_key",
    "user_status",
    "display_name",
];

/// get_user_to_edit( $user_id ): a WP_User whose fields read through
/// sanitize_user_field( ..., 'edit' ).
pub struct EditUser {
    pub id: u64,
    row: Row,
}

impl EditUser {
    pub fn load(ctx: &mut Ctx, id: u64) -> Result<Option<Self>> {
        let p = ctx.table_prefix();
        let row = ctx
            .query_rows(&format!("SELECT * FROM {p}users WHERE ID = {id} LIMIT 1"))
            .map_err(|e| e.to_string())?
            .into_iter()
            .next();
        Ok(row.map(|row| Self { id, row }))
    }

    /// WP_User::__get( $key ) without the edit filter.
    pub fn raw(&self, ctx: &mut Ctx, key: &str) -> Result<Value> {
        if USER_COLUMNS.contains(&key) {
            return Ok(Value::String(wprs_feeds::content::field(&self.row, key)));
        }
        Ok(user_meta(ctx, self.id, key)?.unwrap_or(Value::String(Vec::new())))
    }

    /// The raw field as text.
    pub fn raw_text(&self, ctx: &mut Ctx, key: &str) -> Result<Vec<u8>> {
        match self.raw(ctx, key)? {
            Value::String(s) => Ok(s),
            Value::Int(n) => Ok(n.to_string().into_bytes()),
            Value::Float(f) => Ok(Value::Float(f).to_string_bytes()),
            Value::Bool(true) => Ok(b"1".to_vec()),
            Value::Bool(false) | Value::Null => Ok(Vec::new()),
            _ => Ok(Vec::new()),
        }
    }

    /// WP_User::__get( $key ) with `filter = 'edit'`: sanitize_user_field()
    /// applies the edit filter and esc_attr (esc_html for description).
    pub fn edit(&self, ctx: &mut Ctx, key: &str) -> Result<String> {
        let value = self.raw_text(ctx, key)?;
        let hook = if key.contains("user_") {
            format!("edit_{key}")
        } else {
            format!("edit_user_{key}")
        };
        require_unhooked(ctx, &hook)?;
        if key == "description" {
            esc_html(ctx, &value)
        } else {
            esc_attr(ctx, &value)
        }
    }
}

/// checked( $checked, $current ) for string operands.
fn checked(a: &[u8], b: &[u8]) -> &'static str {
    if a == b { " checked='checked'" } else { "" }
}

/// selected( $selected, $current ) for string operands.
fn selected(a: &[u8], b: &[u8]) -> &'static str {
    if a == b { " selected='selected'" } else { "" }
}

/// The admin color schemes register_admin_color_schemes() defines:
/// key, name, stylesheet directory (None for Fresh), palette, icon colors.
pub type Scheme = (
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static [&'static str],
    [&'static str; 3],
);
pub const SCHEMES: &[Scheme] = &[
    (
        "modern",
        "Default",
        Some("modern"),
        &["#1e1e1e", "#3858e9", "#7b90ff"],
        ["#f3f1f1", "#fff", "#fff"],
    ),
    (
        "fresh",
        "Fresh",
        None,
        &["#1d2327", "#2c3338", "#2271b1", "#72aee6"],
        ["#a7aaad", "#72aee6", "#fff"],
    ),
    (
        "light",
        "Light",
        Some("light"),
        &["#e5e5e5", "#6a6a6a", "#c64606", "#007cba"],
        ["#999", "#ccc", "#ccc"],
    ),
    (
        "blue",
        "Blue",
        Some("blue"),
        &["#183751", "#245278", "#437aa8", "#e1a948"],
        ["#e5f8ff", "#fff", "#fff"],
    ),
    (
        "midnight",
        "Midnight",
        Some("midnight"),
        &["#232a2e", "#333c42", "#69a8bb", "#cf4339"],
        ["#f1f2f3", "#fff", "#fff"],
    ),
    (
        "sunrise",
        "Sunrise",
        Some("sunrise"),
        &["#6f2724", "#8a312d", "#ad631e", "#ccaf0b"],
        ["#f3f1f1", "#fff", "#fff"],
    ),
    (
        "ectoplasm",
        "Ectoplasm",
        Some("ectoplasm"),
        &["#392751", "#4a3369", "#646c3e", "#d46f15"],
        ["#ece6f6", "#fff", "#fff"],
    ),
    (
        "ocean",
        "Ocean",
        Some("ocean"),
        &["#2b3f44", "#39535a", "#567958", "#aa9d88"],
        ["#f2fcff", "#fff", "#fff"],
    ),
    (
        "coffee",
        "Coffee",
        Some("coffee"),
        &["#382e27", "#5c4c40", "#916745", "#9ea476"],
        ["#f3f2f1", "#fff", "#fff"],
    ),
];

/// admin_color_scheme_picker( $user_id ).
fn color_scheme_picker(ctx: &mut Ctx, user_id: u64) -> Result<String> {
    // ksort(), then Modern, Fresh and Light first.
    let mut order: Vec<&Scheme> = SCHEMES.iter().collect();
    order.sort_by_key(|s| s.0);
    let first = ["modern", "fresh", "light"];
    let mut sorted: Vec<&Scheme> = first
        .iter()
        .filter_map(|k| order.iter().find(|s| s.0 == *k).copied())
        .collect();
    sorted.extend(order.iter().filter(|s| !first.contains(&s.0)).copied());
    let current = match user_option(ctx, user_id, "admin_color")? {
        Value::String(s) => lossy(&s),
        Value::Bool(false) | Value::Null => String::new(),
        _ => "fresh".to_string(),
    };
    let current = if current.is_empty() || !SCHEMES.iter().any(|s| s.0 == current) {
        "modern".to_string()
    } else {
        current
    };
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let color_nonce = nonce(ctx, "save-color-scheme")?;
    let mut out = format!(
        "\t<fieldset id=\"color-picker\" class=\"scheme-list\">\n\t\t<legend class=\"screen-reader-text\"><span>Administration Color Scheme</span></legend>\n\t\t<input type=\"hidden\" id=\"color-nonce\" name=\"color-nonce\" value=\"{color_nonce}\" />"
    );
    for (key, name, dir, colors, icons) in sorted {
        let class = if *key == current { "selected" } else { "" };
        let check = checked(key.as_bytes(), current.as_bytes());
        let url = match dir {
            Some(dir) => esc_url(
                ctx,
                format!("{site}/wp-admin/css/colors/{dir}/colors.min.css").as_bytes(),
            )?,
            None => String::new(),
        };
        let icon_json = format!(
            "{{\"icons\":{{\"base\":\"{}\",\"focus\":\"{}\",\"current\":\"{}\"}}}}",
            icons[0], icons[1], icons[2]
        );
        let icon_json = esc_attr(ctx, icon_json.as_bytes())?;
        out.push_str(&format!("\t\t\t<div class=\"color-option {class}\">\n\t\t\t\t<input name=\"admin_color\" id=\"admin_color_{key}\" type=\"radio\" value=\"{key}\" {check} />\n\t\t\t\t<input type=\"hidden\" class=\"css_url\" value=\"{url}\" />\n\t\t\t\t<input type=\"hidden\" class=\"icon_colors\" value=\"{icon_json}\" />\n\t\t\t\t<label for=\"admin_color_{key}\">{name}</label>\n\t\t\t\t<div class=\"color-palette\">\n\t\t\t\t"));
        for color in colors.iter() {
            out.push_str(&format!("\t\t\t\t\t<div class=\"color-palette-shade\" style=\"background-color: {color}\">&nbsp;</div>\n\t\t\t\t\t"));
        }
        out.push_str("\t\t\t\t</div>\n\t\t\t</div>\n\t\t\t");
    }
    out.push_str("\t</fieldset>\n\t");
    Ok(out)
}

/// get_available_languages(): `.mo` and `.l10n.php` files in WP_LANG_DIR.
pub fn available_languages(ctx: &mut Ctx) -> Result<Vec<String>> {
    require_unhooked(ctx, "get_available_languages")?;
    let Some(root) = crate::login::INSTALL_ROOT.get() else {
        return Ok(Vec::new());
    };
    let mut languages = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root.join("wp-content/languages")) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let stem = if let Some(s) = name.strip_suffix(".l10n.php") {
                s
            } else if let Some(s) = name.strip_suffix(".mo") {
                s
            } else {
                continue;
            };
            if stem.is_empty()
                || stem.starts_with("continents-cities-")
                || stem.starts_with("ms-")
                || stem.starts_with("admin-")
            {
                continue;
            }
            let locale = stem.to_string();
            if !languages.contains(&locale) {
                languages.push(locale);
            }
        }
    }
    languages.sort();
    Ok(languages)
}

/// wp_get_available_translations(): the stored `available_translations`
/// site transient. wprs never asks wordpress.org for the list (SPEC §6.21:
/// languages offered are the installed ones).
pub fn available_translations(ctx: &mut Ctx) -> Result<()> {
    let _ = wprs_options::site_transients::get(ctx, "available_translations")
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// wp_dropdown_languages() for installed languages.
pub fn dropdown_languages(
    ctx: &mut Ctx,
    name: &str,
    id: &str,
    selected_value: &str,
    show_site_default: bool,
) -> Result<String> {
    // Called with no 'translations' argument.
    available_translations(ctx)?;
    let installed = available_languages(ctx)?;
    let mut structure = Vec::new();
    if show_site_default {
        structure.push(format!(
            "<option value=\"site-default\" data-installed=\"1\"{}>Site Default</option>",
            selected(b"site-default", selected_value.as_bytes())
        ));
    }
    structure.push(format!(
        "<option value=\"\" lang=\"en\" data-installed=\"1\"{}>English (United States)</option>",
        selected(b"", selected_value.as_bytes())
    ));
    for locale in installed {
        if locale == "en_US" {
            continue;
        }
        let val = esc_attr(ctx, locale.as_bytes())?;
        let label = esc_html(ctx, locale.as_bytes())?;
        structure.push(format!(
            "<option value=\"{val}\" data-installed=\"1\"{}>{label}</option>",
            selected(locale.as_bytes(), selected_value.as_bytes())
        ));
    }
    Ok(format!(
        "<select name=\"{}\" id=\"{}\">{}</select>",
        esc_attr(ctx, name.as_bytes())?,
        esc_attr(ctx, id.as_bytes())?,
        structure.join("\n")
    ))
}

/// wp_can_install_language_pack() for a user who may install languages:
/// file modifications are allowed and the content directory is writable.
pub fn can_install_translations(ctx: &mut Ctx, admin: &mut Admin) -> Result<bool> {
    if !admin.can(ctx, "install_languages")? {
        return Ok(false);
    }
    require_unhooked(ctx, "file_mod_allowed")?;
    Ok(true)
}

/// `wp_is_application_passwords_available_for_user()`:
/// true on HTTPS or `WP_ENVIRONMENT_TYPE=local`, or when enabled by filter.
fn application_passwords_available(ctx: &mut Ctx) -> Result<bool> {
    let site_https = option(ctx, "siteurl")?
        .to_string_bytes()
        .starts_with(b"https://");
    let supported = wprs_auth::class_wp_application_passwords::WpApplicationPasswords::is_supported(
        site_https || ctx.is_ssl(),
    );
    let avail = wprs_hooks::apply_filters(
        ctx,
        "wp_is_application_passwords_available",
        Value::Bool(supported),
        &[],
    )
    .to_bool();
    if !avail {
        return Ok(false);
    }
    Ok(wprs_hooks::apply_filters(
        ctx,
        "wp_is_application_passwords_available_for_user",
        Value::Bool(true),
        &[],
    )
    .to_bool())
}

/// Render the `#application-passwords-section` UI when available, plus the
/// `tmpl-new-application-password` and `tmpl-application-password-row` templates.
fn render_application_passwords_section(ctx: &mut Ctx, user_id: u64) -> Result<(String, String)> {
    let mut table = super::list_table_subclasses_api::WpApplicationPasswordsListTable::default();
    let stored = user_meta(
        ctx,
        user_id,
        wprs_auth::class_wp_application_passwords::USERMETA_KEY_APPLICATION_PASSWORDS,
    )?;
    let mut items = Vec::new();
    if let Some(Value::Array(list)) = stored {
        for (_, v) in list.iter() {
            if let Value::Array(item) = v {
                items.push(item.clone());
            }
        }
    }
    let has_items = !items.is_empty();
    table.prepare_items(items);

    let mut section = String::from(
        "\t\t\t\t\t\t</table>\n\n\t\t\t\t\t\t\t\t\t\t\t<div class=\"application-passwords hide-if-no-js\" id=\"application-passwords-section\">\n\t\t\t\t\t\t\t<h2>Application Passwords</h2>\n\t\t\t\t\t\t\t<p>Application passwords allow authentication via non-interactive systems, such as XML-RPC or the REST API, without providing your actual password. Application passwords can be easily revoked. They cannot be used for traditional logins to your website.</p>\n",
    );
    section.push_str(
        "\t\t\t\t\t\t\t\t<div class=\"create-application-password form-wrap\">\n\t\t\t\t\t\t\t\t\t<div class=\"form-field\">\n\t\t\t\t\t\t\t\t\t\t<label for=\"new_application_password_name\">New Application Password Name</label>\n\t\t\t\t\t\t\t\t\t\t<input type=\"text\" size=\"30\" id=\"new_application_password_name\" name=\"new_application_password_name\" class=\"input ltr\" aria-required=\"true\" aria-describedby=\"new_application_password_name_desc\" spellcheck=\"false\" />\n\t\t\t\t\t\t\t\t\t\t<p class=\"description\" id=\"new_application_password_name_desc\">Required to create an Application Password, but not to update the user.</p>\n\t\t\t\t\t\t\t\t\t</div>\n\t\t\t\t\t\t\t\t\t<button type=\"button\" name=\"do_new_application_password\" id=\"do_new_application_password\" class=\"button button-secondary\">Add Application Password</button>\n\t\t\t\t\t\t\t\t</div>\n",
    );
    section.push_str("\t\t\t\t\t\t\t\t<div class=\"application-passwords-list-table-wrapper\">\n");
    section.push_str(&table.display_tablenav(ctx, "top"));
    section.push_str(
        "<table class=\"wp-list-table widefat fixed striped table-view-list application-passwords-user\">\n<thead>\n<tr>\n\t<th scope=\"col\" id=\"name\" class=\"manage-column column-name column-primary\">Name</th>\n\t<th scope=\"col\" id=\"created\" class=\"manage-column column-created\">Created</th>\n\t<th scope=\"col\" id=\"last_used\" class=\"manage-column column-last_used\">Last Used</th>\n\t<th scope=\"col\" id=\"last_ip\" class=\"manage-column column-last_ip\">Last IP</th>\n\t<th scope=\"col\" id=\"revoke\" class=\"manage-column column-revoke\">Revoke</th>\n</tr>\n</thead>\n<tbody id=\"the-list\">\n",
    );
    if has_items {
        let rows = table.items.clone();
        for item in &rows {
            section.push_str(&table.single_row(ctx, item));
            section.push('\n');
        }
    } else {
        section.push_str("<tr class=\"no-items\"><td class=\"colspanchange\" colspan=\"5\">No items found.</td></tr>\n");
    }
    section.push_str(
        "</tbody>\n<tfoot>\n<tr>\n\t<th scope=\"col\" class=\"manage-column column-name column-primary\">Name</th>\n\t<th scope=\"col\" class=\"manage-column column-created\">Created</th>\n\t<th scope=\"col\" class=\"manage-column column-last_used\">Last Used</th>\n\t<th scope=\"col\" class=\"manage-column column-last_ip\">Last IP</th>\n\t<th scope=\"col\" class=\"manage-column column-revoke\">Revoke</th>\n</tr>\n</tfoot>\n</table>\n",
    );
    section.push_str(&table.display_tablenav(ctx, "bottom"));
    section.push_str("\t\t\t\t\t\t\t\t</div>\n\t\t\t\t\t\t</div>\n\t\t\t\t");

    let row_tmpl = table.print_js_template_row(ctx);
    let templates = format!(
        "<script type=\"text/html\" id=\"tmpl-new-application-password\">\n\t<div class=\"notice notice-success is-dismissible new-application-password-notice\" role=\"alert\">\n\t\t<p class=\"application-password-display\">\n\t\t\t<label for=\"new-application-password-value\">\n\t\t\t\tYour new password for <strong>{{{{ data.name }}}}</strong> is:\t\t\t</label>\n\t\t\t<input id=\"new-application-password-value\" type=\"text\" class=\"code\" readonly=\"readonly\" value=\"{{{{ data.password }}}}\" />\n\t\t\t<button type=\"button\" class=\"button copy-button\" data-clipboard-text=\"{{{{ data.password }}}}\">Copy</button>\n\t\t\t<span class=\"success hidden\" aria-hidden=\"true\">Copied!</span>\n\t\t</p>\n\t\t<p>Be sure to save this in a safe location. You will not be able to retrieve it.</p>\n\t\t<button type=\"button\" class=\"notice-dismiss\">\n\t\t\t<span class=\"screen-reader-text\">\n\t\t\t\tDismiss this notice.\t\t\t</span>\n\t\t</button>\n\t</div>\n</script>\n\n<script type=\"text/html\" id=\"tmpl-application-password-row\">\n\t{row_tmpl}\n</script>\n"
    );
    Ok((section, templates))
}

/// The number of unexpired sessions (WP_Session_Tokens::get_all()).
fn session_count(ctx: &mut Ctx, user_id: u64) -> Result<usize> {
    let now = ctx.now();
    let Some(Value::Array(sessions)) = user_meta(ctx, user_id, "session_tokens")? else {
        return Ok(0);
    };
    let mut count = 0;
    for (_, session) in sessions.iter() {
        let expiration = match session {
            Value::Int(_) | Value::String(_) => session.to_int(),
            Value::Array(fields) => fields
                .get(&Key::from_bytes(b"expiration".to_vec()))
                .map_or(0, Value::to_int),
            _ => continue,
        };
        if expiration >= now {
            count += 1;
        }
    }
    Ok(count)
}

pub struct Profile {
    pub user: EditUser,
    /// The wp_admin_notice() markup of edit_user()'s errors, if any.
    pub errors: String,
    /// IS_PROFILE_PAGE: the current user's own profile on either screen.
    own: bool,
    /// The signed-in user (get_current_user_id()).
    current_id: u64,
    /// esc_url( $wp_http_referer ), user-edit.php's hidden field.
    referer: String,
}

const PROFILE_HELP: &str = "<p>Your profile contains information about you (your &#8220;account&#8221;) as well as some personal options related to using WPRS.</p><p>You can change your password, turn on keyboard shortcuts, change the color scheme of your WPRS administration screens, and turn off the WYSIWYG (Visual) editor, among other things. You can hide the Toolbar (formerly called the Admin Bar) from the front end of your site, however it cannot be disabled on the admin screens.</p><p>You can select the language you wish to use while using the WPRS administration screen without affecting the language site visitors see.</p><p>Your username cannot be changed, but you can use other fields to enter your real name or a nickname, and change which name to display on your posts.</p><p>You can log out of other devices, such as your phone or a public computer, by clicking the Log Out Everywhere Else button.</p><p>Required fields are indicated; the rest are optional. Profile information will only be displayed if your theme is set up to do so.</p><p>Remember to click the Update Profile button when you are finished.</p>";

pub fn user_help_sidebar(_article: &str, label: &str) -> String {
    format!(
        "<p><strong>For more information:</strong></p><p><a href=\"https://wprs.dev/\">{label}</a></p><p><a href=\"https://wprs.dev/\">Support forums</a></p>"
    )
}

/// user-edit.php up to admin-header.php for `user_id`: `own` is
/// IS_PROFILE_PAGE, `referer` the cleaned wp_http_referer.
pub fn prepare_user(
    ctx: &mut Ctx,
    admin: &mut Admin,
    user_id: u64,
    own: bool,
    referer: &[u8],
) -> Result<Profile> {
    for hook in [
        "personal_options",
        "profile_personal_options",
        "show_user_profile",
        "user_edit_form_tag",
        "user_contactmethods",
        "show_password_fields",
        "additional_capabilities_display",
        "user_profile_picture_description",
        "random_password",
        "admin_color_scheme_picker",
        "wp_create_application_password_form",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let current_id = admin.user_id;
    let Some(user) = EditUser::load(ctx, user_id)? else {
        return Err("Invalid user ID.".to_string());
    };
    admin.enqueue_script("user-profile")?;
    if application_passwords_available(ctx)? {
        admin.enqueue_script("application-passwords")?;
    }
    admin.title = if own {
        "Profile".into()
    } else {
        // sprintf( __( 'Edit User %s' ), $profile_user->display_name ).
        format!("Edit User {}", user.edit(ctx, "display_name")?)
    };
    admin.submenu_file = Some(if admin.can(ctx, "edit_users")? && !own {
        "users.php".into()
    } else {
        "profile.php".into()
    });
    admin.parent_file = if admin.can(ctx, "edit_users")? {
        "users.php".into()
    } else {
        "profile.php".into()
    };
    admin
        .screen
        .add_help(("overview".into(), "Overview".into(), PROFILE_HELP.into()));
    admin.screen.set_help_sidebar(user_help_sidebar(
        "users-your-profile-screen",
        "Documentation on User Profiles",
    ));
    // The default switch branch: current_user_can( 'edit_user', $user_id ).
    let id = i64::try_from(user_id).map_err(|_| "user IDs past i64")?;
    if !wprs_auth::capabilities::current_user_can(ctx, b"edit_user", &[Value::Int(id)])
        .map_err(|e| e.to_string())?
    {
        return Err("Sorry, you are not allowed to edit this user.".to_string());
    }
    let referer = if referer.is_empty() {
        String::new()
    } else {
        esc_url(ctx, referer)?
    };
    Ok(Profile {
        user,
        errors: String::new(),
        own,
        current_id,
        referer,
    })
}

/// The `updated` and `error` notices for user-edit.php and profile.php.
pub fn user_notices(ctx: &mut Ctx, query: &str, own: bool, referer: &[u8]) -> Result<String> {
    notices(
        ctx,
        query,
        own,
        referer,
        &[b"action", b"user_id", b"wp_http_referer", b"_wpnonce"],
    )
}

fn notices(
    ctx: &mut Ctx,
    query: &str,
    own: bool,
    referer: &[u8],
    _ignored: &[&[u8]],
) -> Result<String> {
    let get = wprs_php::functions::parse_str(query.as_bytes()).ok_or("unparseable query")?;
    let mut updated = false;
    let mut error: Option<Vec<u8>> = None;
    for (key, value) in get.iter() {
        match (key, value) {
            (Key::String(k), _) if k == b"updated" => updated = true,
            (Key::String(k), Value::String(v)) if k == b"error" => error = Some(v.clone()),
            _ => (),
        }
    }
    for hook in [
        "wp_admin_notice_args",
        "wp_admin_notice_markup",
        "wp_admin_notice",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let mut out = String::new();
    if updated {
        let mut message = if own {
            "<p><strong>Profile updated.</strong></p>".to_string()
        } else {
            "<p><strong>User updated.</strong></p>".to_string()
        };
        if !own && !referer.is_empty() && !lossy(referer).contains("user-new.php") {
            // esc_url( wp_validate_redirect( sanitize_url( $wp_http_referer ),
            // self_admin_url( 'users.php' ) ) ).
            let clean = match wprs_formatting::url::esc_url_raw(
                ctx,
                Value::String(referer.to_vec()),
                Value::Null,
            )
            .map_err(|e| format!("sanitize_url: {e:?}"))?
            {
                Value::String(s) => s,
                _ => Vec::new(),
            };
            let target = match super::terms::validated(ctx, clean)? {
                Some(url) => url,
                None => crate::login::admin_url(ctx, "users.php", "admin")?,
            };
            let target = esc_url(ctx, &target)?;
            message.push_str(&format!(
                "<p><a href=\"{target}\">&larr; Go to Users</a></p>"
            ));
        }
        out.push_str(&format!(
            "<div id=\"message\" class=\"notice is-dismissible updated\">{message}</div>"
        ));
    }
    if let Some(error) = error {
        let message = if error == b"new-email" {
            "Error while saving the new email address. Please try again."
        } else {
            ""
        };
        out.push_str(&format!(
            "<div class=\"notice notice-error\"><p>{message}</p></div>"
        ));
    }
    Ok(out)
}

/// wp_nonce_field( $action ) with the referer field for the current request.
pub fn nonce_field(ctx: &mut Ctx, action: &str, name: &str) -> Result<String> {
    let value = nonce(ctx, action)?;
    let uri = ctx.request_uri.clone();
    // wp_referer_field(): remove_query_arg( '_wp_http_referer' ).
    let uri = if uri.contains(&b'?') {
        wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"_wp_http_referer".to_vec(), Value::Bool(false))],
            &uri,
        )
        .map_err(|e| e.to_string())?
    } else {
        uri
    };
    // wp_referer_field(): esc_url( $request_url ).
    let referer = super::page::esc_url(ctx, &uri)?;
    let name = esc_attr(ctx, name.as_bytes())?;
    Ok(format!(
        "<input type=\"hidden\" id=\"{name}\" name=\"{name}\" value=\"{value}\" /><input type=\"hidden\" name=\"_wp_http_referer\" value=\"{referer}\" />"
    ))
}

/// user-edit.php between admin-header.php and admin-footer.php.
pub fn render(ctx: &mut Ctx, admin: &mut Admin, profile: &Profile) -> Result<String> {
    let user = &profile.user;
    let user_id = user.id;
    let uid = i64::try_from(user_id).map_err(|_| "user IDs past i64")?;
    let own = profile.own;
    let current_id = profile.current_id;
    let is_current_user = user_id == current_id;
    let user_can_edit = admin.can(ctx, "edit_posts")? || admin.can(ctx, "edit_pages")?;
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let screen = if own { "profile.php" } else { "user-edit.php" };
    let action = esc_url(ctx, format!("{site}/wp-admin/{screen}").as_bytes())?;
    let errors = &profile.errors;
    let (heading, add_user) = if own {
        ("Profile".to_string(), "\t\t\t\n".to_string())
    } else {
        let title = esc_html(ctx, admin.title.as_bytes())?;
        // current_user_can( 'create_users' ); the multisite branch is absent.
        let add = if admin.can(ctx, "create_users")? {
            format!(
                "{}<a href=\"user-new.php\" class=\"page-title-action\">Add User</a>\n\t\t\t\n",
                "\t".repeat(12)
            )
        } else {
            format!("{}\n", "\t".repeat(10))
        };
        (title, add)
    };
    let mut out = format!(
        "\n\t\t{errors}\n\t\t<div class=\"wrap\" id=\"profile-page\">\n\t\t\t<h1 class=\"wp-heading-inline\">\n\t\t\t\t\t{heading}\t\t\t</h1>\n\n{add_user}\t\t\t<hr class=\"wp-header-end\">\n\n\t\t\t<form id=\"your-profile\" action=\"{action}\" method=\"post\" novalidate=\"novalidate\"\n\t\t\t\t\t\t\t\t>\n\t\t\t\t"
    );
    out.push_str(&nonce_field(
        ctx,
        &format!("update-user_{user_id}"),
        "_wpnonce",
    )?);
    // `<?php if ( $wp_http_referer ) : ?>` and its hidden field.
    let referer_field = if profile.referer.is_empty() {
        "\t".repeat(8)
    } else {
        format!(
            "{}<input type=\"hidden\" name=\"wp_http_referer\" value=\"{}\" />\n{}",
            "\t".repeat(9),
            profile.referer,
            "\t".repeat(8)
        )
    };
    out.push_str(&format!("{referer_field}<p>\n\t\t\t\t\t<input type=\"hidden\" name=\"from\" value=\"profile\" />\n\t\t\t\t\t<input type=\"hidden\" name=\"checkuser_id\" value=\"{current_id}\" />\n\t\t\t\t</p>\n\n\t\t\t\t<h2>Personal Options</h2>\n\n\t\t\t\t<table class=\"form-table\" role=\"presentation\">\n\t\t\t\t\t"));
    let can = |ctx: &mut Ctx, cap: &str| -> Result<bool> {
        wprs_auth::capabilities::user_can(ctx, uid, cap.as_bytes(), &[]).map_err(|e| e.to_string())
    };
    let rich_editing = user.edit(ctx, "rich_editing")?;
    if !(own && !user_can_edit) && rich_editing == "false" {
        out.push_str(&format!("\t\t\t\t\t\t<tr class=\"user-rich-editing-wrap\">\n\t\t\t\t\t\t\t<th scope=\"row\">Visual Editor</th>\n\t\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t\t<label for=\"rich_editing\"><input name=\"rich_editing\" type=\"checkbox\" id=\"rich_editing\" value=\"false\" {} />\n\t\t\t\t\t\t\t\t\tDisable the visual editor when writing\t\t\t\t\t\t\t\t</label>\n\t\t\t\t\t\t\t</td>\n\t\t\t\t\t\t</tr>\n\t\t\t\t\t", checked(b"false", rich_editing.as_bytes())));
    }
    out.push_str("\n\t\t\t\t\t\n\t\t\t\t\t");
    if can(ctx, "edit_theme_options")? || can(ctx, "edit_plugins")? || can(ctx, "edit_themes")? {
        let value = user.edit(ctx, "syntax_highlighting")?;
        out.push_str(&format!("\t\t\t\t\t<tr class=\"user-syntax-highlighting-wrap\">\n\t\t\t\t\t\t<th scope=\"row\">Syntax Highlighting</th>\n\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t<label for=\"syntax_highlighting\"><input name=\"syntax_highlighting\" type=\"checkbox\" id=\"syntax_highlighting\" value=\"false\" {} />\n\t\t\t\t\t\t\t\tDisable syntax highlighting when editing code\t\t\t\t\t\t\t</label>\n\t\t\t\t\t\t</td>\n\t\t\t\t\t</tr>\n\t\t\t\t\t", checked(b"false", value.as_bytes())));
    }
    out.push_str("\n\t\t\t\t\t");
    // count( $_wp_admin_css_colors ) > 1 && has_action( 'admin_color_scheme_picker' ).
    out.push_str("\t\t\t\t\t<tr class=\"user-admin-color-wrap\">\n\t\t\t\t\t\t<th scope=\"row\">Administration Color Scheme</th>\n\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t");
    out.push_str(&color_scheme_picker(ctx, user_id)?);
    out.push_str("\t\t\t\t\t\t</td>\n\t\t\t\t\t</tr>\n\t\t\t\t\t\n\t\t\t\t\t");
    if !(own && !user_can_edit) {
        let value = user.edit(ctx, "comment_shortcuts")?;
        out.push_str(&format!("\t\t\t\t\t<tr class=\"user-comment-shortcuts-wrap\">\n\t\t\t\t\t\t<th scope=\"row\">Keyboard Shortcuts</th>\n\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t<label for=\"comment_shortcuts\">\n\t\t\t\t\t\t\t\t<input type=\"checkbox\" name=\"comment_shortcuts\" id=\"comment_shortcuts\" value=\"true\" {} />\n\t\t\t\t\t\t\t\tEnable keyboard shortcuts for comment moderation.\t\t\t\t\t\t\t</label>\n\t\t\t\t\t\t\t<a href=\"https://wprs.dev/\">Documentation on Keyboard Shortcuts</a>\t\t\t\t\t\t</td>\n\t\t\t\t\t</tr>\n\t\t\t\t\t", checked(b"true", value.as_bytes())));
    }
    // _get_admin_bar_pref( 'front', $user_id ).
    let front = match user_option(ctx, user_id, "show_admin_bar_front")? {
        Value::Bool(false) => true,
        Value::String(s) => s == b"true",
        _ => false,
    };
    out.push_str(&format!("\n\t\t\t\t\t<tr class=\"show-admin-bar user-admin-bar-front-wrap\">\n\t\t\t\t\t\t<th scope=\"row\">Toolbar</th>\n\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t<label for=\"admin_bar_front\">\n\t\t\t\t\t\t\t\t<input name=\"admin_bar_front\" type=\"checkbox\" id=\"admin_bar_front\" value=\"1\"{} />\n\t\t\t\t\t\t\t\tShow Toolbar when viewing site\t\t\t\t\t\t\t</label><br />\n\t\t\t\t\t\t</td>\n\t\t\t\t\t</tr>\n\n\t\t\t\t\t", if front { " checked='checked'" } else { "" }));
    if can(ctx, "upload_files")? {
        let value = user.edit(ctx, "infinite_scrolling")?;
        out.push_str(&format!("\t\t\t\t\t<tr class=\"user-infinite-scrolling-wrap\">\n\t\t\t\t\t\t<th scope=\"row\">Infinite Scrolling</th>\n\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t<label for=\"infinite_scrolling\"><input name=\"infinite_scrolling\" type=\"checkbox\" id=\"infinite_scrolling\" value=\"false\" {} />\n\t\t\t\t\t\t\t\tDisable infinite scrolling in the Media Library grid view\t\t\t\t\t\t\t</label>\n\t\t\t\t\t\t</td>\n\t\t\t\t\t</tr>\n\t\t\t\t\t", checked(b"false", value.as_bytes())));
    }
    out.push_str("\n\t\t\t\t\t\t\t\t\t\t");
    let languages = available_languages(ctx)?;
    let can_install = can_install_translations(ctx, admin)?;
    if !languages.is_empty() || can_install {
        let locale = user.edit(ctx, "locale")?;
        let selected_locale = if locale == "en_US" {
            String::new()
        } else if locale.is_empty() || !languages.contains(&locale) {
            "site-default".to_string()
        } else {
            locale
        };
        let dropdown = dropdown_languages(ctx, "locale", "locale", &selected_locale, true)?;
        out.push_str(&format!("\t\t\t\t\t<tr class=\"user-language-wrap\">\n\t\t\t\t\t\t<th scope=\"row\">\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t<label for=\"locale\">Language<span class=\"dashicons dashicons-translation\" aria-hidden=\"true\"></span></label>\n\t\t\t\t\t\t</th>\n\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t{dropdown}\t\t\t\t\t\t</td>\n\t\t\t\t\t</tr>\n\t\t\t\t\t"));
    }
    out.push_str("\n\t\t\t\t\t\n\t\t\t\t</table>\n\t\t\t\t\n\t\t\t\t<h2>Name</h2>\n\n\t\t\t\t<table class=\"form-table\" role=\"presentation\">\n\t\t\t\t\t<tr class=\"user-user-login-wrap\">\n\t\t\t\t\t\t<th><label for=\"user_login\">Username</label></th>\n\t\t\t\t\t\t<td><input type=\"text\" name=\"user_login\" id=\"user_login\" value=\"");
    let login = user.edit(ctx, "user_login")?;
    out.push_str(&esc_attr(ctx, login.as_bytes())?);
    out.push_str("\" readonly=\"readonly\" class=\"regular-text ltr\" /> <span class=\"description\">Usernames cannot be changed.</span></td>\n\t\t\t\t\t</tr>\n\n\t\t\t\t\t");
    out.push_str(&role_row(ctx, admin, user, own)?);
    out.push_str("\n\t\t\t\t\t\n\t\t\t\t\t");
    let first = user.edit(ctx, "first_name")?;
    let last = user.edit(ctx, "last_name")?;
    let nickname = user.edit(ctx, "nickname")?;
    let display = user.edit(ctx, "display_name")?;
    for (class, label, name, value, complete) in [
        (
            "first-name",
            "First Name",
            "first_name",
            &first,
            "given-name",
        ),
        ("last-name", "Last Name", "last_name", &last, "family-name"),
        (
            "nickname",
            "Nickname <span class=\"description\">(required)</span>",
            "nickname",
            &nickname,
            "nickname",
        ),
    ] {
        let value = esc_attr(ctx, value.as_bytes())?;
        let autocomplete = if own {
            format!(" autocomplete=\"{complete}\"")
        } else {
            String::new()
        };
        out.push_str(&format!("<tr class=\"user-{class}-wrap\">\n\t\t\t\t\t\t<th><label for=\"{name}\">{label}</label></th>\n\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t\t\t\t\t\t\t<input type=\"text\" name=\"{name}\" id=\"{name}\" value=\"{value}\"{autocomplete} class=\"regular-text\" />\n\t\t\t\t\t\t\t\t\t\t\t\t</td>\n\t\t\t\t\t</tr>\n\n\t\t\t\t\t"));
    }
    // The display name choices.
    let mut public: Vec<(&str, String)> = vec![
        ("display_nickname", nickname.clone()),
        ("display_username", login.clone()),
    ];
    if !first.is_empty() && first != "0" {
        public.push(("display_firstname", first.clone()));
    }
    if !last.is_empty() && last != "0" {
        public.push(("display_lastname", last.clone()));
    }
    if !first.is_empty() && first != "0" && !last.is_empty() && last != "0" {
        public.push(("display_firstlast", format!("{first} {last}")));
        public.push(("display_lastfirst", format!("{last} {first}")));
    }
    if !public.iter().any(|(_, v)| *v == display) {
        public.insert(0, ("display_displayname", display.clone()));
    }
    // array_map( 'trim' ), then array_unique() keeping first occurrences.
    let mut items: Vec<String> = Vec::new();
    for (_, v) in public {
        let v = v
            .trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\0' | '\x0B'))
            .to_string();
        if !items.contains(&v) {
            items.push(v);
        }
    }
    out.push_str("<tr class=\"user-display-name-wrap\">\n\t\t\t\t\t\t<th>\n\t\t\t\t\t\t\t<label for=\"display_name\">Display name publicly as</label>\n\t\t\t\t\t\t</th>\n\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t<select name=\"display_name\" id=\"display_name\">\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t");
    for item in items {
        let escaped = esc_html(ctx, item.as_bytes())?;
        out.push_str(&format!(
            "<option {}>{escaped}</option>\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t",
            selected(display.as_bytes(), item.as_bytes())
        ));
    }
    out.push_str("\t\t\t\t\t\t\t</select>\n\t\t\t\t\t\t</td>\n\t\t\t\t\t</tr>\n\t\t\t\t</table>\n\n\t\t\t\t<h2>Contact Info</h2>\n\n\t\t\t\t<table class=\"form-table\" role=\"presentation\">\n\t\t\t\t\t<tr class=\"user-email-wrap\">\n\t\t\t\t\t\t<th><label for=\"email\">Email <span class=\"description\">(required)</span></label></th>\n\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t<input type=\"email\" name=\"email\" id=\"email\"");
    if is_current_user {
        out.push_str(" aria-describedby=\"email-description\"");
    }
    out.push_str(" value=\"");
    let email = user.edit(ctx, "user_email")?;
    out.push_str(&esc_attr(ctx, email.as_bytes())?);
    if !is_current_user {
        out.push_str("\" class=\"regular-text ltr\" />\n\t\t\t\t\t\t\t\n\t\t\t\t\t\t\t");
    } else {
        out.push_str("\" autocomplete=\"email\" class=\"regular-text ltr\" />\n\t\t\t\t\t\t\t\t<p class=\"description\" id=\"email-description\">\n\t\t\t\t\t\t\t\t\tIf you change this, an email will be sent at your new address to confirm it. <strong>The new address will not become active until confirmed.</strong>\t\t\t\t\t\t\t\t</p>\n\t\t\t\t\t\t\t\n\t\t\t\t\t\t\t");
    }
    if is_current_user {
        let notice = pending_email_notice(ctx, user_id, email.as_bytes())?;
        out.push_str(&notice);
    }
    out.push_str("\t\t\t\t\t\t</td>\n\t\t\t\t\t</tr>\n\n\t\t\t\t\t<tr class=\"user-url-wrap\">\n\t\t\t\t\t\t<th><label for=\"url\">Website</label></th>\n\t\t\t\t\t\t<td><input type=\"url\" name=\"url\" id=\"url\" value=\"");
    let url = user.edit(ctx, "user_url")?;
    out.push_str(&esc_attr(ctx, url.as_bytes())?);
    out.push_str("\" class=\"regular-text code\" /></td>\n\t\t\t\t\t</tr>\n\n\t\t\t\t\t\t\t\t\t</table>\n\n\t\t\t\t<h2>");
    out.push_str(if own {
        "About Yourself"
    } else {
        "About the user"
    });
    out.push_str("</h2>\n\n\t\t\t\t<table class=\"form-table\" role=\"presentation\">\n\t\t\t\t\t<tr class=\"user-description-wrap\">\n\t\t\t\t\t\t<th><label for=\"description\">Biographical Info</label></th>\n\t\t\t\t\t\t<td><textarea name=\"description\" id=\"description\" rows=\"5\" cols=\"30\">");
    out.push_str(&user.edit(ctx, "description")?);
    out.push_str("</textarea>\n\t\t\t\t\t\t<p class=\"description\">Share a little biographical information to fill out your profile. This may be shown publicly.</p></td>\n\t\t\t\t\t</tr>\n\n\t\t\t\t\t");
    if option(ctx, "show_avatars")?.to_bool() {
        let avatar = wprs_theme::comments::get_user_avatar(ctx, uid, 96, b"", b"")
            .map_err(|e| e.to_string())?;
        out.push_str(&format!("\t\t\t\t\t\t<tr class=\"user-profile-picture\">\n\t\t\t\t\t\t\t<th>Profile Picture</th>\n\t\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t\t{}\t\t\t\t\t\t\t\t<p class=\"description\">\n\t\t\t\t\t\t\t\t\t{}\t\t\t\t\t\t\t\t</p>\n\t\t\t\t\t\t\t</td>\n\t\t\t\t\t\t</tr>\n\t\t\t\t\t", lossy(&avatar), if own { "<a href=\"https://gravatar.com/\">You can change your profile picture on Gravatar</a>." } else { "" }));
    }
    let pw = wprs_auth::pluggable::generate_password_special(24).map_err(|e| e.to_string())?;
    let pw = esc_attr(ctx, pw.as_bytes())?;
    let pass2_desc = if own {
        "Type your new password again."
    } else {
        "Type the new password again."
    };
    out.push_str(&format!("\t\t\t\t\t\t\t\t\t\t\t\t\t</table>\n\n\t\t\t\t\t\t<h2>Account Management</h2>\n\n\t\t\t\t\t\t<table class=\"form-table\" role=\"presentation\">\n\t\t\t\t\t\t\t<tr id=\"password\" class=\"user-pass1-wrap\">\n\t\t\t\t\t\t\t\t<th><label for=\"pass1\">New Password</label></th>\n\t\t\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t\t\t<input type=\"hidden\" value=\" \" /><!-- #24364 workaround -->\n\t\t\t\t\t\t\t\t\t<button type=\"button\" class=\"button wp-generate-pw hide-if-no-js\" aria-expanded=\"false\">Set New Password</button>\n\t\t\t\t\t\t\t\t\t<div class=\"wp-pwd hide-if-js\">\n\t\t\t\t\t\t\t\t\t\t<div class=\"password-input-wrapper\">\n\t\t\t\t\t\t\t\t\t\t\t<input type=\"password\" name=\"pass1\" id=\"pass1\" class=\"regular-text ltr\" value=\"\" autocomplete=\"new-password\" spellcheck=\"false\" data-pw=\"{pw}\" aria-describedby=\"pass-strength-result\" />\n\t\t\t\t\t\t\t\t\t\t\t<div style=\"display:none\" id=\"pass-strength-result\" aria-live=\"polite\"></div>\n\t\t\t\t\t\t\t\t\t\t</div>\n\t\t\t\t\t\t\t\t\t\t<button type=\"button\" class=\"button wp-hide-pw user-new-password-toggle hide-if-no-js\" data-toggle=\"0\" aria-label=\"Hide password\">\n\t\t\t\t\t\t\t\t\t\t\t<span class=\"dashicons dashicons-hidden\" aria-hidden=\"true\"></span>\n\t\t\t\t\t\t\t\t\t\t\t<span class=\"text\">Hide</span>\n\t\t\t\t\t\t\t\t\t\t</button>\n\t\t\t\t\t\t\t\t\t\t<button type=\"button\" class=\"button wp-cancel-pw hide-if-no-js\" data-toggle=\"0\" aria-label=\"Cancel password change\">\n\t\t\t\t\t\t\t\t\t\t\t<span class=\"dashicons dashicons-no\" aria-hidden=\"true\"></span>\n\t\t\t\t\t\t\t\t\t\t\t<span class=\"text\">Cancel</span>\n\t\t\t\t\t\t\t\t\t\t</button>\n\t\t\t\t\t\t\t\t\t</div>\n\t\t\t\t\t\t\t\t</td>\n\t\t\t\t\t\t\t</tr>\n\t\t\t\t\t\t\t<tr class=\"user-pass2-wrap hide-if-js\">\n\t\t\t\t\t\t\t\t<th scope=\"row\"><label for=\"pass2\">Repeat New Password</label></th>\n\t\t\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t\t<input type=\"password\" name=\"pass2\" id=\"pass2\" class=\"regular-text\" value=\"\" autocomplete=\"new-password\" spellcheck=\"false\" aria-describedby=\"pass2-desc\" />\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t<p class=\"description\" id=\"pass2-desc\">{pass2_desc}</p>\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t</td>\n\t\t\t\t\t\t\t</tr>\n\t\t\t\t\t\t\t<tr class=\"pw-weak\">\n\t\t\t\t\t\t\t\t<th>Confirm Password</th>\n\t\t\t\t\t\t\t\t<td>\n\t\t\t\t\t\t\t\t\t<label>\n\t\t\t\t\t\t\t\t\t\t<input type=\"checkbox\" name=\"pw_weak\" class=\"pw-checkbox\" />\n\t\t\t\t\t\t\t\t\t\t<span id=\"pw-weak-text-label\">Confirm use of weak password</span>\n\t\t\t\t\t\t\t\t\t</label>\n\t\t\t\t\t\t\t\t</td>\n\t\t\t\t\t\t\t</tr>\n\t\t\t\t\t\t\t\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t"));
    if !own {
        out.push_str(&reset_link_row(ctx, user)?);
    }
    out.push_str("\n\t\t\t\t\t\t\t");
    let sessions = session_count(ctx, user_id)?;
    match sessions {
        _ if !own => {
            if sessions > 0 {
                let name = user.edit(ctx, "display_name")?;
    let name = esc_html(ctx, name.as_bytes())?;
                out.push_str(&format!("{}<tr class=\"user-sessions-wrap hide-if-no-js\">\n{}<th>Sessions</th>\n{}<td>\n{}<p><button type=\"button\" class=\"button\" id=\"destroy-sessions\">Log Out Everywhere</button></p>\n{}<p class=\"description\">\n{}Log {name} out of all locations.{}</p>\n{}</td>\n{}</tr>\n{}", T8, T9, T9, T10, T10, T11, T10, T9, T8, T7));
            }
        }
        1 => out.push_str("\t\t\t\t\t\t\t\t<tr class=\"user-sessions-wrap hide-if-no-js\">\n\t\t\t\t\t\t\t\t\t<th>Sessions</th>\n\t\t\t\t\t\t\t\t\t<td aria-live=\"assertive\">\n\t\t\t\t\t\t\t\t\t\t<div class=\"destroy-sessions\"><button type=\"button\" disabled class=\"button\">Log Out Everywhere Else</button></div>\n\t\t\t\t\t\t\t\t\t\t<p class=\"description\">\n\t\t\t\t\t\t\t\t\t\t\tYou are only logged in at this location.\t\t\t\t\t\t\t\t\t\t</p>\n\t\t\t\t\t\t\t\t\t</td>\n\t\t\t\t\t\t\t\t</tr>\n\t\t\t\t\t\t\t"),
        n if n > 1 => out.push_str("\t\t\t\t\t\t\t\t<tr class=\"user-sessions-wrap hide-if-no-js\">\n\t\t\t\t\t\t\t\t\t<th>Sessions</th>\n\t\t\t\t\t\t\t\t\t<td aria-live=\"assertive\">\n\t\t\t\t\t\t\t\t\t\t<div class=\"destroy-sessions\"><button type=\"button\" class=\"button\" id=\"destroy-sessions\">Log Out Everywhere Else</button></div>\n\t\t\t\t\t\t\t\t\t\t<p class=\"description\">\n\t\t\t\t\t\t\t\t\t\t\tDid you lose your phone or leave your account logged in at a public computer? You can log out everywhere else, and stay logged in here.\t\t\t\t\t\t\t\t\t\t</p>\n\t\t\t\t\t\t\t\t\t</td>\n\t\t\t\t\t\t\t\t</tr>\n\t\t\t\t\t\t\t"),
        _ => (),
    }
    let app_pw_templates = if application_passwords_available(ctx)? {
        let (section, templates) = render_application_passwords_section(ctx, user_id)?;
        out.push_str(&section);
        templates
    } else {
        out.push_str("\t\t\t\t\t\t</table>\n\n\t\t\t\t\t\t\t\t\t\t\t<div class=\"application-passwords hide-if-no-js\" id=\"application-passwords-section\">\n\t\t\t\t\t\t\t<h2>Application Passwords</h2>\n\t\t\t\t\t\t\t<p>Application passwords allow authentication via non-interactive systems, such as XML-RPC or the REST API, without providing your actual password. Application passwords can be easily revoked. They cannot be used for traditional logins to your website.</p>\n\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t<p>The application password feature requires HTTPS, which is not enabled on this site.</p>\n\t\t\t\t\t\t\t\t<p>\n\t\t\t\t\t\t\t\t\tIf this is a development website, you can <a href=\"https://wprs.dev/\">set the environment type accordingly</a> to enable application passwords.\t\t\t\t\t\t\t\t</p>\n\t\t\t\t\t\t\t\t\t\t\t\t\t</div>\n\t\t\t\t\t\n\t\t\t\t\t\n\t\t\t\t\t\n\t\t\t\t");
        String::new()
    };
    // Additional Capabilities: capabilities that are not registered roles.
    let caps = user_meta(ctx, user_id, &format!("{}capabilities", ctx.table_prefix()))?;
    if let Some(Value::Array(caps)) = caps {
        let p = ctx.table_prefix();
        let stored_roles = option(ctx, &format!("{p}user_roles"))?;
        let mut known_roles: Vec<String> = vec![
            "administrator".into(),
            "editor".into(),
            "author".into(),
            "contributor".into(),
            "subscriber".into(),
        ];
        if let Value::Array(r) = stored_roles {
            for (k, _) in r.iter() {
                let name = key_text(k);
                if !known_roles.contains(&name) {
                    known_roles.push(name);
                }
            }
        }
        let mut extra_caps: Vec<String> = Vec::new();
        for (k, v) in caps.iter() {
            let cap = key_text(k);
            if !known_roles.contains(&cap) {
                let escaped = esc_html(ctx, cap.as_bytes())?;
                if v.to_bool() {
                    extra_caps.push(escaped);
                } else {
                    extra_caps.push(format!("Denied: {escaped}"));
                }
            }
        }
        if !extra_caps.is_empty() {
            let list = extra_caps.join(", ");
            out.push_str(&format!(
                "\n\t\t\t\t\t<h2>Additional Capabilities</h2>\n\t\t\t\t\t<table class=\"form-table\" role=\"presentation\">\n\t\t\t\t\t\t<tr class=\"user-capabilities-wrap\">\n\t\t\t\t\t\t\t<th scope=\"row\">Capabilities</th>\n\t\t\t\t\t\t\t<td>{list}</td>\n\t\t\t\t\t\t</tr>\n\t\t\t\t\t</table>\n"
            ));
        }
    }
    if !ctx.plugin_extensions.meta_boxes.is_empty() {
        let mb_user = wprs_sdk::MetaBoxPost {
            id: user_id as i64,
            post_type: "user".into(),
            post_status: if own { "profile" } else { "edit" }.into(),
            post_title: user.edit(ctx, "display_name").unwrap_or_default(),
            page_template: String::new(),
        };
        let boxes = ctx.plugin_extensions.meta_boxes_for("user");
        for mb in boxes {
            let rendered = (mb.render)(ctx, &mb_user);
            if !rendered.is_empty() {
                out.push_str(&rendered);
            }
        }
    }
    let submit = if own { "Update Profile" } else { "Update User" };
    out.push_str(&format!("\n\t\t\t\t<input type=\"hidden\" name=\"action\" value=\"update\" />\n\t\t\t\t<input type=\"hidden\" name=\"user_id\" id=\"user_id\" value=\"{user_id}\" />\n\n\t\t\t\t<p class=\"submit\"><input type=\"submit\" name=\"submit\" id=\"submit\" class=\"button button-primary\" value=\"{submit}\"  /></p>\n\t\t\t</form>\n\t\t</div>\n\t\t"));
    out.push_str("<script>\n\tif (window.location.hash == '#password') {\n\t\tdocument.getElementById('pass1').focus();\n\t}\n</script>\n\n<script>\n\tjQuery( function( $ ) {\n\t\tvar languageSelect = $( '#locale' );\n\t\t$( 'form' ).on( 'submit', function() {\n\t\t\t/*\n\t\t\t * Don't show a spinner for English and installed languages,\n\t\t\t * as there is nothing to download.\n\t\t\t */\n\t\t\tif ( ! languageSelect.find( 'option:selected' ).data( 'installed' ) ) {\n\t\t\t\t$( '#submit', this ).after( '<span class=\"spinner language-install-spinner is-active\" />' );\n\t\t\t}\n\t\t});\n\t} );\n</script>\n\n");
    out.push_str(&app_pw_templates);
    Ok(out)
}

const T7: &str = "\t\t\t\t\t\t\t";
const T8: &str = "\t\t\t\t\t\t\t\t";
const T9: &str = "\t\t\t\t\t\t\t\t\t";
const T10: &str = "\t\t\t\t\t\t\t\t\t\t";
const T11: &str = "\t\t\t\t\t\t\t\t\t\t\t";
const T12: &str = "\t\t\t\t\t\t\t\t\t\t\t\t";

/// The Role row (`! IS_PROFILE_PAGE && current_user_can( 'promote_user' )`)
/// with its trailing endif line, or nothing.
fn role_row(ctx: &mut Ctx, admin: &mut Admin, user: &EditUser, own: bool) -> Result<String> {
    if own {
        return Ok(String::new());
    }
    let id = i64::try_from(user.id).map_err(|_| "user IDs past i64")?;
    if !wprs_auth::capabilities::current_user_can(ctx, b"promote_user", &[Value::Int(id)])
        .map_err(|e| e.to_string())?
    {
        return Ok(String::new());
    }
    let _ = admin;
    // array_intersect( array_values( $profile_user->roles ), array_keys(
    // get_editable_roles() ) ), then reset().
    let editable = super::users::editable_roles(ctx)?;
    let roles = super::users::user_role_names(ctx, id)?;
    let user_role = roles
        .into_iter()
        .find(|role| editable.iter().any(|(name, _, _)| name == role));
    let options = super::users::dropdown_roles(ctx, user_role.as_deref().unwrap_or(""))?;
    let none = if user_role.is_some() {
        "<option value=\"\">&mdash; No role for this site &mdash;</option>"
    } else {
        "<option value=\"\" selected=\"selected\">&mdash; No role for this site &mdash;</option>"
    };
    Ok(format!(
        "{}<tr class=\"user-role-wrap\">\n{T7}<th><label for=\"role\">Role</label></th>\n{T7}<td>\n{T8}<select name=\"role\" id=\"role\">\n{T9}{options}{none}{T7}</select>\n{T7}</td>\n{}</tr>\n{}",
        "\t".repeat(6),
        "\t".repeat(6),
        "\t".repeat(5),
    ))
}

/// The Password Reset row of `! IS_PROFILE_PAGE && true ===
/// wp_is_password_reset_allowed_for_user()`, with its endif line.
fn reset_link_row(ctx: &mut Ctx, user: &EditUser) -> Result<String> {
    // Single site: only the allow_password_reset filter decides.
    require_unhooked(ctx, "allow_password_reset")?;
    let name = user.edit(ctx, "display_name")?;
    let name = esc_html(ctx, name.as_bytes())?;
    Ok(format!(
        "{T8}<tr class=\"user-generate-reset-link-wrap hide-if-no-js\">\n{T9}<th>Password Reset</th>\n{T9}<td>\n{T10}<div class=\"generate-reset-link\">\n{T11}<button type=\"button\" class=\"button button-secondary\" id=\"generate-reset-link\">\n{T12}Send Reset Link{T11}</button>\n{T10}</div>\n{T10}<p class=\"description\">\n{T11}Send {name} a link to reset their password. This will not change their password, nor will it force a change.{T10}</p>\n{T9}</td>\n{T8}</tr>\n{T7}"
    ))
}

/// user-edit.php's pending email change notice for the current user's
/// profile: wp_admin_notice() of "There is a pending change of your email
/// to <code>...</code>." and its Cancel (dismiss) link, when the stored
/// _new_email differs from the current address.
fn pending_email_notice(ctx: &mut Ctx, user_id: u64, current_email: &[u8]) -> Result<String> {
    let Some(Value::Array(pending)) = user_meta(ctx, user_id, "_new_email")? else {
        return Ok(String::new());
    };
    let Some(Value::String(newemail)) =
        pending.get(&Key::from_bytes(b"newemail".to_vec())).cloned()
    else {
        return Ok(String::new());
    };
    if newemail == current_email {
        return Ok(String::new());
    }
    for hook in [
        "wp_admin_notice_args",
        "wp_admin_notice_markup",
        "wp_admin_notice",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let shown = esc_html(ctx, &newemail)?;
    let action = format!("dismiss-{user_id}_new_email");
    let nonce = nonce(ctx, &action)?;
    let url = crate::login::admin_url(
        ctx,
        &format!("profile.php?dismiss={user_id}_new_email"),
        "admin",
    )?;
    // wp_nonce_url(): add_query_arg( '_wpnonce', ... ) then esc_html().
    let url = [url.as_slice(), b"&_wpnonce=", nonce.as_bytes()].concat();
    let url = esc_html(ctx, &url)?;
    let url = esc_url(ctx, url.as_bytes())?;
    Ok(format!(
        "<div class=\"notice updated inline\"><p>There is a pending change of your email to <code>{shown}</code>. <a href=\"{url}\">Cancel</a></p></div>"
    ))
}
