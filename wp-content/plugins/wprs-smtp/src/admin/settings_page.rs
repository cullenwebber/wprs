//! WP Mail SMTP › Settings (`admin.php?page=wp-mail-smtp`): General (From,
//! mailer picker and mailer settings, Backup Connection), Email Log, Email
//! Controls, Smart Routing and Misc tabs, plus the OAuth redirect handler.

use super::{
    NONCE_SETTINGS, PAGE_SETTINGS, PAGE_TOOLS, STYLE, arr_str, esc, heading, logos, nav_tabs,
    nonce_failure, nonce_field, notice, page_url, post_array, post_path, verify_nonce,
};
use crate::mailers::defs::{FieldKind, MAILERS, MailerDef, mailer_def, normalize_slug};
use crate::mailers::oauth;
use crate::routing::{self, Condition, OPERATORS, PROPERTIES, Route};
use crate::settings::{self, EMAIL_CONTROLS, Settings};
use crate::tasks::RETENTION_PERIODS;
use serde_json::Value as Json;
use wprs_php::Value;
use wprs_sdk::{AdminPageRequest, AdminPageResponse, PluginHost};

const TABS: &[(&str, &str)] = &[
    ("general", "General"),
    ("logs", "Email Log"),
    ("control", "Email Controls"),
    ("routing", "Smart Routing"),
    ("misc", "Misc"),
];

const ROUTE_GROUPS: usize = 3;
const GROUP_CONDITIONS: usize = 3;

/// Dispatch GET/POST for the settings screen.
pub fn handle<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    let tab = req
        .param_str("tab")
        .filter(|t| TABS.iter().any(|(s, _)| s == t) || t == "auth")
        .unwrap_or_else(|| "general".into());
    if tab == "auth" {
        return oauth_callback(cx, req);
    }
    if req.is_post() {
        if !verify_nonce(cx, req, NONCE_SETTINGS) {
            return nonce_failure();
        }
        let action_raw = req.post_str("wpms_action").unwrap_or_else(|| "save".into());
        let (action, action_mailer) = action_raw
            .split_once(':')
            .map(|(a, m)| (a.to_owned(), normalize_slug(m).to_owned()))
            .unwrap_or((action_raw.clone(), String::new()));
        let mut stored = settings::load_stored(cx);
        if let Err(message) = apply_tab(cx, req, &tab, &mut stored) {
            return AdminPageResponse::Html(render(cx, &tab, None, Some(&message)));
        }
        if let Err(message) = settings::save(cx, &stored) {
            return AdminPageResponse::Html(render(cx, &tab, None, Some(&message)));
        }
        match action.as_str() {
            "oauth_connect" => {
                let slug = action_mailer;
                let Some(p) = oauth::provider(&slug) else {
                    return redirect(cx, &tab, "saved");
                };
                let current = settings::load(cx);
                let client_id = current.str(&slug, "client_id");
                if client_id.is_empty()
                    || settings::secret(cx, &current, &slug, "client_secret").is_empty()
                {
                    return AdminPageResponse::Html(render(
                        cx,
                        &tab,
                        None,
                        Some("Enter and save the client ID and client secret before connecting."),
                    ));
                }
                let state = format!(
                    "{slug}:{}",
                    cx.host_create_nonce(&format!("wp-mail-smtp-oauth-{slug}"))
                );
                let redirect_uri = oauth::redirect_uri(cx);
                return AdminPageResponse::Redirect(oauth::authorize_url(
                    p,
                    &client_id,
                    &redirect_uri,
                    &state,
                ));
            }
            "oauth_disconnect" => {
                let slug = action_mailer;
                if oauth::provider(&slug).is_some() {
                    let _ = oauth::disconnect(cx, &slug);
                }
                return redirect(cx, &tab, "disconnected");
            }
            _ => {}
        }
        return redirect(cx, &tab, "saved");
    }
    let message = match req.get_str("message").as_deref() {
        Some("saved") => Some("Settings were successfully saved."),
        Some("disconnected") => Some("The OAuth connection was removed."),
        Some("connected") => Some("Your account was connected. You can now send emails."),
        _ => None,
    };
    let error = req.get_str("error");
    AdminPageResponse::Html(render(cx, &tab, message, error.as_deref()))
}

fn redirect<C: PluginHost>(cx: &mut C, tab: &str, message: &str) -> AdminPageResponse {
    AdminPageResponse::Redirect(cx.host_admin_url(&page_url(
        PAGE_SETTINGS,
        &format!("tab={tab}&message={message}"),
    )))
}

fn oauth_callback<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    let state = req.get_str("state").unwrap_or_default();
    let (slug, nonce) = state.split_once(':').unwrap_or(("", ""));
    let slug = normalize_slug(slug).to_owned();
    if oauth::provider(&slug).is_none()
        || !cx.host_verify_nonce(nonce, &format!("wp-mail-smtp-oauth-{slug}"))
    {
        return nonce_failure();
    }
    if let Some(error) = req.get_str("error") {
        let desc = req.get_str("error_description").unwrap_or_default();
        let msg = format!("Authorization was not granted: {error} {desc}");
        return AdminPageResponse::Redirect(cx.host_admin_url(&page_url(
            PAGE_SETTINGS,
            &format!(
                "tab=general&error={}",
                crate::mailers::api::urlencode(msg.trim())
            ),
        )));
    }
    let code = req.get_str("code").unwrap_or_default();
    match oauth::connect(cx, &slug, &code) {
        Ok(_) => redirect(cx, "general", "connected"),
        Err(e) => AdminPageResponse::Redirect(cx.host_admin_url(&page_url(
            PAGE_SETTINGS,
            &format!("tab=general&error={}", crate::mailers::api::urlencode(&e)),
        ))),
    }
}

fn checkbox(req: &AdminPageRequest, group: &str, key: &str) -> bool {
    post_path(req, &["wp-mail-smtp", group, key])
        .is_some_and(|v| settings::json_truthy(&Json::String(v)))
}

fn text(req: &AdminPageRequest, group: &str, key: &str) -> Option<String> {
    post_path(req, &["wp-mail-smtp", group, key]).map(|v| v.trim().to_owned())
}

fn retention(value: Option<String>) -> i64 {
    let v = value.and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    if RETENTION_PERIODS.iter().any(|(s, _)| *s == v) {
        v
    } else {
        0
    }
}

/// Apply a tab's submitted fields to `stored`.
fn apply_tab<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    tab: &str,
    stored: &mut Settings,
) -> Result<(), String> {
    let pinned = |cx: &mut C, group: &str, key: &str| settings::is_constant_defined(cx, group, key);
    match tab {
        "general" => {
            if !pinned(cx, "mail", "from_email") {
                let email = text(req, "mail", "from_email").unwrap_or_default();
                if !email.is_empty()
                    && (!email.contains('@') || email.contains(char::is_whitespace))
                {
                    return Err("Please enter a valid From Email address.".into());
                }
                stored.set("mail", "from_email", Json::String(email));
            }
            if !pinned(cx, "mail", "from_name") {
                stored.set(
                    "mail",
                    "from_name",
                    Json::String(text(req, "mail", "from_name").unwrap_or_default()),
                );
            }
            for key in ["from_email_force", "from_name_force", "return_path"] {
                if !pinned(cx, "mail", key) {
                    stored.set("mail", key, Json::Bool(checkbox(req, "mail", key)));
                }
            }
            if !pinned(cx, "mail", "mailer") {
                let mailer =
                    normalize_slug(&text(req, "mail", "mailer").unwrap_or_default()).to_owned();
                if mailer_def(&mailer).is_none() {
                    return Err("Please choose a valid mailer.".into());
                }
                stored.set("mail", "mailer", Json::String(mailer));
            }
            for def in MAILERS {
                apply_mailer_fields(cx, req, def, stored);
            }
            settings::validate_mailer_endpoints(stored)?;
            let backup =
                normalize_slug(&text(req, "backup_connection", "mailer").unwrap_or_default())
                    .to_owned();
            let backup = if text(req, "backup_connection", "mailer")
                .unwrap_or_default()
                .is_empty()
                || mailer_def(&backup).is_none()
            {
                String::new()
            } else {
                backup
            };
            stored.set("backup_connection", "mailer", Json::String(backup));
        }
        "logs" => {
            for key in ["enabled", "log_email_content"] {
                if !pinned(cx, "logs", key) {
                    stored.set("logs", key, Json::Bool(checkbox(req, "logs", key)));
                }
            }
            if !pinned(cx, "logs", "retention_period") {
                stored.set(
                    "logs",
                    "retention_period",
                    Json::from(retention(text(req, "logs", "retention_period"))),
                );
            }
        }
        "control" => {
            for (_, items) in EMAIL_CONTROLS {
                for (key, _, _) in *items {
                    // Checked = the email is sent; stored flags are "disable" switches.
                    let enabled = post_path(req, &["wpms_control_enabled", key]).is_some();
                    stored.set("control", key, Json::Bool(!enabled));
                }
            }
        }
        "routing" => {
            stored.set(
                "smart_routing",
                "enabled",
                Json::Bool(checkbox(req, "smart_routing", "enabled")),
            );
            routing::set_routes(stored, &parse_routes(req));
        }
        "misc" => {
            if !pinned(cx, "general", "do_not_send") {
                stored.set(
                    "general",
                    "do_not_send",
                    Json::Bool(checkbox(req, "general", "do_not_send")),
                );
            }
            if !pinned(cx, "general", "summary_report_email_disabled") {
                stored.set(
                    "general",
                    "summary_report_email_disabled",
                    Json::Bool(checkbox(req, "general", "summary_report_email_disabled")),
                );
            }
            stored.set(
                "general",
                "uninstall",
                Json::Bool(checkbox(req, "general", "uninstall")),
            );
            stored.set(
                "debug_events",
                "email_debug",
                Json::Bool(checkbox(req, "debug_events", "email_debug")),
            );
            stored.set(
                "debug_events",
                "retention_period",
                Json::from(retention(text(req, "debug_events", "retention_period"))),
            );
        }
        _ => {}
    }
    Ok(())
}

fn apply_mailer_fields<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    def: &MailerDef,
    stored: &mut Settings,
) {
    for f in def.fields {
        if f.kind == FieldKind::Hidden || settings::is_constant_defined(cx, def.slug, f.key) {
            continue;
        }
        let raw = text(req, def.slug, f.key);
        let value = match f.kind {
            FieldKind::Checkbox => {
                Json::Bool(raw.is_some_and(|v| settings::json_truthy(&Json::String(v))))
            }
            FieldKind::Number => Json::from(
                raw.and_then(|v| v.parse::<i64>().ok())
                    .unwrap_or_else(|| f.default.parse().unwrap_or(0))
                    .clamp(0, 65_535),
            ),
            FieldKind::Select(options) => {
                let v = raw.unwrap_or_default();
                if options.iter().any(|(o, _)| *o == v) {
                    Json::String(v)
                } else {
                    Json::String(f.default.into())
                }
            }
            FieldKind::Password => {
                // Empty submission keeps the saved secret.
                match raw.filter(|v| !v.is_empty()) {
                    Some(v) => Json::String(v),
                    None => continue,
                }
            }
            _ => Json::String(raw.unwrap_or_default()),
        };
        stored.set(def.slug, f.key, value);
    }
}

fn parse_routes(req: &AdminPageRequest) -> Vec<Route> {
    let Some(Value::Array(routes)) = req
        .post
        .get(&wprs_php::Key::from_bytes(b"wpms_routes".to_vec()))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (_, route) in routes.iter() {
        let Value::Array(route) = route else {
            continue;
        };
        if !arr_str(route, "delete").is_empty() {
            continue;
        }
        let mailer = normalize_slug(&arr_str(route, "mailer")).to_owned();
        if mailer_def(&mailer).is_none() {
            continue;
        }
        let mut groups = Vec::new();
        if let Some(groups_arr) = post_array(route, "groups") {
            for (_, group) in groups_arr.iter() {
                let Value::Array(group) = group else {
                    continue;
                };
                let mut conditions = Vec::new();
                for (_, cond) in group.iter() {
                    let Value::Array(cond) = cond else {
                        continue;
                    };
                    let value = arr_str(cond, "value").trim().to_owned();
                    let property = arr_str(cond, "property");
                    let operator = arr_str(cond, "operator");
                    if value.is_empty()
                        || !PROPERTIES.iter().any(|(p, _)| *p == property)
                        || !OPERATORS.iter().any(|(o, _)| *o == operator)
                    {
                        continue;
                    }
                    conditions.push(Condition {
                        property,
                        operator,
                        value,
                    });
                }
                if !conditions.is_empty() {
                    groups.push(conditions);
                }
            }
        }
        if groups.is_empty() {
            continue;
        }
        out.push(Route {
            enabled: !arr_str(route, "enabled").is_empty(),
            mailer,
            groups,
        });
    }
    out
}

fn checked(on: bool) -> &'static str {
    if on { " checked=\"checked\"" } else { "" }
}

fn disabled(on: bool) -> &'static str {
    if on { " disabled=\"disabled\"" } else { "" }
}

fn const_note(constant: Option<&str>, defined: bool) -> String {
    match constant {
        Some(c) if defined => format!(
            "<p class=\"description\">The value of this field was set using a constant (<code>{}</code>) in <code>wp-config.php</code>.</p>",
            esc(c)
        ),
        _ => String::new(),
    }
}

/// Render the settings screen for `tab`.
pub fn render<C: PluginHost>(
    cx: &mut C,
    tab: &str,
    message: Option<&str>,
    error: Option<&str>,
) -> String {
    let current = settings::load(cx);
    let mut out = String::with_capacity(32 * 1024);
    out.push_str(STYLE);
    out.push_str("<div class=\"wrap wp-mail-smtp-wrap\">");
    out.push_str(&heading("WPRS Mail SMTP Settings", ""));
    if let Some(m) = message {
        out.push_str(&notice("success", &esc(m)));
    }
    if let Some(e) = error {
        out.push_str(&notice(
            "error",
            &format!("<strong>Error:</strong> {}", esc(e)),
        ));
    }
    if current.bool("general", "do_not_send") {
        out.push_str(&notice(
            "warning",
            "<strong>Do Not Send</strong> is enabled in the Misc settings: no emails are being sent from this site.",
        ));
    }
    if settings::constants_enabled(cx) {
        out.push_str("<div class=\"notice notice-info\"><p>Some settings are defined by <code>WPMS_*</code> constants in <code>wp-config.php</code> and cannot be changed here.</p></div>");
    }
    out.push_str(&nav_tabs(PAGE_SETTINGS, TABS, tab));
    out.push_str(&format!(
        "<form method=\"post\" action=\"{}\" novalidate=\"novalidate\">",
        esc(&page_url(PAGE_SETTINGS, &format!("tab={tab}")))
    ));
    out.push_str(&nonce_field(cx, NONCE_SETTINGS));
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"tab\" value=\"{}\" />",
        esc(tab)
    ));
    match tab {
        "logs" => out.push_str(&render_logs_tab(cx, &current)),
        "control" => out.push_str(&render_control_tab(&current)),
        "routing" => out.push_str(&render_routing_tab(&current)),
        "misc" => out.push_str(&render_misc_tab(cx, &current)),
        _ => out.push_str(&render_general_tab(cx, &current)),
    }
    out.push_str("<p class=\"submit\"><button type=\"submit\" name=\"wpms_action\" value=\"save\" class=\"button button-primary\">Save Settings</button></p>");
    out.push_str("</form></div>");
    if tab == "general" {
        out.push_str(MAILER_SCRIPT);
    }
    out
}

fn text_row<C: PluginHost>(
    cx: &mut C,
    current: &Settings,
    group: &str,
    key: &str,
    label: &str,
    kind: &str,
    description: &str,
) -> String {
    let id = format!("wp-mail-smtp-setting-{group}-{key}");
    let defined = settings::is_constant_defined(cx, group, key);
    format!(
        "<tr><th scope=\"row\"><label for=\"{id}\">{}</label></th><td><input name=\"wp-mail-smtp[{group}][{key}]\" type=\"{kind}\" id=\"{id}\" value=\"{}\" class=\"regular-text\" spellcheck=\"false\"{} />{}{}</td></tr>",
        esc(label),
        esc(&current.str(group, key)),
        disabled(defined),
        if description.is_empty() {
            String::new()
        } else {
            format!("<p class=\"description\">{description}</p>")
        },
        const_note(settings::constant_name(group, key), defined),
    )
}

fn checkbox_row<C: PluginHost>(
    cx: &mut C,
    current: &Settings,
    group: &str,
    key: &str,
    heading: &str,
    label: &str,
    description: &str,
) -> String {
    let id = format!("wp-mail-smtp-setting-{group}-{key}");
    let defined = settings::is_constant_defined(cx, group, key);
    format!(
        "<tr><th scope=\"row\">{}</th><td><fieldset><legend class=\"screen-reader-text\"><span>{}</span></legend><label for=\"{id}\"><input name=\"wp-mail-smtp[{group}][{key}]\" type=\"checkbox\" id=\"{id}\" value=\"1\"{}{} /> {}</label>{}{}</fieldset></td></tr>",
        esc(heading),
        esc(heading),
        checked(current.bool(group, key)),
        disabled(defined),
        esc(label),
        if description.is_empty() {
            String::new()
        } else {
            format!("<p class=\"description\">{description}</p>")
        },
        const_note(settings::constant_name(group, key), defined),
    )
}

fn retention_select(name: &str, id: &str, value: i64, is_disabled: bool) -> String {
    let mut out = format!(
        "<select name=\"{name}\" id=\"{id}\"{}>",
        disabled(is_disabled)
    );
    for (seconds, label) in RETENTION_PERIODS {
        out.push_str(&format!(
            "<option value=\"{seconds}\"{}>{}</option>",
            if *seconds == value {
                " selected=\"selected\""
            } else {
                ""
            },
            esc(label)
        ));
    }
    out.push_str("</select>");
    out
}

fn mailer_select(name: &str, id: &str, value: &str, none_label: Option<&str>) -> String {
    let mut out = format!("<select name=\"{name}\" id=\"{id}\">");
    if let Some(label) = none_label {
        out.push_str(&format!(
            "<option value=\"\"{}>{}</option>",
            if value.is_empty() {
                " selected=\"selected\""
            } else {
                ""
            },
            esc(label)
        ));
    }
    for def in MAILERS {
        out.push_str(&format!(
            "<option value=\"{}\"{}>{}</option>",
            def.slug,
            if def.slug == value {
                " selected=\"selected\""
            } else {
                ""
            },
            esc(def.title)
        ));
    }
    out.push_str("</select>");
    out
}

fn render_general_tab<C: PluginHost>(cx: &mut C, current: &Settings) -> String {
    let mut out = String::new();
    out.push_str("<h2 class=\"wpms-section-title\">Primary Connection</h2>");
    out.push_str("<table class=\"form-table\" role=\"presentation\"><tbody>");
    out.push_str(&text_row(
        cx,
        current,
        "mail",
        "from_email",
        "From Email",
        "email",
        "The email address that emails are sent from. If you're using an email provider (Gmail, Microsoft 365, etc.) this should be your email address for that account.",
    ));
    out.push_str(&checkbox_row(
        cx,
        current,
        "mail",
        "from_email_force",
        "Force From Email",
        "Force From Email",
        "If checked, the From Email setting above will be used for all emails, ignoring values set by other plugins.",
    ));
    out.push_str(&text_row(
        cx,
        current,
        "mail",
        "from_name",
        "From Name",
        "text",
        "The name that emails are sent from.",
    ));
    out.push_str(&checkbox_row(
        cx,
        current,
        "mail",
        "from_name_force",
        "Force From Name",
        "Force From Name",
        "If checked, the From Name setting above will be used for all emails, ignoring values set by other plugins.",
    ));
    out.push_str(&checkbox_row(
        cx,
        current,
        "mail",
        "return_path",
        "Return Path",
        "Set the return-path to match the From Email",
        "Return Path indicates where non-delivery receipts - or bounce messages - are to be sent. If unchecked, bounce messages may be lost.",
    ));

    // Mailer picker.
    let mailer = current.mailer();
    let mailer_pinned = settings::is_constant_defined(cx, "mail", "mailer");
    out.push_str("<tr><th scope=\"row\">Mailer</th><td><fieldset class=\"wpms-mailer-fieldset\"><legend class=\"screen-reader-text\"><span>Mailer</span></legend><div class=\"wpms-mailers\" role=\"radiogroup\">");
    for def in MAILERS {
        let active = def.slug == mailer;
        let configured =
            def.fields.is_empty() || settings::mailer_configured(cx, current, def.slug);
        out.push_str(&format!(
            "<label class=\"wpms-mailer{}{}\" data-mailer=\"{slug}\" title=\"{desc}\"><input class=\"wpms-mailer-input\" type=\"radio\" name=\"wp-mail-smtp[mail][mailer]\" value=\"{slug}\"{}{} /><span class=\"wpms-mailer-logo\" aria-hidden=\"true\">{}</span><span class=\"wpms-mailer-title\">{}</span>{}<span class=\"wpms-active-label\"><svg viewBox=\"0 0 12 12\" width=\"10\" height=\"10\" fill=\"none\" xmlns=\"http://www.w3.org/2000/svg\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M2.2 6.3L4.8 8.9L9.8 3.4\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>Active</span></label>",
            if mailer_pinned { " is-disabled" } else { "" },
            if active { " is-active" } else { "" },
            checked(active),
            disabled(mailer_pinned),
            logos::mailer_logo_svg(def.slug),
            esc(def.title),
            if !configured {
                "<span class=\"wpms-mailer-status\">Not configured</span>"
            } else {
                ""
            },
            slug = def.slug,
            desc = esc(def.description),
        ));
    }
    out.push_str("</div>");
    out.push_str(&const_note(Some("WPMS_MAILER"), mailer_pinned));
    out.push_str("</fieldset></td></tr></tbody></table>");

    // Mailer configuration sections.
    for def in MAILERS {
        out.push_str(&format!(
            "<div class=\"wpms-mailer-config\" data-mailer=\"{}\"{}>",
            def.slug,
            if def.slug == mailer { "" } else { " hidden" }
        ));
        out.push_str(&format!(
            "<h2 class=\"wpms-section-title wpms-mailer-heading\"><span class=\"wpms-mailer-heading-icon\" aria-hidden=\"true\">{}</span><span>{}</span></h2><p class=\"wpms-section-desc\">{}</p>",
            logos::mailer_logo_svg(def.slug),
            esc(def.title),
            esc(def.description)
        ));
        if def.slug == "mail" {
            out.push_str("<p class=\"description\">You currently have the <strong>Default (none)</strong> mailer selected, which uses the server's <code>[mail]</code> transport. We recommend choosing an email provider or SMTP server for reliable delivery.</p>");
        }
        let visible: Vec<_> = def
            .fields
            .iter()
            .filter(|f| f.kind != FieldKind::Hidden)
            .collect();
        if !visible.is_empty() {
            out.push_str("<table class=\"form-table\" role=\"presentation\"><tbody>");
            for f in visible {
                out.push_str(&mailer_field_row(cx, current, def, f));
            }
            if def.oauth {
                out.push_str(&oauth_rows(cx, current, def));
            }
            out.push_str("</tbody></table>");
        }
        out.push_str("</div>");
    }

    out.push_str("<h2 class=\"wpms-section-title\">Backup Connection</h2>");
    out.push_str("<p class=\"wpms-section-desc\">If the primary connection fails, the email is retried once with the backup connection. Configure the backup mailer's settings above first.</p>");
    out.push_str("<table class=\"form-table\" role=\"presentation\"><tbody><tr><th scope=\"row\"><label for=\"wp-mail-smtp-setting-backup\">Backup Connection</label></th><td>");
    out.push_str(&mailer_select(
        "wp-mail-smtp[backup_connection][mailer]",
        "wp-mail-smtp-setting-backup",
        &current.str("backup_connection", "mailer"),
        Some("None"),
    ));
    out.push_str("<p class=\"description\">Choose a different mailer than the primary connection.</p></td></tr></tbody></table>");
    out.push_str(&format!(
        "<p>Check your configuration from <a href=\"{}\">Tools &rsaquo; Email Test</a>.</p>",
        esc(&page_url(PAGE_TOOLS, "tab=test"))
    ));
    out
}

fn mailer_field_row<C: PluginHost>(
    cx: &mut C,
    current: &Settings,
    def: &MailerDef,
    f: &crate::mailers::defs::FieldDef,
) -> String {
    let id = format!("wp-mail-smtp-setting-{}-{}", def.slug, f.key);
    let name = format!("wp-mail-smtp[{}][{}]", def.slug, f.key);
    let defined = settings::is_constant_defined(cx, def.slug, f.key);
    let value = current.str(def.slug, f.key);
    let description = if f.description.is_empty() {
        String::new()
    } else {
        format!("<p class=\"description\">{}</p>", esc(f.description))
    };
    let note = const_note(f.constant, defined);
    match f.kind {
        FieldKind::Checkbox => format!(
            "<tr><th scope=\"row\">{label}</th><td><label for=\"{id}\"><input type=\"checkbox\" name=\"{name}\" id=\"{id}\" value=\"1\"{}{} /> {label}</label>{description}{note}</td></tr>",
            checked(current.bool(def.slug, f.key)),
            disabled(defined),
            label = esc(f.label),
        ),
        FieldKind::Select(options) => {
            let mut select = format!("<select name=\"{name}\" id=\"{id}\"{}>", disabled(defined));
            for (v, label) in options {
                select.push_str(&format!(
                    "<option value=\"{}\"{}>{}</option>",
                    esc(v),
                    if *v == value {
                        " selected=\"selected\""
                    } else {
                        ""
                    },
                    esc(label)
                ));
            }
            select.push_str("</select>");
            format!(
                "<tr><th scope=\"row\"><label for=\"{id}\">{}</label></th><td>{select}{description}{note}</td></tr>",
                esc(f.label)
            )
        }
        FieldKind::Password => {
            let saved = !value.is_empty();
            format!(
                "<tr><th scope=\"row\"><label for=\"{id}\">{}</label></th><td><input type=\"password\" name=\"{name}\" id=\"{id}\" value=\"\" class=\"regular-text\" autocomplete=\"new-password\" spellcheck=\"false\" placeholder=\"{}\"{} />{}{description}{note}</td></tr>",
                esc(f.label),
                if saved {
                    "•••••••• (saved — leave blank to keep)"
                } else {
                    ""
                },
                disabled(defined),
                if saved && !defined {
                    "<p class=\"description\"><span class=\"dashicons dashicons-lock\" aria-hidden=\"true\"></span> Stored encrypted.</p>"
                } else {
                    ""
                },
            )
        }
        FieldKind::Number => format!(
            "<tr><th scope=\"row\"><label for=\"{id}\">{}</label></th><td><input type=\"number\" name=\"{name}\" id=\"{id}\" value=\"{}\" class=\"small-text\" min=\"0\" max=\"65535\" step=\"1\"{} />{description}{note}</td></tr>",
            esc(f.label),
            esc(&value),
            disabled(defined),
        ),
        _ => format!(
            "<tr><th scope=\"row\"><label for=\"{id}\">{}</label></th><td><input type=\"text\" name=\"{name}\" id=\"{id}\" value=\"{}\" class=\"regular-text\" spellcheck=\"false\"{} />{description}{note}</td></tr>",
            esc(f.label),
            esc(&value),
            disabled(defined),
        ),
    }
}

fn oauth_rows<C: PluginHost>(cx: &mut C, current: &Settings, def: &MailerDef) -> String {
    let redirect = oauth::redirect_uri(cx);
    let connected = !current.str(def.slug, "refresh_token").is_empty();
    let account = current.str(def.slug, "user_email");
    let provider = if def.slug == "gmail" {
        "Google"
    } else {
        "Microsoft"
    };
    let mut out = format!(
        "<tr><th scope=\"row\"><label for=\"wpms-{slug}-redirect\">Authorized redirect URI</label></th><td><input type=\"text\" id=\"wpms-{slug}-redirect\" class=\"regular-text code\" readonly=\"readonly\" value=\"{}\" onclick=\"this.select()\" /><p class=\"description\">Add this URI to your {provider} app's authorized redirect URIs.</p></td></tr>",
        esc(&redirect),
        slug = def.slug,
    );
    out.push_str("<tr><th scope=\"row\">Authorization</th><td>");
    if connected {
        out.push_str(&format!(
            "<p>Connected as <strong>{}</strong>.</p><p><button type=\"submit\" class=\"button\" name=\"wpms_action\" value=\"oauth_disconnect:{slug}\">Remove OAuth Connection</button></p>",
            esc(if account.is_empty() { "your account" } else { &account }),
            slug = def.slug
        ));
    } else {
        out.push_str(&format!(
            "<p><button type=\"submit\" class=\"button button-secondary\" name=\"wpms_action\" value=\"oauth_connect:{slug}\">Allow plugin to send emails using your {provider} account</button></p><p class=\"description\">Saves the settings above and opens the {provider} consent screen.</p>",
            slug = def.slug
        ));
    }
    out.push_str("</td></tr>");
    out
}

fn render_logs_tab<C: PluginHost>(cx: &mut C, current: &Settings) -> String {
    let mut out = String::from(
        "<h2 class=\"wpms-section-title\">Email Log</h2><p class=\"wpms-section-desc\">Keep a record of basic details for all emails sent from your site, including whether each one was sent.</p><table class=\"form-table\" role=\"presentation\"><tbody>",
    );
    out.push_str(&checkbox_row(
        cx,
        current,
        "logs",
        "enabled",
        "Enable Log",
        "Keep a record of emails sent from this site",
        "The email log stores the subject, recipients, status, mailer and errors of every email.",
    ));
    out.push_str(&checkbox_row(
        cx,
        current,
        "logs",
        "log_email_content",
        "Log Email Content",
        "Store the content of all outgoing emails",
        "Email content may contain personal information, such as plain text passwords. Content is required to resend emails and to export them as .eml.",
    ));
    let pinned = settings::is_constant_defined(cx, "logs", "retention_period");
    out.push_str(&format!(
        "<tr><th scope=\"row\"><label for=\"wp-mail-smtp-setting-logs-retention\">Log Retention Period</label></th><td>{}<p class=\"description\">Logs older than the selected period will be permanently deleted from the database.</p>{}</td></tr>",
        retention_select(
            "wp-mail-smtp[logs][retention_period]",
            "wp-mail-smtp-setting-logs-retention",
            current.int("logs", "retention_period"),
            pinned
        ),
        const_note(Some("WPMS_LOGS_RETENTION_PERIOD"), pinned),
    ));
    out.push_str("</tbody></table>");
    out
}

fn render_control_tab(current: &Settings) -> String {
    let mut out = String::from(
        "<h2 class=\"wpms-section-title\">Email Controls</h2><p class=\"wpms-section-desc\">Manage which emails WordPress core sends. Uncheck an email to stop it from being sent.</p>",
    );
    for (section, items) in EMAIL_CONTROLS {
        out.push_str(&format!(
            "<div class=\"wpms-control-group\"><h3>{}</h3><table class=\"form-table\" role=\"presentation\"><tbody>",
            esc(section)
        ));
        for (key, label, description) in *items {
            let id = format!("wpms-control-{key}");
            out.push_str(&format!(
                "<tr><th scope=\"row\">{label}</th><td><label for=\"{id}\"><input type=\"checkbox\" id=\"{id}\" name=\"wpms_control_enabled[{key}]\" value=\"1\"{} /> Send this email</label><p class=\"description\">{}</p></td></tr>",
                checked(!current.bool("control", key)),
                esc(description),
                label = esc(label),
            ));
        }
        out.push_str("</tbody></table></div>");
    }
    out
}

fn options_html(options: &[(&str, &str)], value: &str) -> String {
    options
        .iter()
        .map(|(v, label)| {
            format!(
                "<option value=\"{}\"{}>{}</option>",
                esc(v),
                if *v == value {
                    " selected=\"selected\""
                } else {
                    ""
                },
                esc(label)
            )
        })
        .collect()
}

fn route_box(index: usize, route: &Route, title: &str) -> String {
    let mut out = format!(
        "<div class=\"postbox wpms-route\"><div class=\"postbox-header\"><h2 class=\"hndle\">{}</h2></div><div class=\"inside\"><table class=\"form-table\" role=\"presentation\"><tbody>",
        esc(title)
    );
    out.push_str(&format!(
        "<tr><th scope=\"row\">Status</th><td><label><input type=\"checkbox\" name=\"wpms_routes[{index}][enabled]\" value=\"1\"{} /> Enable this route</label></td></tr>",
        checked(route.enabled)
    ));
    out.push_str(&format!(
        "<tr><th scope=\"row\"><label for=\"wpms-route-{index}-mailer\">Send with</label></th><td>{}</td></tr>",
        mailer_select(
            &format!("wpms_routes[{index}][mailer]"),
            &format!("wpms-route-{index}-mailer"),
            &route.mailer,
            None
        )
    ));
    out.push_str("<tr><th scope=\"row\">If</th><td>");
    for g in 0..ROUTE_GROUPS {
        out.push_str("<div class=\"wpms-condition-group\">");
        if g > 0 {
            out.push_str("<p><strong>or</strong></p>");
        }
        for c in 0..GROUP_CONDITIONS {
            let cond = route
                .groups
                .get(g)
                .and_then(|grp| grp.get(c))
                .cloned()
                .unwrap_or_default();
            let base = format!("wpms_routes[{index}][groups][{g}][{c}]");
            out.push_str(&format!(
                "<div class=\"wpms-condition\">{}<select name=\"{base}[property]\" aria-label=\"Property\">{}</select><select name=\"{base}[operator]\" aria-label=\"Operator\">{}</select><input type=\"text\" class=\"regular-text\" name=\"{base}[value]\" value=\"{}\" aria-label=\"Value\" placeholder=\"{}\" /></div>",
                if c > 0 { "<em>and</em>" } else { "" },
                options_html(PROPERTIES, &cond.property),
                options_html(OPERATORS, &cond.operator),
                esc(&cond.value),
                if cond.property == "header" { "Header-Name: value" } else { "" },
            ));
        }
        out.push_str("</div>");
    }
    out.push_str("<p class=\"description\">Conditions on one line group must all match (AND); any group can match (OR). For Header, enter <code>Header-Name: value</code>. Empty conditions are ignored.</p></td></tr>");
    if title != "Add New Route" {
        out.push_str(&format!(
            "<tr><th scope=\"row\">Remove</th><td><label><input type=\"checkbox\" name=\"wpms_routes[{index}][delete]\" value=\"1\" /> Delete this route on save</label></td></tr>"
        ));
    }
    out.push_str("</tbody></table></div></div>");
    out
}

fn render_routing_tab(current: &Settings) -> String {
    let mut out = String::from(
        "<h2 class=\"wpms-section-title\">Smart Routing</h2><p class=\"wpms-section-desc\">Send emails from different connections based on your configured conditions. Emails that do not match any route are sent with the primary connection. Routes are checked in order and the first match wins.</p>",
    );
    out.push_str(&format!(
        "<table class=\"form-table\" role=\"presentation\"><tbody><tr><th scope=\"row\">Enable Smart Routing</th><td><label for=\"wpms-smart-routing\"><input type=\"checkbox\" id=\"wpms-smart-routing\" name=\"wp-mail-smtp[smart_routing][enabled]\" value=\"1\"{} /> Route emails to different mailers by condition</label></td></tr></tbody></table>",
        checked(current.bool("smart_routing", "enabled"))
    ));
    let routes = routing::routes(current);
    for (i, route) in routes.iter().enumerate() {
        out.push_str(&route_box(i, route, &format!("Route #{}", i + 1)));
    }
    let blank = Route {
        enabled: true,
        mailer: current.mailer(),
        groups: Vec::new(),
    };
    out.push_str(&route_box(routes.len(), &blank, "Add New Route"));
    out
}

fn render_misc_tab<C: PluginHost>(cx: &mut C, current: &Settings) -> String {
    let mut out = String::from(
        "<h2 class=\"wpms-section-title\">Miscellaneous</h2><table class=\"form-table\" role=\"presentation\"><tbody>",
    );
    out.push_str(&checkbox_row(
        cx,
        current,
        "general",
        "do_not_send",
        "Do Not Send",
        "Stop sending all emails",
        "Some plugins, like BuddyPress and Events Manager, are using their own email delivery solutions. By default, this option does not block their emails, as those plugins do not use default <code>wp_mail()</code> function to send emails. You will need to consult with their documentation to switch them to use default WordPress email delivery.<br>Test emails are allowed to be sent, regardless of this option.",
    ));
    out.push_str(&checkbox_row(
        cx,
        current,
        "general",
        "summary_report_email_disabled",
        "Disable Email Summaries",
        "Disable the weekly email summary",
        "The summary is sent to the site admin email every Monday with the number of sent and failed emails.",
    ));
    out.push_str(&checkbox_row(
        cx,
        current,
        "debug_events",
        "email_debug",
        "Debug Email Sending",
        "Record debug information for every email",
        "Errors are always recorded in Tools &rsaquo; Debug Events. This also records successful connection details for troubleshooting.",
    ));
    out.push_str(&format!(
        "<tr><th scope=\"row\"><label for=\"wpms-debug-retention\">Debug Events Retention Period</label></th><td>{}<p class=\"description\">Debug events older than the selected period will be permanently deleted.</p></td></tr>",
        retention_select(
            "wp-mail-smtp[debug_events][retention_period]",
            "wpms-debug-retention",
            current.int("debug_events", "retention_period"),
            false
        )
    ));
    out.push_str(&checkbox_row(
        cx,
        current,
        "general",
        "uninstall",
        "Uninstall WPRS Mail SMTP",
        "Remove ALL WPRS Mail SMTP data upon plugin deletion",
        "All settings, email logs, debug events and scheduled actions will be unrecoverable.",
    ));
    out.push_str("</tbody></table>");
    out
}

/// Card toggle + section switching for the mailer picker (progressive enhancement).
const MAILER_SCRIPT: &str = r#"<script>
(function () {
  var cards = document.querySelectorAll('.wpms-mailer');
  var configs = document.querySelectorAll('.wpms-mailer-config');
  function select(slug) {
    cards.forEach(function (card) {
      var active = card.getAttribute('data-mailer') === slug;
      card.classList.toggle('is-active', active);
      var input = card.querySelector('input.wpms-mailer-input');
      if (input && !input.disabled) { input.checked = active; }
    });
    configs.forEach(function (box) { box.hidden = box.getAttribute('data-mailer') !== slug; });
  }
  cards.forEach(function (card) {
    var input = card.querySelector('input.wpms-mailer-input');
    if (!input) { return; }
    input.addEventListener('change', function () {
      if (input.checked) { select(input.value); }
    });
    card.addEventListener('click', function () {
      if (!input.disabled) { select(input.value); }
    });
  });
})();
</script>"#;
