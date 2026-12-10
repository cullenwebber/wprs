//! REST API under `/wp-json/wp-mail-smtp/v1` (all routes require `manage_options`).
//!
//! | Method | Route | Purpose |
//! |---|---|---|
//! | GET/POST | `/settings` | Read (secrets redacted) / update settings |
//! | GET | `/status` | Mailer, configuration and 7-day counts |
//! | POST | `/test-email` | Send a test email (`to`, `html`) |
//! | GET/DELETE | `/logs` | List (filters, pagination) / bulk delete (`ids` or `all`) |
//! | GET/DELETE | `/logs/<id>` | One log entry / delete it |
//! | POST | `/logs/<id>/resend` | Resend a logged email (`to` optional) |
//! | GET/DELETE | `/debug-events` | List / clear debug events |
//! | GET | `/reports` | Statistics (`days`, `grouping`) |

use crate::delivery;
use crate::mailers::defs::{MAILERS, mailer_title};
use crate::reports;
use crate::settings;
use crate::store::{self, LogFilter};
use serde_json::{Value as Json, json};
use std::sync::Arc;
use wprs_sdk::{
    PatternRestRouteHandler, PatternRestRouteRegistration, PluginHost, RestRouteRequest,
    RestRouteResponse, register_rest_pattern_route,
};

pub const NAMESPACE: &str = "wp-mail-smtp/v1";

fn route<C: PluginHost + 'static>(
    cx: &mut C,
    path: &str,
    methods: &[&str],
    handler: PatternRestRouteHandler<C>,
) {
    register_rest_pattern_route(
        cx,
        PatternRestRouteRegistration {
            namespace: NAMESPACE.into(),
            route: path.into(),
            methods: methods.iter().map(|m| (*m).to_owned()).collect(),
            capability: Some(crate::admin::CAPABILITY.into()),
            handler,
        },
    );
}

/// Register every route.
pub fn register<C: PluginHost + 'static>(cx: &mut C) {
    route(
        cx,
        "/settings",
        &["GET", "POST", "PUT", "PATCH"],
        Arc::new(settings_route::<C>),
    );
    route(cx, "/status", &["GET"], Arc::new(status_route::<C>));
    route(
        cx,
        "/test-email",
        &["POST"],
        Arc::new(test_email_route::<C>),
    );
    route(cx, "/logs", &["GET", "DELETE"], Arc::new(logs_route::<C>));
    route(
        cx,
        "/logs/(?P<id>[\\d]+)",
        &["GET", "DELETE"],
        Arc::new(log_route::<C>),
    );
    route(
        cx,
        "/logs/(?P<id>[\\d]+)/resend",
        &["POST"],
        Arc::new(resend_route::<C>),
    );
    route(
        cx,
        "/debug-events",
        &["GET", "DELETE"],
        Arc::new(debug_events_route::<C>),
    );
    route(cx, "/reports", &["GET"], Arc::new(reports_route::<C>));
}

fn param_str(req: &RestRouteRequest, name: &str) -> Option<String> {
    req.param(name).and_then(|v| match v {
        Json::String(s) => Some(s),
        Json::Number(n) => Some(n.to_string()),
        Json::Bool(b) => Some(if b { "1".into() } else { "0".into() }),
        _ => None,
    })
}

fn param_u64(req: &RestRouteRequest, name: &str, default: u64) -> u64 {
    param_str(req, name)
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

fn param_bool(req: &RestRouteRequest, name: &str) -> bool {
    req.param(name).is_some_and(|v| settings::json_truthy(&v))
}

fn server_error(e: String) -> RestRouteResponse {
    RestRouteResponse::error(500, "wp_mail_smtp_error", &e)
}

fn settings_payload<C: PluginHost>(cx: &mut C) -> Json {
    let effective = settings::load(cx);
    let mut constants = Vec::new();
    for (group, map) in &effective.data {
        if let Json::Object(map) = map {
            for key in map.keys() {
                if settings::is_constant_defined(cx, group, key) {
                    constants.push(format!("{group}.{key}"));
                }
            }
        }
    }
    json!({
        "settings": effective.redacted(),
        "constants": constants,
        "mailers": MAILERS.iter().map(|m| json!({
            "slug": m.slug,
            "title": m.title,
            "configured": m.fields.is_empty() || settings::mailer_configured(cx, &effective, m.slug),
        })).collect::<Vec<_>>(),
    })
}

fn settings_route<C: PluginHost>(cx: &mut C, req: &RestRouteRequest) -> RestRouteResponse {
    if req.method == "GET" {
        return RestRouteResponse::ok(settings_payload(cx));
    }
    let body = req.json_body();
    let incoming = body.get("settings").cloned().unwrap_or(body);
    let Json::Object(groups) = incoming else {
        return RestRouteResponse::error(
            400,
            "rest_invalid_param",
            "Expected a JSON object of setting groups.",
        );
    };
    let mut stored = settings::load_stored(cx);
    for (raw_group, values) in groups {
        let group = crate::mailers::defs::normalize_group(&raw_group).to_owned();
        let Json::Object(values) = values else {
            continue;
        };
        for (key, value) in values {
            if key.ends_with("_set") || settings::is_constant_defined(cx, &group, &key) {
                continue;
            }
            let is_secret = MAILERS
                .iter()
                .filter(|m| m.slug == group)
                .flat_map(|m| m.fields.iter())
                .any(|f| f.key == key && f.secret);
            if is_secret && value.as_str().is_none_or(str::is_empty) {
                continue;
            }
            stored.set(&group, &key, value);
        }
    }
    stored.normalize();
    if let Err(e) = settings::validate_mailer_endpoints(&stored) {
        return RestRouteResponse::error(400, "rest_invalid_param", &e);
    }
    if let Err(e) = settings::save(cx, &stored) {
        return server_error(e);
    }
    RestRouteResponse::ok(settings_payload(cx))
}

fn status_route<C: PluginHost>(cx: &mut C, _req: &RestRouteRequest) -> RestRouteResponse {
    let current = settings::load(cx);
    let mailer = current.mailer();
    let counts = reports::recent_counts(cx, 7);
    RestRouteResponse::ok(json!({
        "mailer": mailer,
        "mailer_title": mailer_title(&mailer),
        "configured": crate::mailers::defs::mailer_def(&mailer).is_some_and(|d| d.fields.is_empty())
            || settings::mailer_configured(cx, &current, &mailer),
        "from_email": current.str("mail", "from_email"),
        "from_name": current.str("mail", "from_name"),
        "do_not_send": current.bool("general", "do_not_send"),
        "logs_enabled": current.bool("logs", "enabled"),
        "backup_connection": current.str("backup_connection", "mailer"),
        "smart_routing": current.bool("smart_routing", "enabled"),
        "last_7_days": counts.to_json(),
    }))
}

fn test_email_route<C: PluginHost>(cx: &mut C, req: &RestRouteRequest) -> RestRouteResponse {
    let to = param_str(req, "to").unwrap_or_else(|| cx.host_admin_email());
    let html = req.param("html").is_none_or(|v| settings::json_truthy(&v));
    let result = delivery::send_test_email(cx, &to, html);
    let status = if result.sent { 200 } else { 500 };
    RestRouteResponse {
        status,
        data: json!({
            "success": result.sent,
            "error": result.error,
            "report": result.report.as_ref().map(delivery::DeliveryReport::to_json),
            "diagnostics": result.diagnostics(),
            "suggestions": result.suggestions(),
        }),
        headers: Vec::new(),
    }
}

fn logs_route<C: PluginHost>(cx: &mut C, req: &RestRouteRequest) -> RestRouteResponse {
    if req.method == "DELETE" {
        let deleted = if param_bool(req, "all") {
            store::clear_logs(cx)
        } else {
            let ids: Vec<i64> = match req.param("ids") {
                Some(Json::Array(items)) => items
                    .iter()
                    .filter_map(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                    .collect(),
                Some(Json::String(s)) => {
                    s.split(',').filter_map(|v| v.trim().parse().ok()).collect()
                }
                _ => Vec::new(),
            };
            if ids.is_empty() {
                return RestRouteResponse::error(
                    400,
                    "rest_missing_callback_param",
                    "Provide ids or all=1.",
                );
            }
            store::delete_logs(cx, &ids)
        };
        return match deleted {
            Ok(n) => RestRouteResponse::ok(json!({ "deleted": n })),
            Err(e) => server_error(e),
        };
    }
    let status = match param_str(req, "status").as_deref() {
        Some("sent") => Some(store::STATUS_SENT),
        Some("failed") => Some(store::STATUS_FAILED),
        Some("delivered") => Some(store::STATUS_DELIVERED),
        Some("waiting") => Some(store::STATUS_WAITING),
        _ => None,
    };
    let filter = LogFilter {
        search: param_str(req, "search").unwrap_or_default(),
        status,
        mailer: param_str(req, "mailer").filter(|m| !m.is_empty()),
        date_from: param_str(req, "date_from"),
        date_to: param_str(req, "date_to"),
        page: param_u64(req, "page", 1),
        per_page: param_u64(req, "per_page", 20).clamp(1, 100),
    };
    match store::list_logs(cx, &filter) {
        Ok((items, total)) => {
            let pages = total.div_ceil(filter.per_page).max(1);
            RestRouteResponse {
                status: 200,
                data: json!({
                    "items": items.iter().map(store::LogEntry::to_json).collect::<Vec<_>>(),
                    "total": total,
                    "pages": pages,
                }),
                headers: vec![
                    ("X-WP-Total".into(), total.to_string()),
                    ("X-WP-TotalPages".into(), pages.to_string()),
                ],
            }
        }
        Err(e) => server_error(e),
    }
}

fn id_of(req: &RestRouteRequest) -> i64 {
    req.url_param("id")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn log_route<C: PluginHost>(cx: &mut C, req: &RestRouteRequest) -> RestRouteResponse {
    let id = id_of(req);
    match store::get_log(cx, id) {
        Ok(Some(entry)) => {
            if req.method == "DELETE" {
                return match store::delete_logs(cx, &[id]) {
                    Ok(_) => RestRouteResponse::ok(
                        json!({ "deleted": true, "previous": entry.to_json() }),
                    ),
                    Err(e) => server_error(e),
                };
            }
            RestRouteResponse::ok(entry.to_json())
        }
        Ok(None) => RestRouteResponse::error(
            404,
            "wp_mail_smtp_log_not_found",
            "Email log entry not found.",
        ),
        Err(e) => server_error(e),
    }
}

fn resend_route<C: PluginHost>(cx: &mut C, req: &RestRouteRequest) -> RestRouteResponse {
    let id = id_of(req);
    let to = match req.param("to") {
        Some(Json::Array(items)) => Some(
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect::<Vec<_>>(),
        ),
        Some(Json::String(s)) if !s.trim().is_empty() => Some(
            s.split(',')
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
                .collect(),
        ),
        _ => None,
    };
    match delivery::resend(cx, id, to) {
        Ok(report) => RestRouteResponse {
            status: if report.sent { 200 } else { 500 },
            data: json!({ "success": report.sent, "report": report.to_json() }),
            headers: Vec::new(),
        },
        Err(e) if e.contains("not found") => {
            RestRouteResponse::error(404, "wp_mail_smtp_log_not_found", &e)
        }
        Err(e) => RestRouteResponse::error(400, "wp_mail_smtp_resend_unavailable", &e),
    }
}

fn debug_events_route<C: PluginHost>(cx: &mut C, req: &RestRouteRequest) -> RestRouteResponse {
    if req.method == "DELETE" {
        return match store::clear_debug_events(cx) {
            Ok(n) => RestRouteResponse::ok(json!({ "deleted": n })),
            Err(e) => server_error(e),
        };
    }
    let kind = match param_str(req, "type").as_deref() {
        Some("error") => Some(store::EVENT_ERROR),
        Some("debug") => Some(store::EVENT_DEBUG),
        _ => None,
    };
    let per_page = param_u64(req, "per_page", 20).clamp(1, 100);
    match store::list_debug_events(
        cx,
        kind,
        &param_str(req, "search").unwrap_or_default(),
        param_u64(req, "page", 1),
        per_page,
    ) {
        Ok((items, total)) => RestRouteResponse {
            status: 200,
            data: json!({
                "items": items.iter().map(store::DebugEvent::to_json).collect::<Vec<_>>(),
                "total": total,
            }),
            headers: vec![
                ("X-WP-Total".into(), total.to_string()),
                (
                    "X-WP-TotalPages".into(),
                    total.div_ceil(per_page).max(1).to_string(),
                ),
            ],
        },
        Err(e) => server_error(e),
    }
}

fn reports_route<C: PluginHost>(cx: &mut C, req: &RestRouteRequest) -> RestRouteResponse {
    let days = param_u64(req, "days", 30) as i64;
    let grouping = param_str(req, "grouping").unwrap_or_else(|| "day".into());
    match reports::build(cx, days, &grouping) {
        Ok(report) => RestRouteResponse::ok(report.to_json()),
        Err(e) => server_error(e),
    }
}
