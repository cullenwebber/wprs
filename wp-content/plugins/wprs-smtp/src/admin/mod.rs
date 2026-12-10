//! Native `wp-admin` screens: WP Mail SMTP menu (Settings, Email Log,
//! Email Reports, Tools) and the Dashboard widget.

pub mod logos;
pub mod logs_page;
pub mod reports_page;
pub mod settings_page;
pub mod tools_page;
pub mod widget;

use std::sync::Arc;
use wprs_php::{Key, PhpArray, Value};
use wprs_sdk::{
    AdminPageMeta, AdminPageRegistration, AdminPageRequest, AdminPageResponse,
    DashboardWidgetRegistration, PluginHost, register_admin_page, register_dashboard_widget,
};

pub const PAGE_SETTINGS: &str = "wp-mail-smtp";
pub const PAGE_LOGS: &str = "wp-mail-smtp-logs";
pub const PAGE_REPORTS: &str = "wp-mail-smtp-reports";
pub const PAGE_TOOLS: &str = "wp-mail-smtp-tools";
pub const CAPABILITY: &str = "manage_options";

pub const NONCE_SETTINGS: &str = "wp-mail-smtp-settings";
pub const NONCE_LOGS: &str = "wp-mail-smtp-logs";
pub const NONCE_TOOLS: &str = "wp-mail-smtp-tools";

/// Register the menu, its submenus and the Dashboard widget.
pub fn register<C: PluginHost + 'static>(cx: &mut C) {
    let top = |slug: &str, page_title: &str, menu_title: &str| AdminPageMeta {
        slug: slug.into(),
        page_title: page_title.into(),
        menu_title: menu_title.into(),
        capability: CAPABILITY.into(),
        icon: "dashicons-email-alt".into(),
        position: 98,
        ..Default::default()
    };
    let mut settings_meta = top(PAGE_SETTINGS, "WP Mail SMTP", "WP Mail SMTP");
    settings_meta.submenu_title = Some("Settings".into());
    register_admin_page(
        cx,
        AdminPageRegistration {
            meta: settings_meta,
            handler: Arc::new(guarded(settings_page::handle::<C>)),
        },
    );
    for (slug, title, menu, handler) in [
        (
            PAGE_LOGS,
            "Email Log",
            "Email Log",
            logs_page::handle::<C> as fn(&mut C, &AdminPageRequest) -> AdminPageResponse,
        ),
        (
            PAGE_REPORTS,
            "Email Reports",
            "Email Reports",
            reports_page::handle::<C>,
        ),
        (PAGE_TOOLS, "Tools", "Tools", tools_page::handle::<C>),
    ] {
        let mut meta = top(slug, title, menu);
        meta.parent_slug = Some(PAGE_SETTINGS.into());
        register_admin_page(
            cx,
            AdminPageRegistration {
                meta,
                handler: Arc::new(guarded(handler)),
            },
        );
    }
    register_dashboard_widget(
        cx,
        DashboardWidgetRegistration {
            id: "wp_mail_smtp_reports_widget_lite".into(),
            title: "WP Mail SMTP".into(),
            capability: CAPABILITY.into(),
            render: Arc::new(widget::render::<C>),
        },
    );
}

/// Wrap a handler with the `manage_options` check.
fn guarded<C: PluginHost + 'static>(
    handler: fn(&mut C, &AdminPageRequest) -> AdminPageResponse,
) -> impl Fn(&mut C, &AdminPageRequest) -> AdminPageResponse + Send + Sync + 'static {
    move |cx: &mut C, req: &AdminPageRequest| {
        if !cx.host_current_user_can(CAPABILITY) {
            return AdminPageResponse::Error {
                status: 403,
                message: "Sorry, you are not allowed to access this page.".into(),
            };
        }
        handler(cx, req)
    }
}

/// HTML-escape text.
pub fn esc(value: &str) -> String {
    crate::delivery::esc(value)
}

/// `admin.php?page=<page>&<extra>` (relative, as WordPress admin links are).
pub fn page_url(page: &str, extra: &str) -> String {
    if extra.is_empty() {
        format!("admin.php?page={page}")
    } else {
        format!("admin.php?page={page}&{extra}")
    }
}

/// Hidden `_wpnonce` field.
pub fn nonce_field<C: PluginHost>(cx: &mut C, action: &str) -> String {
    format!(
        "<input type=\"hidden\" name=\"_wpnonce\" value=\"{}\" />",
        esc(&cx.host_create_nonce(action))
    )
}

/// Verify `_wpnonce` from POST (or GET for links).
pub fn verify_nonce<C: PluginHost>(cx: &mut C, req: &AdminPageRequest, action: &str) -> bool {
    let nonce = req.param_str("_wpnonce").unwrap_or_default();
    cx.host_verify_nonce(&nonce, action)
}

/// `wp_nonce_ays()`-style failure.
pub fn nonce_failure() -> AdminPageResponse {
    AdminPageResponse::Error {
        status: 403,
        message: "The link you followed has expired. Please go back and try again.".into(),
    }
}

/// Admin notice markup.
pub fn notice(kind: &str, message: &str) -> String {
    format!(
        "<div class=\"notice notice-{kind} is-dismissible\"><p>{}</p></div>",
        message
    )
}

/// Native `nav-tab-wrapper` tabs.
pub fn nav_tabs(page: &str, tabs: &[(&str, &str)], current: &str) -> String {
    let mut out =
        String::from("<nav class=\"nav-tab-wrapper wp-clearfix\" aria-label=\"Secondary menu\">");
    for (slug, label) in tabs {
        let active = if *slug == current {
            " nav-tab-active\" aria-current=\"page"
        } else {
            ""
        };
        out.push_str(&format!(
            "<a href=\"{}\" class=\"nav-tab{active}\">{}</a>",
            esc(&page_url(page, &format!("tab={slug}"))),
            esc(label)
        ));
    }
    out.push_str("</nav>");
    out
}

/// Value at a nested `$_POST` path (`wp-mail-smtp[mail][from_email]`).
pub fn post_path(req: &AdminPageRequest, path: &[&str]) -> Option<String> {
    let mut current: &Value = req
        .post
        .get(&Key::from_bytes(path.first()?.as_bytes().to_vec()))?;
    for segment in &path[1..] {
        let Value::Array(arr) = current else {
            return None;
        };
        current = arr.get(&Key::from_bytes(segment.as_bytes().to_vec()))?;
    }
    match current {
        Value::String(s) => Some(String::from_utf8_lossy(s).into_owned()),
        Value::Int(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Nested `$_POST` array at `path` (`routes[0][groups]`), if present.
pub fn post_array<'a>(arr: &'a PhpArray, name: &str) -> Option<&'a PhpArray> {
    match arr.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::Array(a)) => Some(a),
        _ => None,
    }
}

/// String value of a key in a PHP array.
pub fn arr_str(arr: &PhpArray, name: &str) -> String {
    match arr.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => String::from_utf8_lossy(s).into_owned(),
        Some(Value::Int(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// All scalar values of a list parameter (`log_ids[]`) from POST then GET.
pub fn list_param(req: &AdminPageRequest, name: &str) -> Vec<String> {
    for source in [&req.post, &req.query] {
        if let Some(Value::Array(arr)) = source.get(&Key::from_bytes(name.as_bytes().to_vec())) {
            return arr
                .iter()
                .filter_map(|(_, v)| match v {
                    Value::String(s) => Some(String::from_utf8_lossy(s).into_owned()),
                    Value::Int(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect();
        }
    }
    Vec::new()
}

/// Screen heading row (native `wp-heading-inline` + optional action buttons).
pub fn heading(title: &str, actions: &str) -> String {
    format!(
        "<h1 class=\"wp-heading-inline\">{}</h1>{actions}<hr class=\"wp-header-end\">",
        esc(title)
    )
}

/// Native WordPress admin CSS for WPRS Mail SMTP screens (selects untouched).
pub const STYLE: &str = r#"<style>
.wp-mail-smtp-wrap .notice { margin: 12px 0; }
.wp-mail-smtp-wrap .nav-tab-wrapper { margin: 16px 0 4px; }
.wp-mail-smtp-wrap .wpms-section-title { margin: 24px 0 6px; padding-top: 20px; border-top: 1px solid #dcdcde; font-size: 16px; font-weight: 600; color: #1d2327; line-height: 1.4; }
.wp-mail-smtp-wrap .wpms-section-title:first-of-type { margin-top: 16px; padding-top: 4px; border-top: 0; }
.wp-mail-smtp-wrap .wpms-mailer-heading { display: flex; align-items: center; gap: 10px; }
.wp-mail-smtp-wrap .wpms-mailer-heading-icon { display: inline-flex; align-items: center; justify-content: center; width: 26px; height: 26px; flex-shrink: 0; }
.wp-mail-smtp-wrap .wpms-mailer-heading-icon svg { display: block; width: 24px; height: 24px; }
.wp-mail-smtp-wrap .wpms-section-desc { margin: 4px 0 12px; color: #50575e; max-width: 780px; line-height: 1.5; }
.wp-mail-smtp-wrap .form-table { margin-top: 8px; }
.wp-mail-smtp-wrap .form-table th { width: 220px; padding: 18px 16px 18px 0; font-weight: 600; color: #1d2327; }
.wp-mail-smtp-wrap .form-table td { padding: 14px 10px; vertical-align: top; }
.wp-mail-smtp-wrap .form-table td p.description { margin-top: 6px; color: #646970; font-size: 13px; line-height: 1.45; max-width: 680px; }
.wp-mail-smtp-wrap .form-table .dashicons-lock { font-size: 15px; width: 15px; height: 15px; vertical-align: text-bottom; color: #007017; margin-right: 2px; }
.wp-mail-smtp-wrap .wpms-mailer-fieldset { min-width: 0; width: 100%; border: 0; margin: 0; padding: 0; }
.wp-mail-smtp-wrap .wpms-mailers { display: grid; grid-template-columns: repeat(auto-fill, minmax(155px, 1fr)); gap: 14px; max-width: 960px; margin: 4px 0 10px; }
.wp-mail-smtp-wrap .form-table td fieldset label.wpms-mailer,
.wp-mail-smtp-wrap label.wpms-mailer { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; padding: 28px 14px 16px; margin: 0 !important; min-height: 120px; box-sizing: border-box; position: relative; background: #fff; border: 1.5px solid #dcdcde; border-radius: 6px; text-align: center; cursor: pointer; line-height: 1.3; transition: border-color .15s ease, box-shadow .15s ease, background-color .15s ease, transform .12s ease; }
.wp-mail-smtp-wrap .form-table td fieldset label.wpms-mailer:hover,
.wp-mail-smtp-wrap label.wpms-mailer:hover { border-color: #2271b1; box-shadow: 0 2px 6px rgba(0, 0, 0, 0.06); transform: translateY(-1px); }
.wp-mail-smtp-wrap .form-table td fieldset label.wpms-mailer:focus-within,
.wp-mail-smtp-wrap label.wpms-mailer:focus-within { outline: 2px solid #2271b1; outline-offset: 2px; }
.wp-mail-smtp-wrap .form-table td fieldset label.wpms-mailer.is-active,
.wp-mail-smtp-wrap label.wpms-mailer.is-active { border-color: #2271b1; background: #f0f6fc; box-shadow: 0 0 0 1px #2271b1; }
.wp-mail-smtp-wrap .form-table td fieldset label.wpms-mailer.is-disabled,
.wp-mail-smtp-wrap label.wpms-mailer.is-disabled { opacity: 0.65; cursor: not-allowed; }
.wp-mail-smtp-wrap .form-table td fieldset label.wpms-mailer.is-disabled:hover,
.wp-mail-smtp-wrap label.wpms-mailer.is-disabled:hover { transform: none; box-shadow: none; border-color: #dcdcde; }
.wp-mail-smtp-wrap .form-table td fieldset label.wpms-mailer.is-disabled.is-active:hover,
.wp-mail-smtp-wrap label.wpms-mailer.is-disabled.is-active:hover { border-color: #2271b1; box-shadow: 0 0 0 1px #2271b1; }
.wp-mail-smtp-wrap .wpms-mailer input.wpms-mailer-input { position: absolute; opacity: 0; pointer-events: none; width: 1px; height: 1px; min-width: 0; margin: 0; padding: 0; border: 0; }
.wp-mail-smtp-wrap .wpms-mailer .wpms-mailer-logo { display: flex; align-items: center; justify-content: center; width: 42px; height: 42px; flex-shrink: 0; }
.wp-mail-smtp-wrap .wpms-mailer .wpms-mailer-logo svg { display: block; width: 38px; height: 38px; }
.wp-mail-smtp-wrap .wpms-mailer .wpms-mailer-title { font-size: 13px; font-weight: 600; color: #1d2327; line-height: 1.3; display: block; }
.wp-mail-smtp-wrap .wpms-mailer .wpms-mailer-status { display: none; font-size: 11px; font-weight: 400; color: #646970; line-height: 1.2; margin-top: -4px; }
.wp-mail-smtp-wrap .wpms-mailer.is-active .wpms-mailer-status { display: block; }
.wp-mail-smtp-wrap .wpms-mailer .wpms-active-label { position: absolute; top: 7px; right: 7px; background: #2271b1; color: #fff; border-radius: 3px; font-size: 10px; font-weight: 600; letter-spacing: 0.02em; line-height: 1; padding: 3px 6px; display: none; align-items: center; gap: 3px; }
.wp-mail-smtp-wrap .wpms-mailer .wpms-active-label svg { display: block; width: 10px; height: 10px; flex-shrink: 0; }
.wp-mail-smtp-wrap .wpms-mailer.is-active .wpms-active-label { display: inline-flex; }
.wpms-mailer-config[hidden] { display: none; }
.wp-mail-smtp-wrap .postbox { border: 1px solid #c3c4c7; border-radius: 4px; box-shadow: 0 1px 1px rgba(0, 0, 0, .04); background: #fff; }
.wp-mail-smtp-wrap .postbox .postbox-header { border-bottom: 1px solid #dcdcde; }
.wp-mail-smtp-wrap .postbox .postbox-header .hndle { font-size: 14px; font-weight: 600; padding: 10px 16px; margin: 0; color: #1d2327; }
.wp-mail-smtp-wrap .postbox .inside { padding: 14px 16px; margin: 0; }
.wp-mail-smtp-wrap .postbox .nav-tab-wrapper { margin: 0 0 12px; }
.wpms-kpis { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 16px; margin: 16px 0 20px; }
.wpms-kpis .postbox { margin: 0; }
.wpms-kpis .inside { margin: 0; padding: 16px 18px; }
.wpms-kpi-label { color: #646970; font-size: 12px; font-weight: 600; text-transform: uppercase; letter-spacing: 0.03em; margin-bottom: 6px; }
.wpms-kpi-value { font-size: 28px; line-height: 1.2; font-weight: 600; color: #1d2327; font-variant-numeric: tabular-nums; }
.wpms-kpi-value.is-failed { color: #b32d2e; }
.wpms-kpi-value.is-sent { color: #007017; }
.wpms-chart { width: 100%; height: auto; display: block; }
.wpms-chart-legend { display: flex; gap: 16px; margin: 10px 0 0; color: #50575e; font-size: 13px; }
.wpms-chart-legend span::before { content: ""; display: inline-block; width: 10px; height: 10px; margin-right: 6px; border-radius: 2px; background: currentColor; vertical-align: middle; }
.wpms-legend-sent { color: #2271b1; }
.wpms-legend-failed { color: #d63638; }
.wpms-status { display: inline-block; padding: 1px 9px; border-radius: 999px; font-size: 12px; font-weight: 500; line-height: 20px; background: #f0f0f1; color: #1d2327; }
.wpms-status-sent, .wpms-status-delivered { background: #edfaef; color: #007017; }
.wpms-status-failed { background: #fcf0f1; color: #b32d2e; }
.wpms-status-waiting { background: #fcf9e8; color: #8a6116; }
.wpms-preview { width: 100%; min-height: 420px; border: 1px solid #dcdcde; border-radius: 3px; background: #fff; }
.wpms-pre { white-space: pre-wrap; word-break: break-word; background: #f6f7f7; border: 1px solid #dcdcde; border-radius: 3px; padding: 12px 14px; margin: 0; max-height: 480px; overflow: auto; font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace; font-size: 12.5px; line-height: 1.5; }
.wpms-route { margin: 16px 0; }
.wpms-route .inside { margin-top: 0; }
.wpms-route .form-table th { width: 150px; padding: 12px 12px 12px 0; }
.wpms-route .form-table td { padding: 10px 8px; }
.wpms-condition-group { padding: 10px 0; border-top: 1px dashed #dcdcde; }
.wpms-condition-group:first-child { border-top: 0; padding-top: 0; }
.wpms-condition { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; margin: 6px 0; }
.wpms-control-group { margin: 16px 0; padding: 16px 20px 6px; background: #fff; border: 1px solid #dcdcde; border-radius: 4px; }
.wpms-control-group h3 { margin: 0 0 8px; padding-bottom: 10px; border-bottom: 1px solid #f0f0f1; font-size: 15px; color: #1d2327; }
.wpms-widget-counts { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; margin-bottom: 12px; }
.wpms-widget-count { border: 1px solid #dcdcde; border-radius: 4px; padding: 10px 12px; }
.wpms-widget-count strong { display: block; font-size: 22px; line-height: 1.3; }
.wp-mail-smtp-wrap .tablenav .actions { display: inline-flex; flex-wrap: wrap; align-items: center; gap: 6px; }
.wp-mail-smtp-wrap .tablenav .actions select { float: none; }
.wp-mail-smtp-wrap .tablenav .actions input[type="date"] { min-height: 30px; line-height: 1.4; padding: 0 6px; }
@media screen and (max-width: 782px) {
  .wp-mail-smtp-wrap { max-width: 100%; overflow-x: hidden; }
  .wp-mail-smtp-wrap .nav-tab-wrapper { display: flex; flex-wrap: wrap; gap: 4px; }
  .wp-mail-smtp-wrap .form-table th { width: auto; padding-bottom: 6px; }
  .wp-mail-smtp-wrap .form-table td { padding: 8px 0; }
  .wp-mail-smtp-wrap input.regular-text,
  .wp-mail-smtp-wrap select,
  .wp-mail-smtp-wrap textarea { max-width: 100%; width: 100%; box-sizing: border-box; }
  .wp-mail-smtp-wrap .wpms-mailers { grid-template-columns: repeat(auto-fill, minmax(135px, 1fr)); gap: 10px; }
  .wp-mail-smtp-wrap .form-table td fieldset label.wpms-mailer,
  .wp-mail-smtp-wrap label.wpms-mailer { min-height: 106px; padding: 24px 10px 14px; }
  .wp-mail-smtp-wrap .wpms-kpis { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px; }
  .wp-mail-smtp-wrap .wpms-condition select,
  .wp-mail-smtp-wrap .wpms-condition input { width: 100%; max-width: 100%; }
  .wp-mail-smtp-wrap .wpms-control-group { padding: 12px 14px 4px; }
}
</style>"#;
