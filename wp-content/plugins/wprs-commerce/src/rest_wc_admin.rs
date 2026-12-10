//! WooCommerce 11.3.1 React Admin (`wc-admin`) and Analytics (`wc-analytics`) REST controllers.
//!
//! Serves `/wp-json/wc-analytics/*` and `/wp-json/wc-admin/*` with exact WooCommerce 11.3.1
//! JSON schemas so the real `assets/client/admin/app/index.js` React SPA boots and operates
//! against native Rust persistence (`analytics`, `orders`, `catalog`, `coupons`, `customers`,
//! `tax_shipping`, `downloads`, `payments`, `emails`, `locale`, `settings`).

use crate::analytics::{DailyRevenuePoint, compute_analytics, compute_tax_analytics};
use crate::catalog::{
    Product, ProductCategory, ProductFilter, ProductVariation, get_product, list_categories,
    list_products, list_reviews, list_variations, product_to_wc_json, review_to_wc_json,
    variation_to_wc_json,
};
use crate::coupons::{coupon_to_wc_json, list_coupons};
use crate::customers::{CustomerProfile, list_customer_profiles};
use crate::emails::list_email_templates;
use crate::locale::{find_country, list_countries, states_for_country};
use crate::money::currency_info;
use crate::orders::{Order, OrderFilter, get_order, list_customers, list_orders, order_to_wc_json};
use crate::payments::list_gateways_with_custom;
use crate::schema::{ensure_schema, now_utc_str, row_i64, row_str};
use crate::settings::{CommerceSettings, load_settings, save_settings};
use crate::tax_shipping::{list_shipping_zones, list_tax_rates, tax_rate_to_wc_json};
use chrono::{Datelike, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use wprs_php::Value as PhpValue;
use wprs_sdk::{
    PluginHost, PluginRestRequest, PluginRestResponse, options as wp_options, register_rest_route,
};

const OPTION_ADMIN_NOTES: &str = "wprs_wc_admin_notes";
const OPTION_ONBOARDING_PROFILE: &str = "woocommerce_onboarding_profile";
const OPTION_NAV_FAVORITES: &str = "woocommerce_navigation_favorites";
const OPTION_TASK_LIST_DISMISSED: &str = "woocommerce_task_list_dismissed_tasks";
const OPTION_TASK_LIST_HIDDEN: &str = "woocommerce_task_list_hidden";
const OPTION_EXCLUDED_STATUSES: &str = "woocommerce_excluded_report_order_statuses";
const OPTION_ACTIONABLE_STATUSES: &str = "woocommerce_actionable_order_statuses";
const OPTION_DEFAULT_DATE_RANGE: &str = "woocommerce_default_date_range";
const OPTION_DATE_TYPE: &str = "woocommerce_date_type";
const OPTION_GATEWAY_ORDER: &str = "woocommerce_gateway_order";
const OPTION_ANALYTICS_LAST_IMPORT: &str = "wprs_wc_analytics_last_import";

/// `GET /wc-analytics/imports/status` (WooCommerce 11.3.1 scheduled analytics import).
/// Analytics are computed live from the orders table, so the "import" is always current:
/// the last-processed time is the last manual trigger (or the newest order), and the next
/// run is scheduled 12 hours later, matching `woocommerce_analytics_import_interval`.
fn handle_imports_status<C: PluginHost>(cx: &mut C) -> PluginRestResponse {
    let stored = wprs_sdk::options::get_option_as::<_, String>(cx, OPTION_ANALYTICS_LAST_IMPORT)
        .filter(|v| !v.trim().is_empty());
    let last = stored.unwrap_or_else(|| {
        let p = cx.host_table_prefix();
        cx.host_db_query(&format!("SELECT MAX(created_at) AS m FROM {p}wc_orders"))
            .ok()
            .and_then(|rows| rows.first().map(|r| row_str(r, "m")))
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| now_utc_str(cx))
    });
    let next =
        chrono::NaiveDateTime::parse_from_str(last.get(..19).unwrap_or(&last), "%Y-%m-%d %H:%M:%S")
            .map(|dt| {
                (dt + chrono::Duration::hours(12))
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_default();
    json_ok(
        200,
        json!({
            "mode": "scheduled",
            "last_processed_date": last,
            "next_scheduled": next,
            "import_in_progress_or_due": false,
            "failed_count": 0,
            "failed_overflow_count": 0,
        }),
    )
}

/// Register `/wc-analytics` and `/wc-admin` REST API namespaces for the Commerce React SPA.
pub fn register_wc_admin_rest_routes<C: PluginHost + 'static>(cx: &mut C) {
    register_rest_route(cx, "/wc-analytics", Arc::new(handle_wc_analytics));
    register_rest_route(cx, "/wc-admin", Arc::new(handle_wc_admin));
}

// --- Common JSON & Auth Helpers ---

fn json_ok(status: u16, value: JsonValue) -> PluginRestResponse {
    PluginRestResponse::json(
        status,
        serde_json::to_string(&value).unwrap_or_else(|_| "{}".into()),
    )
}

fn json_list_paged(items: JsonValue, total: i64, per_page: usize) -> PluginRestResponse {
    let total_pages = if per_page == 0 {
        1
    } else {
        (total + per_page as i64 - 1) / (per_page as i64)
    };
    let mut resp = json_ok(200, items);
    resp.headers.push(("X-WP-Total".into(), total.to_string()));
    resp.headers
        .push(("X-WP-TotalPages".into(), total_pages.max(1).to_string()));
    resp
}

fn json_err(status: u16, code: &str, message: &str) -> PluginRestResponse {
    json_ok(
        status,
        json!({
            "code": code,
            "message": message,
            "data": { "status": status }
        }),
    )
}

fn parse_body_json(req: &PluginRestRequest) -> Result<JsonValue, PluginRestResponse> {
    if req.body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&req.body)
        .map_err(|e| json_err(400, "rest_invalid_json", &format!("Invalid JSON body: {e}")))
}

fn require_wc_admin_cap<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> Result<(), PluginRestResponse> {
    if req.method == "OPTIONS" {
        return Ok(());
    }
    if cx.host_current_user_can("manage_woocommerce") || cx.host_current_user_can("manage_options")
    {
        return Ok(());
    }
    let status = if cx.host_current_user_id() == 0 {
        401
    } else {
        403
    };
    Err(json_err(
        status,
        "woocommerce_rest_cannot_view",
        "Sorry, you cannot view or manage Commerce admin resources.",
    ))
}

fn cents_to_amount(cents: i64, currency: &str) -> f64 {
    let info = currency_info(currency);
    let scale = 10f64.powi(i32::from(info.minor_units));
    (cents as f64) / scale
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn query_usize(
    req: &PluginRestRequest,
    key: &str,
    default: usize,
    min: usize,
    max: usize,
) -> usize {
    req.query_str(key)
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(default)
        .clamp(min, max)
}

fn query_order_asc(req: &PluginRestRequest, default_asc: bool) -> bool {
    match req
        .query_str("order")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("asc") => true,
        Some("desc") => false,
        _ => default_asc,
    }
}

fn parse_iso_date_prefix(raw: Option<String>) -> Option<String> {
    let s = raw?;
    let trimmed = s.trim();
    if trimmed.len() >= 10 {
        let prefix = &trimmed[..10];
        if NaiveDate::parse_from_str(prefix, "%Y-%m-%d").is_ok() {
            return Some(prefix.to_owned());
        }
    }
    None
}

fn resolve_analytics_dates(
    req: &PluginRestRequest,
) -> (Option<String>, Option<String>, NaiveDate, NaiveDate) {
    let today = Utc::now().date_naive();
    let after_str = parse_iso_date_prefix(req.query_str("after"));
    let before_str = parse_iso_date_prefix(req.query_str("before"));
    let end_date = before_str
        .as_deref()
        .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        .unwrap_or(today);
    let start_date = after_str
        .as_deref()
        .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        .unwrap_or_else(|| end_date - Duration::days(29));
    let (start_date, end_date) = if start_date <= end_date {
        (start_date, end_date)
    } else {
        (end_date, start_date)
    };
    (after_str, before_str, start_date, end_date)
}

fn interval_bucket(date: NaiveDate, interval: &str) -> (String, NaiveDate, NaiveDate) {
    match interval {
        "week" => {
            let iso = date.iso_week();
            let key = format!("{:04}-{:02}", iso.year(), iso.week());
            let weekday_offset = i64::from(date.weekday().num_days_from_monday());
            let start = date - Duration::days(weekday_offset);
            let end = start + Duration::days(6);
            (key, start, end)
        }
        "month" => {
            let key = format!("{:04}-{:02}", date.year(), date.month());
            let start = NaiveDate::from_ymd_opt(date.year(), date.month(), 1).unwrap_or(date);
            let next_month = if date.month() == 12 {
                NaiveDate::from_ymd_opt(date.year() + 1, 1, 1)
            } else {
                NaiveDate::from_ymd_opt(date.year(), date.month() + 1, 1)
            }
            .unwrap_or(date);
            let end = next_month - Duration::days(1);
            (key, start, end)
        }
        "quarter" => {
            let q = ((date.month() - 1) / 3) + 1;
            let key = format!("{:04}-{q}", date.year());
            let start_m = (q - 1) * 3 + 1;
            let start = NaiveDate::from_ymd_opt(date.year(), start_m, 1).unwrap_or(date);
            let next_q = if q == 4 {
                NaiveDate::from_ymd_opt(date.year() + 1, 1, 1)
            } else {
                NaiveDate::from_ymd_opt(date.year(), start_m + 3, 1)
            }
            .unwrap_or(date);
            let end = next_q - Duration::days(1);
            (key, start, end)
        }
        "year" => {
            let key = format!("{:04}", date.year());
            let start = NaiveDate::from_ymd_opt(date.year(), 1, 1).unwrap_or(date);
            let end = NaiveDate::from_ymd_opt(date.year(), 12, 31).unwrap_or(date);
            (key, start, end)
        }
        _ => (date.format("%Y-%m-%d").to_string(), date, date),
    }
}

fn enumerate_interval_buckets(
    start_date: NaiveDate,
    end_date: NaiveDate,
    interval: &str,
) -> Vec<(String, NaiveDate, NaiveDate)> {
    let mut seen: BTreeMap<String, (NaiveDate, NaiveDate)> = BTreeMap::new();
    let total_days = (end_date - start_date).num_days().clamp(0, 366);
    for offset in 0..=total_days {
        let d = start_date + Duration::days(offset);
        let (key, b_start, b_end) = interval_bucket(d, interval);
        let clamped_start = b_start.max(start_date);
        let clamped_end = b_end.min(end_date);
        seen.entry(key).or_insert((clamped_start, clamped_end));
    }
    seen.into_iter().map(|(k, (s, e))| (k, s, e)).collect()
}

fn format_date_start(d: NaiveDate) -> String {
    format!("{} 00:00:00", d.format("%Y-%m-%d"))
}

fn format_date_end(d: NaiveDate) -> String {
    format!("{} 23:59:59", d.format("%Y-%m-%d"))
}

fn to_iso_datetime(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    }
    trimmed.replace(' ', "T")
}

fn read_json_option<C: PluginHost, T: serde::de::DeserializeOwned>(
    cx: &mut C,
    name: &str,
) -> Option<T> {
    let raw = wp_options::get_option_as::<_, String>(cx, name)?;
    serde_json::from_str(&raw).ok()
}

fn write_json_option<C: PluginHost, T: Serialize>(cx: &mut C, name: &str, val: &T) {
    if let Ok(s) = serde_json::to_string(val) {
        let _ = wp_options::update_option(cx, name, s);
    }
}

fn fetch_all_orders<C: PluginHost>(cx: &mut C) -> Result<Vec<Order>, String> {
    let mut all = Vec::new();
    let mut page = 1usize;
    loop {
        let res = list_orders(
            cx,
            &OrderFilter {
                page,
                per_page: 200,
                ..Default::default()
            },
        )?;
        let n = res.orders.len();
        all.extend(res.orders);
        if n < 200 || (all.len() as i64) >= res.total {
            break;
        }
        page += 1;
    }
    Ok(all)
}

fn fetch_all_products<C: PluginHost>(cx: &mut C) -> Result<Vec<Product>, String> {
    let mut all = Vec::new();
    let mut page = 1usize;
    loop {
        let res = list_products(
            cx,
            &ProductFilter {
                page,
                per_page: 200,
                ..Default::default()
            },
        )?;
        let n = res.products.len();
        all.extend(res.products);
        if n < 200 || (all.len() as i64) >= res.total {
            break;
        }
        page += 1;
    }
    Ok(all)
}

fn order_in_date_window(order: &Order, after: Option<&str>, before: Option<&str>) -> bool {
    let day = if order.created_at.len() >= 10 {
        &order.created_at[..10]
    } else {
        order.created_at.as_str()
    };
    if let Some(min) = after
        && day < min
    {
        return false;
    }
    if let Some(max) = before
        && day > max
    {
        return false;
    }
    true
}

fn is_reportable_status(status: &str) -> bool {
    !matches!(status, "cancelled" | "failed" | "trash" | "checkout-draft")
}

// --- Persisted Admin Inbox Notes ---

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AdminNoteAction {
    id: i64,
    name: String,
    label: String,
    query: String,
    status: String,
    actioned_text: String,
    nonce_action: Option<String>,
    nonce_name: Option<String>,
    url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AdminNote {
    id: i64,
    name: String,
    #[serde(rename = "type")]
    note_type: String,
    locale: String,
    title: String,
    content: String,
    content_data: JsonValue,
    status: String,
    source: String,
    date_created: String,
    date_reminder: Option<String>,
    is_snoozable: bool,
    actions: Vec<AdminNoteAction>,
    layout: String,
    image: String,
    is_deleted: bool,
    is_read: bool,
}

fn load_admin_notes<C: PluginHost>(cx: &mut C) -> Vec<AdminNote> {
    if let Some(notes) = read_json_option::<_, Vec<AdminNote>>(cx, OPTION_ADMIN_NOTES) {
        return notes;
    }
    let now = to_iso_datetime(&now_utc_str(cx));
    let admin_settings = cx.host_admin_url("admin.php?page=wc-settings");
    let default_notes = vec![AdminNote {
        id: 1,
        name: "wc-admin-welcome-note".into(),
        note_type: "info".into(),
        locale: "en_US".into(),
        title: "Welcome to your store!".into(),
        content: "Manage products, orders, shipping, taxes, and analytics directly from your Commerce dashboard.".into(),
        content_data: json!({}),
        status: "unactioned".into(),
        source: "woocommerce-core".into(),
        date_created: now,
        date_reminder: None,
        is_snoozable: false,
        actions: vec![AdminNoteAction {
            id: 1,
            name: "welcome-settings".into(),
            label: "Store settings".into(),
            query: admin_settings.clone(),
            status: "unactioned".into(),
            actioned_text: String::new(),
            nonce_action: None,
            nonce_name: None,
            url: admin_settings,
        }],
        layout: "plain".into(),
        image: String::new(),
        is_deleted: false,
        is_read: false,
    }];
    write_json_option(cx, OPTION_ADMIN_NOTES, &default_notes);
    default_notes
}

fn note_to_json(note: &AdminNote, site_url: &str) -> JsonValue {
    let base = site_url.trim_end_matches('/');
    json!({
        "id": note.id,
        "name": note.name,
        "type": note.note_type,
        "locale": note.locale,
        "title": note.title.replace("WooCommerce", "Commerce"),
        "content": note.content.replace("WooCommerce", "Commerce"),
        "content_data": note.content_data,
        "status": note.status,
        "source": note.source,
        "date_created": note.date_created,
        "date_created_gmt": note.date_created,
        "date_reminder": note.date_reminder,
        "date_reminder_gmt": note.date_reminder,
        "is_snoozable": note.is_snoozable,
        "actions": note.actions,
        "layout": note.layout,
        "image": note.image,
        "is_deleted": note.is_deleted,
        "is_read": note.is_read,
        "_links": {
            "self": [{
                "href": format!("{base}/wp-json/wc-analytics/admin/notes/{}", note.id),
                "targetHints": { "allow": ["GET", "POST", "PUT", "PATCH", "DELETE"] }
            }],
            "collection": [{
                "href": format!("{base}/wp-json/wc-analytics/admin/notes")
            }]
        }
    })
}

fn handle_notes_subroute<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    sub: &[&str],
    site_url: &str,
) -> PluginRestResponse {
    let mut notes = load_admin_notes(cx);
    match (req.method.as_str(), sub) {
        ("GET", []) => {
            let status_filter = req.query_str("status").unwrap_or_default();
            let type_filter = req.query_str("type").unwrap_or_default();
            let page = query_usize(req, "page", 1, 1, 1000);
            let per_page = query_usize(req, "per_page", 10, 1, 100);
            let mut filtered: Vec<&AdminNote> = notes
                .iter()
                .filter(|n| !n.is_deleted)
                .filter(|n| {
                    status_filter.is_empty()
                        || status_filter
                            .split(',')
                            .any(|s| s.trim().eq_ignore_ascii_case(&n.status))
                })
                .filter(|n| {
                    type_filter.is_empty()
                        || type_filter
                            .split(',')
                            .any(|t| t.trim().eq_ignore_ascii_case(&n.note_type))
                })
                .collect();
            let total = filtered.len() as i64;
            let start = (page - 1).saturating_mul(per_page);
            let slice: Vec<JsonValue> = if start >= filtered.len() {
                Vec::new()
            } else {
                filtered
                    .drain(start..)
                    .take(per_page)
                    .map(|n| note_to_json(n, site_url))
                    .collect()
            };
            json_list_paged(JsonValue::Array(slice), total, per_page)
        }
        ("GET", [id_str]) => {
            let Ok(id) = id_str.parse::<i64>() else {
                return json_err(400, "rest_invalid_param", "Invalid note ID.");
            };
            match notes.iter().find(|n| n.id == id && !n.is_deleted) {
                Some(n) => json_ok(200, note_to_json(n, site_url)),
                None => json_err(404, "woocommerce_note_invalid_id", "Note not found."),
            }
        }
        ("DELETE" | "POST", ["delete", "all"]) => {
            let mut deleted = Vec::new();
            for n in &mut notes {
                if !n.is_deleted {
                    n.is_deleted = true;
                    deleted.push(note_to_json(n, site_url));
                }
            }
            write_json_option(cx, OPTION_ADMIN_NOTES, &notes);
            json_ok(200, JsonValue::Array(deleted))
        }
        ("DELETE" | "POST", ["delete", id_str]) => {
            let Ok(id) = id_str.parse::<i64>() else {
                return json_err(400, "rest_invalid_param", "Invalid note ID.");
            };
            if let Some(n) = notes.iter_mut().find(|n| n.id == id) {
                n.is_deleted = true;
                let out = note_to_json(n, site_url);
                write_json_option(cx, OPTION_ADMIN_NOTES, &notes);
                json_ok(200, out)
            } else {
                json_err(404, "woocommerce_note_invalid_id", "Note not found.")
            }
        }
        ("POST" | "PUT", ["update"]) => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return r,
            };
            let ids: HashSet<i64> = body
                .get("noteIds")
                .and_then(JsonValue::as_array)
                .map(|a| a.iter().filter_map(JsonValue::as_i64).collect())
                .unwrap_or_default();
            let mut updated = Vec::new();
            for n in &mut notes {
                if ids.is_empty() || ids.contains(&n.id) {
                    if let Some(st) = body.get("status").and_then(JsonValue::as_str) {
                        n.status = st.to_owned();
                    }
                    if let Some(read) = body.get("is_read").and_then(JsonValue::as_bool) {
                        n.is_read = read;
                    }
                    updated.push(note_to_json(n, site_url));
                }
            }
            write_json_option(cx, OPTION_ADMIN_NOTES, &notes);
            json_ok(200, JsonValue::Array(updated))
        }
        ("PUT" | "POST" | "PATCH", [id_str]) => {
            let Ok(id) = id_str.parse::<i64>() else {
                return json_err(400, "rest_invalid_param", "Invalid note ID.");
            };
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return r,
            };
            if let Some(n) = notes.iter_mut().find(|n| n.id == id) {
                if let Some(st) = body.get("status").and_then(JsonValue::as_str) {
                    n.status = st.to_owned();
                }
                if let Some(read) = body.get("is_read").and_then(JsonValue::as_bool) {
                    n.is_read = read;
                }
                if let Some(del) = body.get("is_deleted").and_then(JsonValue::as_bool) {
                    n.is_deleted = del;
                }
                if let Some(rem) = body.get("date_reminder").and_then(JsonValue::as_str) {
                    n.date_reminder = Some(rem.to_owned());
                }
                let out = note_to_json(n, site_url);
                write_json_option(cx, OPTION_ADMIN_NOTES, &notes);
                json_ok(200, out)
            } else {
                json_err(404, "woocommerce_note_invalid_id", "Note not found.")
            }
        }
        ("DELETE", [id_str]) => {
            let Ok(id) = id_str.parse::<i64>() else {
                return json_err(400, "rest_invalid_param", "Invalid note ID.");
            };
            if let Some(n) = notes.iter_mut().find(|n| n.id == id) {
                n.is_deleted = true;
                let out = note_to_json(n, site_url);
                write_json_option(cx, OPTION_ADMIN_NOTES, &notes);
                json_ok(200, out)
            } else {
                json_err(404, "woocommerce_note_invalid_id", "Note not found.")
            }
        }
        ("POST", [note_id_str, "action", action_id_str]) => {
            let (Ok(note_id), Ok(action_id)) =
                (note_id_str.parse::<i64>(), action_id_str.parse::<i64>())
            else {
                return json_err(400, "rest_invalid_param", "Invalid note or action ID.");
            };
            if let Some(n) = notes.iter_mut().find(|n| n.id == note_id) {
                n.status = "actioned".into();
                n.is_read = true;
                for a in &mut n.actions {
                    if a.id == action_id {
                        a.status = "actioned".into();
                    }
                }
                let out = note_to_json(n, site_url);
                write_json_option(cx, OPTION_ADMIN_NOTES, &notes);
                json_ok(200, out)
            } else {
                json_err(404, "woocommerce_note_invalid_id", "Note not found.")
            }
        }
        _ => json_err(404, "rest_no_route", "No admin notes route matched."),
    }
}

// ============================================================================
// `/wp-json/wc-analytics/*` CONTROLLER
// ============================================================================

/// Handle `/wp-json/wc-analytics/*` REST API requests.
pub fn handle_wc_analytics<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> Option<PluginRestResponse> {
    if req.method == "OPTIONS" {
        return Some(json_ok(200, json!({"ok": true})));
    }
    if let Err(resp) = require_wc_admin_cap(cx, req) {
        return Some(resp);
    }
    if let Err(e) = ensure_schema(cx) {
        return Some(json_err(500, "wprs_commerce_db_error", &e));
    }

    let sub = req
        .route
        .strip_prefix("/wc-analytics")
        .unwrap_or("")
        .trim_matches('/');
    let segs: Vec<&str> = if sub.is_empty() {
        Vec::new()
    } else {
        sub.split('/').collect()
    };

    let settings = load_settings(cx);
    let site_url = cx.host_site_url();

    match segs.as_slice() {
        [] if req.method == "GET" => Some(json_ok(
            200,
            json!({
                "namespace": "wc-analytics",
                "routes": [
                    "/wc-analytics/reports/revenue/stats",
                    "/wc-analytics/reports/orders",
                    "/wc-analytics/reports/orders/stats",
                    "/wc-analytics/reports/products",
                    "/wc-analytics/reports/products/stats",
                    "/wc-analytics/reports/variations",
                    "/wc-analytics/reports/variations/stats",
                    "/wc-analytics/reports/categories",
                    "/wc-analytics/reports/coupons",
                    "/wc-analytics/reports/coupons/stats",
                    "/wc-analytics/reports/taxes",
                    "/wc-analytics/reports/taxes/stats",
                    "/wc-analytics/reports/downloads",
                    "/wc-analytics/reports/downloads/stats",
                    "/wc-analytics/reports/stock",
                    "/wc-analytics/reports/stock/stats",
                    "/wc-analytics/reports/customers",
                    "/wc-analytics/reports/customers/stats",
                    "/wc-analytics/imports/status",
                    "/wc-analytics/imports/trigger",
                    "/wc-analytics/reports/performance-indicators",
                    "/wc-analytics/reports/performance-indicators/allowed",
                    "/wc-analytics/leaderboards",
                    "/wc-analytics/leaderboards/allowed",
                    "/wc-analytics/products",
                    "/wc-analytics/orders",
                    "/wc-analytics/customers",
                    "/wc-analytics/taxes",
                    "/wc-analytics/data/countries",
                    "/wc-analytics/admin/notes",
                    "/wc-analytics/activity-panel/counts"
                ]
            }),
        )),

        // --- Reports ---
        ["reports", "revenue", "stats"] | ["reports", "orders", "stats"] if req.method == "GET" => {
            Some(handle_revenue_or_orders_stats(cx, req, &settings))
        }
        ["reports", "orders"] if req.method == "GET" => {
            Some(handle_reports_orders(cx, req, &settings))
        }
        ["reports", "products"] if req.method == "GET" => {
            Some(handle_reports_products(cx, req, &settings, &site_url))
        }
        ["reports", "products", "stats"] if req.method == "GET" => {
            Some(handle_reports_products_stats(cx, req, &settings, false))
        }
        ["reports", "variations"] if req.method == "GET" => {
            Some(handle_reports_variations(cx, req, &settings, &site_url))
        }
        ["reports", "variations", "stats"] if req.method == "GET" => {
            Some(handle_reports_products_stats(cx, req, &settings, true))
        }
        ["reports", "categories"] if req.method == "GET" => {
            Some(handle_reports_categories(cx, req, &settings))
        }
        ["reports", "coupons"] if req.method == "GET" => {
            Some(handle_reports_coupons(cx, req, &settings))
        }
        ["reports", "coupons", "stats"] if req.method == "GET" => {
            Some(handle_reports_coupons_stats(cx, req, &settings))
        }
        ["reports", "taxes"] if req.method == "GET" => {
            Some(handle_reports_taxes(cx, req, &settings))
        }
        ["reports", "taxes", "stats"] if req.method == "GET" => {
            Some(handle_reports_taxes_stats(cx, req, &settings))
        }
        ["reports", "downloads"] if req.method == "GET" => {
            Some(handle_reports_downloads(cx, req, &site_url))
        }
        ["reports", "downloads", "stats"] if req.method == "GET" => {
            Some(handle_reports_downloads_stats(cx, req))
        }
        ["reports", "stock"] if req.method == "GET" => {
            Some(handle_reports_stock(cx, req, &settings, &site_url))
        }
        ["reports", "stock", "stats"] if req.method == "GET" => {
            Some(handle_reports_stock_stats(cx, &settings))
        }
        ["imports", "status"] if req.method == "GET" => Some(handle_imports_status(cx)),
        ["imports", "trigger"] if req.method == "POST" => {
            let now = now_utc_str(cx);
            let _ = wprs_sdk::options::update_option(cx, OPTION_ANALYTICS_LAST_IMPORT, now);
            Some(handle_imports_status(cx))
        }
        ["reports", "customers"] if req.method == "GET" => {
            Some(handle_reports_customers(cx, req, &settings, &site_url))
        }
        ["reports", "customers", "stats"] if req.method == "GET" => {
            Some(handle_reports_customers_stats(cx, &settings, &site_url))
        }
        ["reports", "performance-indicators", "allowed"] if req.method == "GET" => Some(json_ok(
            200,
            JsonValue::Array(allowed_performance_indicators(&site_url)),
        )),
        ["reports", "performance-indicators"] if req.method == "GET" => {
            Some(handle_performance_indicators(cx, req, &settings, &site_url))
        }
        ["reports", "import", "status"] | ["imports", "status"] if req.method == "GET" => {
            Some(json_ok(
                200,
                json!({
                    "is_importing": false,
                    "customers": { "imported": 0, "total": 0 },
                    "orders": { "imported": 0, "total": 0 }
                }),
            ))
        }
        ["reports", "import", "totals"] if req.method == "GET" => {
            Some(json_ok(200, json!({ "customers": 0, "orders": 0 })))
        }
        ["reports", "import"]
        | ["reports", "import", "cancel"]
        | ["reports", "import", "delete"]
        | ["imports", "trigger"]
        | ["imports", "retry-failed"]
            if req.method == "POST" =>
        {
            Some(json_ok(
                200,
                json!({ "status": "success", "message": "Import synchronized." }),
            ))
        }

        // --- Leaderboards ---
        ["leaderboards", "allowed"] if req.method == "GET" => {
            Some(json_ok(200, JsonValue::Array(allowed_leaderboards())))
        }
        ["leaderboards"] if req.method == "GET" => {
            Some(handle_leaderboards(cx, req, None, &settings))
        }
        ["leaderboards", lb_id] if req.method == "GET" => {
            Some(handle_leaderboards(cx, req, Some(lb_id), &settings))
        }

        // --- Data Collections under wc-analytics ---
        ["products"] if req.method == "GET" => {
            Some(handle_analytics_products(cx, req, &settings, &site_url))
        }
        ["products", "categories"] if req.method == "GET" => match list_categories(cx) {
            Ok(cats) => {
                let arr: Vec<JsonValue> = cats
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.id,
                            "name": c.name,
                            "slug": c.slug,
                            "parent": c.parent_id,
                            "description": c.description,
                            "count": c.count,
                        })
                    })
                    .collect();
                let total = arr.len() as i64;
                Some(json_list_paged(JsonValue::Array(arr), total, 100))
            }
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["products", "low-in-stock"] if req.method == "GET" => {
            Some(handle_low_in_stock_products(cx, req, &settings, &site_url))
        }
        ["products", "count-low-in-stock"] if req.method == "GET" => {
            Some(handle_count_low_in_stock(cx, &settings))
        }
        ["products", "reviews"] if req.method == "GET" => match list_reviews(cx, None, None) {
            Ok(revs) => {
                let page = query_usize(req, "page", 1, 1, 1000);
                let per_page = query_usize(req, "per_page", 10, 1, 100);
                let total = revs.len() as i64;
                let start = (page - 1).saturating_mul(per_page);
                let items: Vec<JsonValue> = revs
                    .iter()
                    .skip(start)
                    .take(per_page)
                    .map(review_to_wc_json)
                    .collect();
                Some(json_list_paged(JsonValue::Array(items), total, per_page))
            }
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["products", id_str] if req.method == "GET" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid product ID."));
            };
            match (get_product(cx, id), list_categories(cx)) {
                (Ok(Some(p)), Ok(cats)) => Some(json_ok(
                    200,
                    product_to_wc_json(&p, &site_url, &settings, &cats),
                )),
                (Ok(None), Ok(_)) => Some(json_err(
                    404,
                    "woocommerce_rest_product_invalid_id",
                    "Product not found.",
                )),
                (Err(e), _) | (_, Err(e)) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["orders"] if req.method == "GET" => Some(handle_analytics_orders(cx, req, &settings)),
        ["orders", id_str] if req.method == "GET" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid order ID."));
            };
            match get_order(cx, id) {
                Ok(Some(o)) => Some(json_ok(200, order_to_wc_json(&o, &settings))),
                Ok(None) => Some(json_err(
                    404,
                    "woocommerce_rest_shop_order_invalid_id",
                    "Order not found.",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["customers"] if req.method == "GET" => {
            Some(handle_reports_customers(cx, req, &settings, &site_url))
        }
        ["customers", id_str] if req.method == "GET" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid customer ID."));
            };
            let rows = build_customer_analytics_rows(cx, &settings, &site_url).unwrap_or_default();
            match rows
                .into_iter()
                .find(|r| r.get("id").and_then(JsonValue::as_i64) == Some(id))
            {
                Some(row) => Some(json_ok(200, row)),
                None => Some(json_err(
                    404,
                    "woocommerce_rest_customer_invalid_id",
                    "Customer not found.",
                )),
            }
        }
        ["coupons"] if req.method == "GET" => match list_coupons(cx) {
            Ok(coupons) => {
                let total = coupons.len() as i64;
                let arr: Vec<JsonValue> = coupons
                    .iter()
                    .map(|c| coupon_to_wc_json(c, &settings))
                    .collect();
                Some(json_list_paged(JsonValue::Array(arr), total, 100))
            }
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["taxes"] if req.method == "GET" => match list_tax_rates(cx) {
            Ok(rates) => {
                let page = query_usize(req, "page", 1, 1, 1000);
                let per_page = query_usize(req, "per_page", 100, 1, 100);
                let total = rates.len() as i64;
                let start = (page - 1).saturating_mul(per_page);
                let arr: Vec<JsonValue> = rates
                    .iter()
                    .skip(start)
                    .take(per_page)
                    .map(tax_rate_to_wc_json)
                    .collect();
                Some(json_list_paged(JsonValue::Array(arr), total, per_page))
            }
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["variations"] if req.method == "GET" => {
            let products = fetch_all_products(cx).unwrap_or_default();
            let mut out = Vec::new();
            for p in &products {
                if let Ok(vars) = list_variations(cx, p.id) {
                    for v in &vars {
                        out.push(variation_to_wc_json(v, &settings));
                    }
                }
            }
            let total = out.len() as i64;
            Some(json_list_paged(JsonValue::Array(out), total, 100))
        }
        ["data", "countries"] if req.method == "GET" => Some(handle_analytics_countries(&site_url)),
        ["data", "countries", "locales"] if req.method == "GET" => Some(json_ok(200, json!({}))),
        ["data", "countries", code] if req.method == "GET" => {
            Some(handle_analytics_country_single(code, &site_url))
        }
        ["activity-panel", "counts"] if req.method == "GET" => {
            Some(handle_activity_panel_counts(cx, &settings))
        }
        ["admin", "notes", rest @ ..] => Some(handle_notes_subroute(cx, req, rest, &site_url)),
        ["settings", group_id] => Some(handle_analytics_settings(
            cx, req, group_id, None, &site_url,
        )),
        ["settings", group_id, setting_id] => Some(handle_analytics_settings(
            cx,
            req,
            group_id,
            Some(setting_id),
            &site_url,
        )),
        _ => Some(json_err(
            404,
            "rest_no_route",
            &format!("No wc-analytics route matched {} {}", req.method, req.route),
        )),
    }
}

// --- `/wc-analytics` Report Handlers ---

fn handle_revenue_or_orders_stats<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let (after, before, start_date, end_date) = resolve_analytics_dates(req);
    let interval = req
        .query_str("interval")
        .unwrap_or_else(|| "day".into())
        .trim()
        .to_ascii_lowercase();
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 10, 1, 100);
    let asc = query_order_asc(req, false);

    let dash = match compute_analytics(cx, after.as_deref(), before.as_deref()) {
        Ok(d) => d,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let all_orders = fetch_all_orders(cx).unwrap_or_default();
    let cur = &settings.currency;

    // Aggregate per-interval extra metrics (coupons, unique customers) from orders
    let mut bucket_daily: BTreeMap<String, DailyRevenuePoint> = BTreeMap::new();
    let mut bucket_coupons_cents: HashMap<String, i64> = HashMap::new();
    let mut bucket_coupons_count: HashMap<String, i64> = HashMap::new();
    let mut bucket_customers: HashMap<String, HashSet<String>> = HashMap::new();
    let mut total_customers_set: HashSet<String> = HashSet::new();
    let mut total_coupons_count: i64 = 0;

    for pt in &dash.daily {
        if let Ok(d) = NaiveDate::parse_from_str(&pt.date, "%Y-%m-%d") {
            let (key, _, _) = interval_bucket(d, &interval);
            let entry = bucket_daily
                .entry(key.clone())
                .or_insert_with(|| DailyRevenuePoint {
                    date: key,
                    ..Default::default()
                });
            entry.orders_count += pt.orders_count;
            entry.gross_sales_cents += pt.gross_sales_cents;
            entry.net_sales_cents += pt.net_sales_cents;
            entry.tax_cents += pt.tax_cents;
            entry.shipping_cents += pt.shipping_cents;
            entry.refunds_cents += pt.refunds_cents;
            entry.items_sold += pt.items_sold;
        }
    }

    for o in &all_orders {
        if !is_reportable_status(&o.status)
            || !order_in_date_window(o, after.as_deref(), before.as_deref())
        {
            continue;
        }
        let cust_key = if o.customer_id > 0 {
            format!("u:{}", o.customer_id)
        } else if !o.customer_email.is_empty() {
            format!("e:{}", o.customer_email.to_ascii_lowercase())
        } else {
            format!("o:{}", o.id)
        };
        total_customers_set.insert(cust_key.clone());
        let coupon_n = o.coupons.len() as i64;
        total_coupons_count += coupon_n;

        if o.created_at.len() >= 10
            && let Ok(d) = NaiveDate::parse_from_str(&o.created_at[..10], "%Y-%m-%d")
        {
            let (key, _, _) = interval_bucket(d, &interval);
            *bucket_coupons_cents.entry(key.clone()).or_insert(0) += o.discount_total_cents;
            *bucket_coupons_count.entry(key.clone()).or_insert(0) += coupon_n;
            bucket_customers.entry(key).or_default().insert(cust_key);
        }
    }

    let mut buckets = enumerate_interval_buckets(start_date, end_date, &interval);
    if !asc {
        buckets.reverse();
    }
    let total_intervals = buckets.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let page_intervals: Vec<JsonValue> = buckets
        .into_iter()
        .skip(start)
        .take(per_page)
        .map(|(key, b_start, b_end)| {
            let pt = bucket_daily.get(&key).cloned().unwrap_or_default();
            let c_cents = *bucket_coupons_cents.get(&key).unwrap_or(&0);
            let c_count = *bucket_coupons_count.get(&key).unwrap_or(&0);
            let cust_cnt = bucket_customers.get(&key).map_or(0, HashSet::len) as i64;
            let avg_items = if pt.orders_count > 0 {
                round2(pt.items_sold as f64 / pt.orders_count as f64)
            } else {
                0.0
            };
            let avg_order = if pt.orders_count > 0 {
                round2(cents_to_amount(pt.net_sales_cents, cur) / pt.orders_count as f64)
            } else {
                0.0
            };
            let gross = cents_to_amount(pt.gross_sales_cents, cur);
            let net = cents_to_amount(pt.net_sales_cents, cur);
            let date_start = format_date_start(b_start);
            let date_end = format_date_end(b_end);
            json!({
                "interval": key,
                "date_start": date_start,
                "date_start_gmt": date_start,
                "date_end": date_end,
                "date_end_gmt": date_end,
                "subtotals": {
                    "orders_count": pt.orders_count,
                    "num_items_sold": pt.items_sold,
                    "gross_sales": gross,
                    "total_sales": gross,
                    "coupons": cents_to_amount(c_cents, cur),
                    "coupons_count": c_count,
                    "refunds": cents_to_amount(pt.refunds_cents, cur),
                    "taxes": cents_to_amount(pt.tax_cents, cur),
                    "shipping": cents_to_amount(pt.shipping_cents, cur),
                    "net_revenue": net,
                    "avg_items_per_order": avg_items,
                    "avg_order_value": avg_order,
                    "total_customers": cust_cnt,
                    "segments": []
                }
            })
        })
        .collect();

    let avg_items_per_order = if dash.total_orders > 0 {
        round2(dash.total_items as f64 / dash.total_orders as f64)
    } else {
        0.0
    };
    let avg_order_value = cents_to_amount(dash.avg_order_value_cents, cur);
    let gross_sales = cents_to_amount(dash.gross_sales_cents, cur);
    let net_revenue = cents_to_amount(dash.net_sales_cents, cur);
    let products_count = dash.top_products.len() as i64;

    let body = json!({
        "totals": {
            "orders_count": dash.total_orders,
            "num_items_sold": dash.total_items,
            "gross_sales": gross_sales,
            "total_sales": gross_sales,
            "coupons": cents_to_amount(dash.total_discount_cents, cur),
            "coupons_count": total_coupons_count,
            "refunds": cents_to_amount(dash.total_refunds_cents, cur),
            "taxes": cents_to_amount(dash.total_tax_cents, cur),
            "shipping": cents_to_amount(dash.total_shipping_cents, cur),
            "net_revenue": net_revenue,
            "avg_items_per_order": avg_items_per_order,
            "avg_order_value": avg_order_value,
            "total_customers": total_customers_set.len() as i64,
            "products": products_count,
            "segments": []
        },
        "intervals": page_intervals
    });
    json_list_paged(body, total_intervals, per_page)
}

fn handle_reports_orders<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let (after, before, _, _) = resolve_analytics_dates(req);
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 25, 1, 100);
    let cur = &settings.currency;

    let mut orders = match fetch_all_orders(cx) {
        Ok(o) => o,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    orders.retain(|o| order_in_date_window(o, after.as_deref(), before.as_deref()));
    if let Some(status_is) = req.query_str("status_is") {
        let wanted: Vec<String> = status_is
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if !wanted.is_empty() {
            orders.retain(|o| wanted.contains(&o.status.to_ascii_lowercase()));
        }
    }

    // Track per-customer order counts for `returning_customer`
    let mut cust_order_counts: HashMap<String, usize> = HashMap::new();
    for o in &orders {
        let k = o.customer_email.to_ascii_lowercase();
        if !k.is_empty() {
            *cust_order_counts.entry(k).or_insert(0) += 1;
        }
    }

    let total = orders.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let rows: Vec<JsonValue> = orders
        .into_iter()
        .skip(start)
        .take(per_page)
        .map(|o| {
            let num_items_sold: i64 = o.items.iter().map(|i| i64::from(i.quantity)).sum();
            let net_cents = (o.total_cents
                - o.tax_total_cents
                - o.shipping_total_cents
                - o.refunded_total_cents)
                .max(0);
            let returning = cust_order_counts
                .get(&o.customer_email.to_ascii_lowercase())
                .is_some_and(|&c| c > 1);
            let products: Vec<JsonValue> = o
                .items
                .iter()
                .map(|i| json!({ "id": i.product_id, "name": i.name, "quantity": i.quantity }))
                .collect();
            let coupons: Vec<JsonValue> = o
                .coupons
                .iter()
                .map(|c| json!({ "id": 0, "code": c }))
                .collect();
            let date_iso = to_iso_datetime(&o.created_at);
            json!({
                "order_id": o.id,
                "order_number": o.order_number,
                "parent_id": 0,
                "date_created": date_iso,
                "date_created_gmt": date_iso,
                "status": o.status,
                "num_items_sold": num_items_sold,
                "net_total": cents_to_amount(net_cents, cur),
                "total_sales": cents_to_amount(o.total_cents, cur),
                "customer_id": o.customer_id,
                "returning_customer": returning,
                "customer_type": if returning { "returning" } else { "new" },
                "extended_info": {
                    "products": products,
                    "coupons": coupons,
                    "customer": {
                        "name": o.billing.full_name(),
                        "email": o.customer_email,
                        "username": o.customer_email,
                    },
                    "attribution": {
                        "origin": match o.created_via.as_str() {
                            "checkout" | "store-api" => "Direct",
                            "admin" => "Admin",
                            "rest-api" => "Web admin",
                            other if !other.is_empty() => other,
                            _ => "Unknown",
                        }
                    }
                }
            })
        })
        .collect();
    json_list_paged(JsonValue::Array(rows), total, per_page)
}

fn handle_reports_products<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let (after, before, _, _) = resolve_analytics_dates(req);
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 25, 1, 100);
    let cur = &settings.currency;
    let base = site_url.trim_end_matches('/');

    let dash = match compute_analytics(cx, after.as_deref(), before.as_deref()) {
        Ok(d) => d,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let all_products = fetch_all_products(cx).unwrap_or_default();
    let prod_map: HashMap<i64, &Product> = all_products.iter().map(|p| (p.id, p)).collect();

    let total = dash.top_products.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let rows: Vec<JsonValue> = dash
        .top_products
        .iter()
        .skip(start)
        .take(per_page)
        .map(|row| {
            let prod = prod_map.get(&row.product_id).copied();
            let variations: Vec<i64> = prod
                .and_then(|p| list_variations(cx, p.id).ok())
                .map(|vs| vs.into_iter().map(|v| v.id).collect())
                .unwrap_or_default();
            let price = prod.map_or(0.0, |p| cents_to_amount(p.active_price_cents(), cur));
            let permalink = prod.map_or_else(
                || format!("{base}/product/{}/", row.product_id),
                |p| format!("{base}/product/{}/", p.slug),
            );
            json!({
                "product_id": row.product_id,
                "items_sold": row.items_sold,
                "net_revenue": cents_to_amount(row.net_revenue_cents, cur),
                "orders_count": row.orders_count,
                "extended_info": {
                    "name": row.name,
                    "price": price,
                    "image": prod.map_or("", |p| p.image_url.as_str()),
                    "permalink": permalink,
                    "category_ids": prod.map_or_else(Vec::new, |p| p.category_ids.clone()),
                    "stock_status": prod.map_or("instock", |p| p.stock_status.as_str()),
                    "stock_quantity": prod.map_or(0, |p| p.stock_quantity),
                    "low_stock_amount": settings.low_stock_threshold,
                    "variations": variations,
                    "sku": row.sku
                }
            })
        })
        .collect();
    json_list_paged(JsonValue::Array(rows), total, per_page)
}

fn handle_reports_products_stats<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
    variations_only: bool,
) -> PluginRestResponse {
    let (after, before, start_date, end_date) = resolve_analytics_dates(req);
    let interval = req
        .query_str("interval")
        .unwrap_or_else(|| "day".into())
        .trim()
        .to_ascii_lowercase();
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 10, 1, 100);
    let asc = query_order_asc(req, false);
    let cur = &settings.currency;

    let orders = match fetch_all_orders(cx) {
        Ok(o) => o,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };

    let mut total_items_sold = 0i64;
    let mut total_net_cents = 0i64;
    let mut total_order_ids: HashSet<i64> = HashSet::new();
    let mut total_product_ids: HashSet<i64> = HashSet::new();
    let mut total_variation_ids: HashSet<i64> = HashSet::new();

    #[derive(Default)]
    struct BucketAcc {
        items_sold: i64,
        net_cents: i64,
        order_ids: HashSet<i64>,
        product_ids: HashSet<i64>,
        variation_ids: HashSet<i64>,
    }
    let mut per_bucket: HashMap<String, BucketAcc> = HashMap::new();

    for o in &orders {
        if !is_reportable_status(&o.status)
            || !order_in_date_window(o, after.as_deref(), before.as_deref())
        {
            continue;
        }
        let b_key = o
            .created_at
            .get(..10)
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            .map(|d| interval_bucket(d, &interval).0);
        for item in &o.items {
            if variations_only && item.variation_id <= 0 {
                continue;
            }
            let qty = i64::from(item.quantity);
            total_items_sold += qty;
            total_net_cents += item.total_cents;
            total_order_ids.insert(o.id);
            if item.product_id > 0 {
                total_product_ids.insert(item.product_id);
            }
            if item.variation_id > 0 {
                total_variation_ids.insert(item.variation_id);
            }
            if let Some(ref key) = b_key {
                let acc = per_bucket.entry(key.clone()).or_default();
                acc.items_sold += qty;
                acc.net_cents += item.total_cents;
                acc.order_ids.insert(o.id);
                if item.product_id > 0 {
                    acc.product_ids.insert(item.product_id);
                }
                if item.variation_id > 0 {
                    acc.variation_ids.insert(item.variation_id);
                }
            }
        }
    }

    let mut buckets = enumerate_interval_buckets(start_date, end_date, &interval);
    if !asc {
        buckets.reverse();
    }
    let total_intervals = buckets.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let intervals: Vec<JsonValue> = buckets
        .into_iter()
        .skip(start)
        .take(per_page)
        .map(|(key, b_start, b_end)| {
            let acc = per_bucket.get(&key);
            let date_start = format_date_start(b_start);
            let date_end = format_date_end(b_end);
            let subtotals = if variations_only {
                json!({
                    "items_sold": acc.map_or(0, |a| a.items_sold),
                    "net_revenue": cents_to_amount(acc.map_or(0, |a| a.net_cents), cur),
                    "orders_count": acc.map_or(0, |a| a.order_ids.len() as i64),
                    "variations_count": acc.map_or(0, |a| a.variation_ids.len() as i64),
                    "segments": []
                })
            } else {
                json!({
                    "items_sold": acc.map_or(0, |a| a.items_sold),
                    "net_revenue": cents_to_amount(acc.map_or(0, |a| a.net_cents), cur),
                    "orders_count": acc.map_or(0, |a| a.order_ids.len() as i64),
                    "products_count": acc.map_or(0, |a| a.product_ids.len() as i64),
                    "variations_count": acc.map_or(0, |a| a.variation_ids.len() as i64),
                    "segments": []
                })
            };
            json!({
                "interval": key,
                "date_start": date_start,
                "date_start_gmt": date_start,
                "date_end": date_end,
                "date_end_gmt": date_end,
                "subtotals": subtotals
            })
        })
        .collect();

    let totals = if variations_only {
        json!({
            "items_sold": total_items_sold,
            "net_revenue": cents_to_amount(total_net_cents, cur),
            "orders_count": total_order_ids.len() as i64,
            "variations_count": total_variation_ids.len() as i64,
            "segments": []
        })
    } else {
        json!({
            "items_sold": total_items_sold,
            "net_revenue": cents_to_amount(total_net_cents, cur),
            "orders_count": total_order_ids.len() as i64,
            "products_count": total_product_ids.len() as i64,
            "variations_count": total_variation_ids.len() as i64,
            "segments": []
        })
    };

    json_list_paged(
        json!({ "totals": totals, "intervals": intervals }),
        total_intervals,
        per_page,
    )
}

fn handle_reports_variations<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let (after, before, _, _) = resolve_analytics_dates(req);
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 25, 1, 100);
    let cur = &settings.currency;
    let base = site_url.trim_end_matches('/');

    let orders = match fetch_all_orders(cx) {
        Ok(o) => o,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };

    struct VarAgg {
        variation_id: i64,
        product_id: i64,
        name: String,
        sku: String,
        items_sold: i64,
        net_cents: i64,
        orders: HashSet<i64>,
    }
    let mut map: HashMap<i64, VarAgg> = HashMap::new();
    for o in &orders {
        if !is_reportable_status(&o.status)
            || !order_in_date_window(o, after.as_deref(), before.as_deref())
        {
            continue;
        }
        for item in &o.items {
            if item.variation_id <= 0 {
                continue;
            }
            let entry = map.entry(item.variation_id).or_insert_with(|| VarAgg {
                variation_id: item.variation_id,
                product_id: item.product_id,
                name: item.name.clone(),
                sku: item.sku.clone(),
                items_sold: 0,
                net_cents: 0,
                orders: HashSet::new(),
            });
            entry.items_sold += i64::from(item.quantity);
            entry.net_cents += item.total_cents;
            entry.orders.insert(o.id);
        }
    }
    let mut list: Vec<VarAgg> = map.into_values().collect();
    list.sort_by_key(|a| std::cmp::Reverse(a.net_cents));
    let total = list.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let rows: Vec<JsonValue> = list
        .into_iter()
        .skip(start)
        .take(per_page)
        .map(|v| {
            let var_obj: Option<ProductVariation> =
                crate::catalog::get_variation(cx, v.variation_id)
                    .ok()
                    .flatten();
            let price = var_obj
                .as_ref()
                .map_or(0.0, |x| cents_to_amount(x.active_price_cents(), cur));
            json!({
                "product_id": v.product_id,
                "variation_id": v.variation_id,
                "items_sold": v.items_sold,
                "net_revenue": cents_to_amount(v.net_cents, cur),
                "orders_count": v.orders.len() as i64,
                "extended_info": {
                    "name": v.name,
                    "price": price,
                    "image": var_obj.as_ref().map_or("", |x| x.image_url.as_str()),
                    "permalink": format!("{base}/product/{}/", v.product_id),
                    "stock_status": var_obj.as_ref().map_or("instock", |x| x.stock_status.as_str()),
                    "stock_quantity": var_obj.as_ref().map_or(0, |x| x.stock_quantity),
                    "low_stock_amount": settings.low_stock_threshold,
                    "sku": v.sku,
                    "attributes": var_obj.as_ref().map_or_else(Vec::new, |x| {
                        x.attributes
                            .iter()
                            .map(|(k, val)| json!({"id": 0, "name": k, "option": val}))
                            .collect()
                    })
                }
            })
        })
        .collect();
    json_list_paged(JsonValue::Array(rows), total, per_page)
}

fn handle_reports_categories<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let (after, before, _, _) = resolve_analytics_dates(req);
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 25, 1, 100);
    let cur = &settings.currency;

    let dash = match compute_analytics(cx, after.as_deref(), before.as_deref()) {
        Ok(d) => d,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let cats: HashMap<i64, ProductCategory> = list_categories(cx)
        .unwrap_or_default()
        .into_iter()
        .map(|c| (c.id, c))
        .collect();

    let total = dash.categories.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let rows: Vec<JsonValue> = dash
        .categories
        .iter()
        .skip(start)
        .take(per_page)
        .map(|c| {
            let count = cats.get(&c.category_id).map_or(0, |x| x.count);
            json!({
                "category_id": c.category_id,
                "items_sold": c.items_sold,
                "net_revenue": cents_to_amount(c.net_revenue_cents, cur),
                "orders_count": c.items_sold.min(dash.total_orders),
                "products_count": count,
                "extended_info": {
                    "name": c.name
                }
            })
        })
        .collect();
    json_list_paged(JsonValue::Array(rows), total, per_page)
}

fn handle_reports_coupons<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let (after, before, _, _) = resolve_analytics_dates(req);
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 25, 1, 100);
    let cur = &settings.currency;

    let dash = match compute_analytics(cx, after.as_deref(), before.as_deref()) {
        Ok(d) => d,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let all_coupons = list_coupons(cx).unwrap_or_default();
    let by_code: HashMap<String, _> = all_coupons
        .into_iter()
        .map(|c| (c.code.to_ascii_lowercase(), c))
        .collect();

    let total = dash.coupons.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let rows: Vec<JsonValue> = dash
        .coupons
        .iter()
        .skip(start)
        .take(per_page)
        .map(|c| {
            let meta = by_code.get(&c.code.to_ascii_lowercase());
            let created = meta.map_or_else(String::new, |m| to_iso_datetime(&m.created_at));
            let expires = meta
                .filter(|m| !m.expires_at.is_empty())
                .map(|m| to_iso_datetime(&m.expires_at));
            json!({
                "coupon_id": meta.map_or(0, |m| m.id),
                "amount": cents_to_amount(c.total_discount_cents, cur),
                "orders_count": c.orders_count,
                "extended_info": {
                    "code": c.code,
                    "date_created": created,
                    "date_created_gmt": created,
                    "date_expires": expires,
                    "date_expires_gmt": expires,
                    "discount_type": meta.map_or("percent", |m| m.discount_type.as_str())
                }
            })
        })
        .collect();
    json_list_paged(JsonValue::Array(rows), total, per_page)
}

fn handle_reports_coupons_stats<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let (after, before, start_date, end_date) = resolve_analytics_dates(req);
    let interval = req
        .query_str("interval")
        .unwrap_or_else(|| "day".into())
        .trim()
        .to_ascii_lowercase();
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 10, 1, 100);
    let asc = query_order_asc(req, false);
    let cur = &settings.currency;

    let orders = fetch_all_orders(cx).unwrap_or_default();

    #[derive(Default)]
    struct CouponBucket {
        amount_cents: i64,
        coupons_count: i64,
        orders_count: i64,
    }
    let mut totals_amount = 0i64;
    let mut totals_coupons = 0i64;
    let mut totals_orders = 0i64;
    let mut per_bucket: HashMap<String, CouponBucket> = HashMap::new();

    for o in &orders {
        if !is_reportable_status(&o.status)
            || !order_in_date_window(o, after.as_deref(), before.as_deref())
            || o.coupons.is_empty()
        {
            continue;
        }
        let n = o.coupons.len() as i64;
        totals_amount += o.discount_total_cents;
        totals_coupons += n;
        totals_orders += 1;
        if let Some(d) = o
            .created_at
            .get(..10)
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        {
            let key = interval_bucket(d, &interval).0;
            let b = per_bucket.entry(key).or_default();
            b.amount_cents += o.discount_total_cents;
            b.coupons_count += n;
            b.orders_count += 1;
        }
    }

    let mut buckets = enumerate_interval_buckets(start_date, end_date, &interval);
    if !asc {
        buckets.reverse();
    }
    let total_intervals = buckets.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let intervals: Vec<JsonValue> = buckets
        .into_iter()
        .skip(start)
        .take(per_page)
        .map(|(key, b_start, b_end)| {
            let b = per_bucket.get(&key);
            let date_start = format_date_start(b_start);
            let date_end = format_date_end(b_end);
            json!({
                "interval": key,
                "date_start": date_start,
                "date_start_gmt": date_start,
                "date_end": date_end,
                "date_end_gmt": date_end,
                "subtotals": {
                    "amount": cents_to_amount(b.map_or(0, |x| x.amount_cents), cur),
                    "coupons_count": b.map_or(0, |x| x.coupons_count),
                    "orders_count": b.map_or(0, |x| x.orders_count),
                    "segments": []
                }
            })
        })
        .collect();

    json_list_paged(
        json!({
            "totals": {
                "amount": cents_to_amount(totals_amount, cur),
                "coupons_count": totals_coupons,
                "orders_count": totals_orders,
                "segments": []
            },
            "intervals": intervals
        }),
        total_intervals,
        per_page,
    )
}

fn handle_reports_taxes<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let (after, before, _, _) = resolve_analytics_dates(req);
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 25, 1, 100);
    let cur = &settings.currency;

    let tax_rows = match compute_tax_analytics(cx, after.as_deref(), before.as_deref()) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let rates = list_tax_rates(cx).unwrap_or_default();

    let total = tax_rows.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let rows: Vec<JsonValue> = tax_rows
        .iter()
        .enumerate()
        .skip(start)
        .take(per_page)
        .map(|(idx, r)| {
            let rate = rates.get(idx);
            let amt = cents_to_amount(r.total_tax_cents, cur);
            json!({
                "tax_rate_id": rate.map_or((idx + 1) as i64, |t| t.id),
                "name": r.tax_label,
                "tax_rate": rate.map_or(0.0, |t| t.rate_bps as f64 / 100.0),
                "country": rate.map_or("", |t| t.country.as_str()),
                "state": rate.map_or("", |t| t.state.as_str()),
                "priority": rate.map_or(1, |t| t.priority),
                "total_tax": amt,
                "order_tax": amt,
                "shipping_tax": 0.0,
                "orders_count": r.orders_count
            })
        })
        .collect();
    json_list_paged(JsonValue::Array(rows), total, per_page)
}

fn handle_reports_taxes_stats<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let (after, before, start_date, end_date) = resolve_analytics_dates(req);
    let interval = req
        .query_str("interval")
        .unwrap_or_else(|| "day".into())
        .trim()
        .to_ascii_lowercase();
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 10, 1, 100);
    let asc = query_order_asc(req, false);
    let cur = &settings.currency;

    let orders = fetch_all_orders(cx).unwrap_or_default();
    let tax_codes_count = list_tax_rates(cx).map_or(0, |v| v.len() as i64);

    #[derive(Default)]
    struct TaxBucket {
        tax_cents: i64,
        orders_count: i64,
    }
    let mut total_tax_cents = 0i64;
    let mut total_orders_count = 0i64;
    let mut per_bucket: HashMap<String, TaxBucket> = HashMap::new();

    for o in &orders {
        if !is_reportable_status(&o.status)
            || !order_in_date_window(o, after.as_deref(), before.as_deref())
            || o.tax_total_cents <= 0
        {
            continue;
        }
        total_tax_cents += o.tax_total_cents;
        total_orders_count += 1;
        if let Some(d) = o
            .created_at
            .get(..10)
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        {
            let key = interval_bucket(d, &interval).0;
            let b = per_bucket.entry(key).or_default();
            b.tax_cents += o.tax_total_cents;
            b.orders_count += 1;
        }
    }

    let mut buckets = enumerate_interval_buckets(start_date, end_date, &interval);
    if !asc {
        buckets.reverse();
    }
    let total_intervals = buckets.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let intervals: Vec<JsonValue> = buckets
        .into_iter()
        .skip(start)
        .take(per_page)
        .map(|(key, b_start, b_end)| {
            let b = per_bucket.get(&key);
            let amt = cents_to_amount(b.map_or(0, |x| x.tax_cents), cur);
            let date_start = format_date_start(b_start);
            let date_end = format_date_end(b_end);
            json!({
                "interval": key,
                "date_start": date_start,
                "date_start_gmt": date_start,
                "date_end": date_end,
                "date_end_gmt": date_end,
                "subtotals": {
                    "tax_codes": if b.is_some() { tax_codes_count.max(1) } else { 0 },
                    "total_tax": amt,
                    "order_tax": amt,
                    "shipping_tax": 0.0,
                    "orders_count": b.map_or(0, |x| x.orders_count),
                    "segments": []
                }
            })
        })
        .collect();

    let total_amt = cents_to_amount(total_tax_cents, cur);
    json_list_paged(
        json!({
            "totals": {
                "tax_codes": if total_orders_count > 0 { tax_codes_count.max(1) } else { 0 },
                "total_tax": total_amt,
                "order_tax": total_amt,
                "shipping_tax": 0.0,
                "orders_count": total_orders_count,
                "segments": []
            },
            "intervals": intervals
        }),
        total_intervals,
        per_page,
    )
}

fn handle_reports_downloads<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    site_url: &str,
) -> PluginRestResponse {
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 25, 1, 100);
    let p = cx.host_table_prefix();
    let rows = match cx.host_db_query(&format!(
        "SELECT id, product_id, download_id, file_name, file_path, order_id, customer_id, customer_email, download_count, created_at \
         FROM {p}wc_download_permissions ORDER BY id DESC"
    )) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let product_names: HashMap<i64, String> = list_products(cx, &ProductFilter::default())
        .map(|pg| pg.products)
        .unwrap_or_default()
        .into_iter()
        .map(|prod| (prod.id, prod.name))
        .collect();
    let base = site_url.trim_end_matches('/');
    let total = rows.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let items: Vec<JsonValue> = rows
        .iter()
        .skip(start)
        .take(per_page)
        .map(|r| {
            let id = row_i64(r, "id").unwrap_or(0);
            let product_id = row_i64(r, "product_id").unwrap_or(0);
            let order_id = row_i64(r, "order_id").unwrap_or(0);
            let user_id = row_i64(r, "customer_id").unwrap_or(0);
            let created = to_iso_datetime(&row_str(r, "created_at"));
            let file_name = row_str(r, "file_name");
            let product_name = product_names
                .get(&product_id)
                .cloned()
                .unwrap_or_else(|| {
                    if file_name.is_empty() {
                        format!("Product #{product_id}")
                    } else {
                        file_name.clone()
                    }
                });
            json!({
                "id": id,
                "product_id": product_id,
                "date": created,
                "date_gmt": created,
                "download_id": row_str(r, "download_id"),
                "file_name": file_name,
                "file_path": row_str(r, "file_path"),
                "order_id": order_id,
                "order_number": order_id.to_string(),
                "user_id": user_id,
                "username": row_str(r, "customer_email"),
                "ip_address": "",
                "_links": {
                    "product": [{ "href": format!("{base}/wp-json/wc-analytics/products/{product_id}") }]
                },
                "_embedded": {
                    "product": [{
                        "id": product_id,
                        "name": product_name
                    }]
                }
            })
        })
        .collect();
    json_list_paged(JsonValue::Array(items), total, per_page)
}

fn handle_reports_downloads_stats<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> PluginRestResponse {
    let (after, before, start_date, end_date) = resolve_analytics_dates(req);
    let interval = req
        .query_str("interval")
        .unwrap_or_else(|| "day".into())
        .trim()
        .to_ascii_lowercase();
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 10, 1, 100);
    let asc = query_order_asc(req, false);

    let p = cx.host_table_prefix();
    let rows = cx
        .host_db_query(&format!(
            "SELECT download_count, created_at FROM {p}wc_download_permissions"
        ))
        .unwrap_or_default();

    let mut total_downloads = 0i64;
    let mut per_bucket: HashMap<String, i64> = HashMap::new();
    for r in &rows {
        let created = row_str(r, "created_at");
        let day = created.get(..10).unwrap_or("");
        if let Some(ref min) = after
            && day < min.as_str()
        {
            continue;
        }
        if let Some(ref max) = before
            && day > max.as_str()
        {
            continue;
        }
        let cnt = row_i64(r, "download_count").unwrap_or(0);
        total_downloads += cnt;
        if let Ok(d) = NaiveDate::parse_from_str(day, "%Y-%m-%d") {
            let key = interval_bucket(d, &interval).0;
            *per_bucket.entry(key).or_insert(0) += cnt;
        }
    }

    let mut buckets = enumerate_interval_buckets(start_date, end_date, &interval);
    if !asc {
        buckets.reverse();
    }
    let total_intervals = buckets.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let intervals: Vec<JsonValue> = buckets
        .into_iter()
        .skip(start)
        .take(per_page)
        .map(|(key, b_start, b_end)| {
            let date_start = format_date_start(b_start);
            let date_end = format_date_end(b_end);
            json!({
                "interval": key,
                "date_start": date_start,
                "date_start_gmt": date_start,
                "date_end": date_end,
                "date_end_gmt": date_end,
                "subtotals": {
                    "download_count": per_bucket.get(&key).copied().unwrap_or(0)
                }
            })
        })
        .collect();

    json_list_paged(
        json!({
            "totals": { "download_count": total_downloads },
            "intervals": intervals
        }),
        total_intervals,
        per_page,
    )
}

fn is_low_stock(p: &Product, threshold: i32) -> bool {
    p.manage_stock
        && p.stock_status == "instock"
        && p.stock_quantity > 0
        && p.stock_quantity <= threshold
}

fn stock_row_json(p: &Product, settings: &CommerceSettings, site_url: &str) -> JsonValue {
    let base = site_url.trim_end_matches('/');
    json!({
        "id": p.id,
        "parent_id": 0,
        "name": p.name,
        "sku": p.sku,
        "stock_status": p.stock_status,
        "stock_quantity": p.stock_quantity,
        "manage_stock": p.manage_stock,
        "low_stock_amount": settings.low_stock_threshold,
        "_links": {
            "product": [{
                "href": format!("{base}/wp-json/wc-analytics/products/{}", p.id)
            }]
        }
    })
}

fn handle_reports_stock<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 25, 1, 100);
    let filter_type = req
        .query_str("type")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();

    let mut products = match fetch_all_products(cx) {
        Ok(p) => p,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    match filter_type.as_str() {
        "outofstock" => products.retain(|p| p.stock_status == "outofstock"),
        "lowstock" => products.retain(|p| is_low_stock(p, settings.low_stock_threshold)),
        "instock" => products.retain(|p| p.stock_status == "instock"),
        "onbackorder" => products.retain(|p| p.stock_status == "onbackorder"),
        _ => {}
    }

    let total = products.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let items: Vec<JsonValue> = products
        .iter()
        .skip(start)
        .take(per_page)
        .map(|p| stock_row_json(p, settings, site_url))
        .collect();
    json_list_paged(JsonValue::Array(items), total, per_page)
}

fn handle_reports_stock_stats<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let products = match fetch_all_products(cx) {
        Ok(p) => p,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let mut lowstock = 0i64;
    let mut instock = 0i64;
    let mut outofstock = 0i64;
    let mut onbackorder = 0i64;
    for p in &products {
        match p.stock_status.as_str() {
            "outofstock" => outofstock += 1,
            "onbackorder" => onbackorder += 1,
            _ => {
                instock += 1;
                if is_low_stock(p, settings.low_stock_threshold) {
                    lowstock += 1;
                }
            }
        }
    }
    json_ok(
        200,
        json!({
            "totals": {
                "lowstock": lowstock,
                "instock": instock,
                "outofstock": outofstock,
                "onbackorder": onbackorder,
                "products": products.len() as i64
            }
        }),
    )
}

fn handle_low_in_stock_products<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 10, 1, 100);
    let products = fetch_all_products(cx).unwrap_or_default();
    let low: Vec<&Product> = products
        .iter()
        .filter(|p| p.stock_status == "outofstock" || is_low_stock(p, settings.low_stock_threshold))
        .collect();
    let total = low.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let items: Vec<JsonValue> = low
        .into_iter()
        .skip(start)
        .take(per_page)
        .map(|p| stock_row_json(p, settings, site_url))
        .collect();
    json_list_paged(JsonValue::Array(items), total, per_page)
}

fn handle_count_low_in_stock<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let products = fetch_all_products(cx).unwrap_or_default();
    let total = products
        .iter()
        .filter(|p| p.stock_status == "outofstock" || is_low_stock(p, settings.low_stock_threshold))
        .count() as i64;
    json_ok(200, json!({ "total": total }))
}

struct WpUserRecord {
    id: u64,
    login: String,
    email: String,
    display_name: String,
    registered: String,
    role: String,
}

fn parse_wp_role_label(caps_raw: &str) -> String {
    let low = caps_raw.to_ascii_lowercase();
    if low.contains("administrator") {
        "Administrator".into()
    } else if low.contains("shop_manager") {
        "Shop manager".into()
    } else if low.contains("editor") {
        "Editor".into()
    } else if low.contains("author") {
        "Author".into()
    } else if low.contains("contributor") {
        "Contributor".into()
    } else if low.contains("customer") {
        "Customer".into()
    } else if low.contains("subscriber") {
        "Subscriber".into()
    } else {
        String::new()
    }
}

fn load_wp_users_for_analytics<C: PluginHost>(cx: &mut C) -> Vec<WpUserRecord> {
    let p = cx.host_table_prefix();
    let mut roles_by_uid: HashMap<u64, String> = HashMap::new();
    let cap_key = format!("{p}capabilities");
    if let Ok(meta_rows) = cx.host_db_query(&format!(
        "SELECT user_id, meta_value FROM {p}usermeta WHERE meta_key = '{}'",
        cx.host_esc_sql(&cap_key)
    )) {
        for r in meta_rows {
            let uid = row_i64(&r, "user_id").unwrap_or(0).max(0) as u64;
            let val = row_str(&r, "meta_value");
            if uid > 0 {
                roles_by_uid.insert(uid, parse_wp_role_label(&val));
            }
        }
    }

    if let Ok(user_rows) = cx.host_db_query(&format!(
        "SELECT ID, user_login, user_email, display_name, user_registered FROM {p}users ORDER BY ID ASC LIMIT 500"
    )) && !user_rows.is_empty()
    {
        return user_rows
            .into_iter()
            .filter_map(|r| {
                let id = row_i64(&r, "ID")
                    .or_else(|| row_i64(&r, "id"))
                    .unwrap_or(0)
                    .max(0) as u64;
                if id == 0 {
                    return None;
                }
                let role = roles_by_uid.get(&id).cloned().unwrap_or_default();
                Some(WpUserRecord {
                    id,
                    login: row_str(&r, "user_login"),
                    email: row_str(&r, "user_email"),
                    display_name: row_str(&r, "display_name"),
                    registered: row_str(&r, "user_registered"),
                    role,
                })
            })
            .collect();
    }

    cx.host_list_users(500)
        .into_iter()
        .map(|u| {
            let role = roles_by_uid.get(&u.id).cloned().unwrap_or_default();
            WpUserRecord {
                id: u.id,
                login: u.login,
                email: u.email,
                display_name: u.display_name,
                registered: String::new(),
                role,
            }
        })
        .collect()
}

fn build_customer_analytics_rows<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    site_url: &str,
) -> Result<Vec<JsonValue>, String> {
    let all_orders = fetch_all_orders(cx)?;
    let profiles: Vec<CustomerProfile> = list_customer_profiles(cx, None, 1, 500)
        .map(|(v, _)| v)
        .unwrap_or_default();
    let wp_users = load_wp_users_for_analytics(cx);

    let profile_by_email: HashMap<String, &CustomerProfile> = profiles
        .iter()
        .map(|p| (p.email.to_ascii_lowercase(), p))
        .collect();
    let wp_by_id: HashMap<u64, &WpUserRecord> = wp_users.iter().map(|u| (u.id, u)).collect();
    let wp_by_email: HashMap<String, &WpUserRecord> = wp_users
        .iter()
        .filter(|u| !u.email.trim().is_empty())
        .map(|u| (u.email.trim().to_ascii_lowercase(), u))
        .collect();

    struct OrderCustomerAgg {
        email: String,
        customer_id: u64,
        first_name: String,
        last_name: String,
        country: String,
        city: String,
        state: String,
        postcode: String,
        billing_phone: String,
        shipping_phone: String,
        orders_count: i64,
        total_spent_cents: i64,
        last_active_raw: String,
        last_order_raw: Option<String>,
    }

    let mut order_aggs: BTreeMap<String, OrderCustomerAgg> = BTreeMap::new();
    for o in &all_orders {
        let email = if !o.customer_email.trim().is_empty() {
            o.customer_email.trim().to_ascii_lowercase()
        } else {
            o.billing.email.trim().to_ascii_lowercase()
        };
        if email.is_empty() {
            continue;
        }
        let reportable = is_reportable_status(&o.status);
        let entry = order_aggs
            .entry(email.clone())
            .or_insert_with(|| OrderCustomerAgg {
                email,
                customer_id: o.customer_id,
                first_name: o.billing.first_name.trim().to_owned(),
                last_name: o.billing.last_name.trim().to_owned(),
                country: o.billing.country.trim().to_owned(),
                city: o.billing.city.trim().to_owned(),
                state: o.billing.state.trim().to_owned(),
                postcode: o.billing.postcode.trim().to_owned(),
                billing_phone: o.billing.phone.trim().to_owned(),
                shipping_phone: o.shipping.phone.trim().to_owned(),
                orders_count: 0,
                total_spent_cents: 0,
                last_active_raw: o.created_at.clone(),
                last_order_raw: None,
            });
        if entry.customer_id == 0 && o.customer_id > 0 {
            entry.customer_id = o.customer_id;
        }
        if o.created_at > entry.last_active_raw {
            entry.last_active_raw = o.created_at.clone();
            if !o.billing.first_name.trim().is_empty() {
                entry.first_name = o.billing.first_name.trim().to_owned();
            }
            if !o.billing.last_name.trim().is_empty() {
                entry.last_name = o.billing.last_name.trim().to_owned();
            }
            if !o.billing.country.trim().is_empty() {
                entry.country = o.billing.country.trim().to_owned();
            }
            if !o.billing.city.trim().is_empty() {
                entry.city = o.billing.city.trim().to_owned();
            }
            if !o.billing.state.trim().is_empty() {
                entry.state = o.billing.state.trim().to_owned();
            }
            if !o.billing.postcode.trim().is_empty() {
                entry.postcode = o.billing.postcode.trim().to_owned();
            }
            if !o.billing.phone.trim().is_empty() {
                entry.billing_phone = o.billing.phone.trim().to_owned();
            }
            if !o.shipping.phone.trim().is_empty() {
                entry.shipping_phone = o.shipping.phone.trim().to_owned();
            }
        }
        if reportable {
            entry.orders_count += 1;
            entry.total_spent_cents += o.total_cents;
            if entry
                .last_order_raw
                .as_deref()
                .is_none_or(|prev| o.created_at.as_str() > prev)
            {
                entry.last_order_raw = Some(o.created_at.clone());
            }
        }
    }

    let base = site_url.trim_end_matches('/');
    let cur = &settings.currency;
    let mut rows = Vec::new();
    let mut seen_emails: HashSet<String> = HashSet::new();
    let mut seen_user_ids: HashSet<u64> = HashSet::new();
    let mut used_ids: HashSet<i64> = HashSet::new();
    let mut next_id = 1i64;
    let mut alloc_id = |preferred: Option<i64>| -> i64 {
        if let Some(p) = preferred
            && p > 0
            && used_ids.insert(p)
        {
            return p;
        }
        while used_ids.contains(&next_id) {
            next_id += 1;
        }
        let id = next_id;
        used_ids.insert(id);
        next_id += 1;
        id
    };

    for (email_key, agg) in &order_aggs {
        seen_emails.insert(email_key.clone());
        let prof = profile_by_email.get(email_key).copied();
        let linked_uid = if agg.customer_id > 0 {
            agg.customer_id
        } else if let Some(p) = prof
            && p.user_id > 0
        {
            p.user_id
        } else {
            0
        };
        let wp_user = if linked_uid > 0 {
            wp_by_id.get(&linked_uid).copied()
        } else {
            wp_by_email.get(email_key).copied()
        };
        let user_id = wp_user.map_or(linked_uid, |u| u.id);
        if user_id > 0 {
            seen_user_ids.insert(user_id);
        }

        let username = if let Some(u) = wp_user
            && !u.login.trim().is_empty()
        {
            u.login.trim().to_owned()
        } else if let Some(p) = prof
            && !p.username.trim().is_empty()
        {
            p.username.trim().to_owned()
        } else {
            String::new()
        };

        let first_name = if !agg.first_name.is_empty() {
            agg.first_name.clone()
        } else {
            prof.map_or_else(String::new, |p| p.first_name.clone())
        };
        let last_name = if !agg.last_name.is_empty() {
            agg.last_name.clone()
        } else {
            prof.map_or_else(String::new, |p| p.last_name.clone())
        };
        let full_name = format!("{first_name} {last_name}").trim().to_owned();
        let name = if !full_name.is_empty() {
            full_name
        } else if let Some(u) = wp_user
            && !u.display_name.trim().is_empty()
        {
            u.display_name.trim().to_owned()
        } else if !username.is_empty() {
            username.clone()
        } else {
            String::new()
        };

        let country = if !agg.country.is_empty() {
            agg.country.clone()
        } else {
            prof.map_or_else(String::new, |p| p.billing.country.clone())
        };
        let city = if !agg.city.is_empty() {
            agg.city.clone()
        } else {
            prof.map_or_else(String::new, |p| p.billing.city.clone())
        };
        let state = if !agg.state.is_empty() {
            agg.state.clone()
        } else {
            prof.map_or_else(String::new, |p| p.billing.state.clone())
        };
        let postcode = if !agg.postcode.is_empty() {
            agg.postcode.clone()
        } else {
            prof.map_or_else(String::new, |p| p.billing.postcode.clone())
        };
        let billing_phone = if !agg.billing_phone.is_empty() {
            agg.billing_phone.clone()
        } else {
            prof.map_or_else(String::new, |p| p.billing.phone.clone())
        };
        let shipping_phone = if !agg.shipping_phone.is_empty() {
            agg.shipping_phone.clone()
        } else {
            prof.map_or_else(String::new, |p| p.shipping.phone.clone())
        };

        let total_spend = cents_to_amount(agg.total_spent_cents, cur);
        let avg_order = if agg.orders_count > 0 {
            round2(total_spend / agg.orders_count as f64)
        } else {
            0.0
        };
        let last_active = to_iso_datetime(&agg.last_active_raw);
        let date_registered: JsonValue = if let Some(u) = wp_user
            && !u.registered.trim().is_empty()
        {
            JsonValue::String(to_iso_datetime(&u.registered))
        } else if let Some(p) = prof
            && !p.created_at.trim().is_empty()
        {
            JsonValue::String(to_iso_datetime(&p.created_at))
        } else if user_id > 0 {
            JsonValue::String(last_active.clone())
        } else {
            JsonValue::Null
        };
        let role = wp_user
            .map(|u| u.role.clone())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| {
                if user_id > 0 {
                    "Customer".into()
                } else {
                    String::new()
                }
            });

        let id = alloc_id(prof.map(|p| p.id));
        let mut row = json!({
            "id": id,
            "user_id": user_id,
            "username": username,
            "name": name,
            "first_name": first_name,
            "last_name": last_name,
            "email": agg.email,
            "country": country,
            "city": city,
            "state": state,
            "postcode": postcode,
            "billing_phone": billing_phone,
            "shipping_phone": shipping_phone,
            "date_registered": date_registered,
            "date_registered_gmt": date_registered,
            "date_last_active": last_active,
            "date_last_active_gmt": last_active,
            "date_last_order": agg.last_order_raw,
            "orders_count": agg.orders_count,
            "total_spend": total_spend,
            "avg_order_value": avg_order,
            "role": role,
        });
        if user_id > 0
            && let Some(obj) = row.as_object_mut()
        {
            obj.insert(
                "_links".into(),
                json!({
                    "customer": [{ "href": format!("{base}/wp-json/wc-analytics/customers/{id}") }],
                    "collection": [{ "href": format!("{base}/wp-json/wc-analytics/customers") }]
                }),
            );
        }
        rows.push(row);
    }

    for p in &profiles {
        let email_key = p.email.to_ascii_lowercase();
        if seen_emails.contains(&email_key) {
            continue;
        }
        seen_emails.insert(email_key.clone());
        let wp_user = if p.user_id > 0 {
            wp_by_id.get(&p.user_id).copied()
        } else {
            wp_by_email.get(&email_key).copied()
        };
        let user_id = wp_user.map_or(p.user_id, |u| u.id);
        if user_id > 0 {
            seen_user_ids.insert(user_id);
        }
        let username = if let Some(u) = wp_user
            && !u.login.trim().is_empty()
        {
            u.login.trim().to_owned()
        } else {
            p.username.trim().to_owned()
        };
        let created = to_iso_datetime(&p.created_at);
        let registered = wp_user
            .filter(|u| !u.registered.trim().is_empty())
            .map(|u| to_iso_datetime(&u.registered))
            .unwrap_or_else(|| created.clone());
        let full_name = format!("{} {}", p.first_name, p.last_name)
            .trim()
            .to_owned();
        let name = if !full_name.is_empty() {
            full_name
        } else if let Some(u) = wp_user
            && !u.display_name.trim().is_empty()
        {
            u.display_name.trim().to_owned()
        } else if !username.is_empty() {
            username.clone()
        } else {
            p.email.clone()
        };
        let role = wp_user
            .map(|u| u.role.clone())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| {
                if user_id > 0 {
                    "Customer".into()
                } else {
                    String::new()
                }
            });
        let id = alloc_id(Some(p.id));
        let mut row = json!({
            "id": id,
            "user_id": user_id,
            "username": username,
            "name": name,
            "first_name": p.first_name,
            "last_name": p.last_name,
            "email": p.email,
            "country": p.billing.country,
            "city": p.billing.city,
            "state": p.billing.state,
            "postcode": p.billing.postcode,
            "billing_phone": p.billing.phone,
            "shipping_phone": p.shipping.phone,
            "date_registered": registered,
            "date_registered_gmt": registered,
            "date_last_active": created,
            "date_last_active_gmt": created,
            "date_last_order": JsonValue::Null,
            "orders_count": 0,
            "total_spend": 0.0,
            "avg_order_value": 0.0,
            "role": role,
        });
        if user_id > 0
            && let Some(obj) = row.as_object_mut()
        {
            obj.insert(
                "_links".into(),
                json!({
                    "customer": [{ "href": format!("{base}/wp-json/wc-analytics/customers/{id}") }],
                    "collection": [{ "href": format!("{base}/wp-json/wc-analytics/customers") }]
                }),
            );
        }
        rows.push(row);
    }

    // Include remaining registered WordPress users (e.g. admin / customers without orders yet)
    for u in &wp_users {
        if seen_user_ids.contains(&u.id) {
            continue;
        }
        let email_key = u.email.trim().to_ascii_lowercase();
        if !email_key.is_empty() && seen_emails.contains(&email_key) {
            continue;
        }
        if !email_key.is_empty() {
            seen_emails.insert(email_key);
        }
        seen_user_ids.insert(u.id);
        let registered = if u.registered.trim().is_empty() {
            to_iso_datetime(&now_utc_str(cx))
        } else {
            to_iso_datetime(&u.registered)
        };
        let mut parts = u.display_name.trim().splitn(2, ' ');
        let first_name = parts.next().unwrap_or("").to_owned();
        let last_name = parts.next().unwrap_or("").to_owned();
        let name = if !u.display_name.trim().is_empty() {
            u.display_name.trim().to_owned()
        } else {
            u.login.trim().to_owned()
        };
        let id = alloc_id(None);
        rows.push(json!({
            "id": id,
            "user_id": u.id,
            "username": u.login.trim(),
            "name": name,
            "first_name": first_name,
            "last_name": last_name,
            "email": u.email.trim(),
            "country": settings.store_country,
            "city": "",
            "state": "",
            "postcode": "",
            "billing_phone": "",
            "shipping_phone": "",
            "date_registered": registered,
            "date_registered_gmt": registered,
            "date_last_active": registered,
            "date_last_active_gmt": registered,
            "date_last_order": JsonValue::Null,
            "orders_count": 0,
            "total_spend": 0.0,
            "avg_order_value": 0.0,
            "role": u.role,
            "_links": {
                "customer": [{ "href": format!("{base}/wp-json/wc-analytics/customers/{id}") }],
                "collection": [{ "href": format!("{base}/wp-json/wc-analytics/customers") }]
            }
        }));
    }

    Ok(rows)
}

fn handle_reports_customers<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 25, 1, 100);
    let search = req
        .query_str("search")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let orderby = req
        .query_str("orderby")
        .unwrap_or_else(|| "date_last_active".into())
        .trim()
        .to_ascii_lowercase();
    let asc = query_order_asc(req, false);
    let id_filter: HashSet<i64> = req
        .query_str("customers")
        .unwrap_or_default()
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();

    let mut rows = match build_customer_analytics_rows(cx, settings, site_url) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    if !id_filter.is_empty() {
        rows.retain(|r| {
            r.get("id")
                .and_then(JsonValue::as_i64)
                .is_some_and(|id| id_filter.contains(&id))
        });
    }
    if !search.is_empty() {
        rows.retain(|r| {
            let hay = format!(
                "{} {} {}",
                r["name"].as_str().unwrap_or(""),
                r["email"].as_str().unwrap_or(""),
                r["username"].as_str().unwrap_or("")
            )
            .to_ascii_lowercase();
            hay.contains(&search)
        });
    }
    if let Some(sub) = req
        .query_str("username_includes")
        .filter(|s| !s.trim().is_empty())
    {
        let needle = sub.trim().to_ascii_lowercase();
        rows.retain(|r| {
            r["username"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains(&needle)
        });
    }
    if let Some(sub) = req
        .query_str("email_includes")
        .filter(|s| !s.trim().is_empty())
    {
        let needle = sub.trim().to_ascii_lowercase();
        rows.retain(|r| {
            r["email"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains(&needle)
        });
    }
    if let Some(sub) = req
        .query_str("name_includes")
        .filter(|s| !s.trim().is_empty())
    {
        let needle = sub.trim().to_ascii_lowercase();
        rows.retain(|r| {
            r["name"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains(&needle)
        });
    }

    rows.sort_by(|a, b| {
        let ord = match orderby.as_str() {
            "orders_count" => a["orders_count"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&b["orders_count"].as_i64().unwrap_or(0)),
            "total_spend" => a["total_spend"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&b["total_spend"].as_f64().unwrap_or(0.0)),
            "avg_order_value" => a["avg_order_value"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&b["avg_order_value"].as_f64().unwrap_or(0.0)),
            "name" | "username" | "email" | "country" | "city" | "state" | "postcode" => {
                let ka = a[&orderby].as_str().unwrap_or("").to_ascii_lowercase();
                let kb = b[&orderby].as_str().unwrap_or("").to_ascii_lowercase();
                ka.cmp(&kb)
            }
            "date_registered" => a["date_registered"]
                .as_str()
                .unwrap_or("")
                .cmp(b["date_registered"].as_str().unwrap_or("")),
            _ => a["date_last_active"]
                .as_str()
                .unwrap_or("")
                .cmp(b["date_last_active"].as_str().unwrap_or("")),
        };
        if asc { ord } else { ord.reverse() }
    });

    let total = rows.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let slice: Vec<JsonValue> = rows.into_iter().skip(start).take(per_page).collect();
    json_list_paged(JsonValue::Array(slice), total, per_page)
}

fn handle_reports_customers_stats<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let rows = match build_customer_analytics_rows(cx, settings, site_url) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let count = rows.len() as i64;
    if count == 0 {
        return json_ok(
            200,
            json!({
                "totals": {
                    "customers_count": 0,
                    "avg_orders_count": 0,
                    "avg_total_spend": 0,
                    "avg_avg_order_value": 0
                }
            }),
        );
    }
    let ordering: Vec<&JsonValue> = rows
        .iter()
        .filter(|r| r["orders_count"].as_i64().unwrap_or(0) > 0)
        .collect();
    if ordering.is_empty() {
        return json_ok(
            200,
            json!({
                "totals": {
                    "customers_count": count,
                    "avg_orders_count": 0,
                    "avg_total_spend": 0,
                    "avg_avg_order_value": 0
                }
            }),
        );
    }
    let sum_orders: f64 = ordering
        .iter()
        .map(|r| r["orders_count"].as_f64().unwrap_or(0.0))
        .sum();
    let sum_spend: f64 = ordering
        .iter()
        .map(|r| r["total_spend"].as_f64().unwrap_or(0.0))
        .sum();
    let sum_aov: f64 = ordering
        .iter()
        .map(|r| r["avg_order_value"].as_f64().unwrap_or(0.0))
        .sum();
    let denom = ordering.len() as f64;
    json_ok(
        200,
        json!({
            "totals": {
                "customers_count": count,
                "avg_orders_count": round2(sum_orders / denom),
                "avg_total_spend": round2(sum_spend / denom),
                "avg_avg_order_value": round2(sum_aov / denom)
            }
        }),
    )
}

fn allowed_performance_indicators(site_url: &str) -> Vec<JsonValue> {
    let base = site_url.trim_end_matches('/');
    let specs: &[(&str, &str, &str, &str, &str)] = &[
        (
            "revenue/total_sales",
            "total_sales",
            "Total sales",
            "/reports/revenue/stats",
            "/analytics/revenue",
        ),
        (
            "revenue/net_revenue",
            "net_revenue",
            "Net sales",
            "/reports/revenue/stats",
            "/analytics/revenue",
        ),
        (
            "orders/orders_count",
            "orders_count",
            "Orders",
            "/reports/orders/stats",
            "/analytics/orders",
        ),
        (
            "orders/avg_order_value",
            "avg_order_value",
            "Average order value",
            "/reports/orders/stats",
            "/analytics/orders",
        ),
        (
            "products/items_sold",
            "items_sold",
            "Items sold",
            "/reports/products/stats",
            "/analytics/products",
        ),
        (
            "revenue/refunds",
            "refunds",
            "Returns",
            "/reports/revenue/stats",
            "/analytics/revenue",
        ),
        (
            "coupons/amount",
            "amount",
            "Discounted orders",
            "/reports/coupons/stats",
            "/analytics/coupons",
        ),
        (
            "coupons/orders_count",
            "orders_count",
            "Coupons used",
            "/reports/coupons/stats",
            "/analytics/coupons",
        ),
        (
            "revenue/gross_sales",
            "gross_sales",
            "Gross sales",
            "/reports/revenue/stats",
            "/analytics/revenue",
        ),
        (
            "taxes/total_tax",
            "total_tax",
            "Total tax",
            "/reports/taxes/stats",
            "/analytics/taxes",
        ),
        (
            "taxes/order_tax",
            "order_tax",
            "Order tax",
            "/reports/taxes/stats",
            "/analytics/taxes",
        ),
        (
            "taxes/shipping_tax",
            "shipping_tax",
            "Shipping tax",
            "/reports/taxes/stats",
            "/analytics/taxes",
        ),
        (
            "revenue/shipping",
            "shipping",
            "Shipping",
            "/reports/revenue/stats",
            "/analytics/revenue",
        ),
        (
            "downloads/download_count",
            "download_count",
            "Downloads",
            "/reports/downloads/stats",
            "/analytics/downloads",
        ),
    ];
    specs
        .iter()
        .map(|(stat, chart, label, api, report)| {
            json!({
                "stat": stat,
                "chart": chart,
                "label": label,
                "_links": {
                    "api": [{ "href": format!("{base}/wp-json/wc-analytics{api}") }],
                    "report": [{ "href": report }]
                }
            })
        })
        .collect()
}

fn handle_performance_indicators<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let (after, before, _, _) = resolve_analytics_dates(req);
    let dash = match compute_analytics(cx, after.as_deref(), before.as_deref()) {
        Ok(d) => d,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let cur = &settings.currency;
    let base = site_url.trim_end_matches('/');
    let requested: Vec<String> = req
        .query_str("stats")
        .map(|s| {
            s.split(',')
                .map(|x| x.trim().to_owned())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_else(|| {
            vec![
                "revenue/total_sales".into(),
                "revenue/net_revenue".into(),
                "orders/orders_count".into(),
                "products/items_sold".into(),
            ]
        });

    let p = cx.host_table_prefix();
    let download_count = cx
        .host_db_query(&format!(
            "SELECT COALESCE(SUM(download_count), 0) AS cnt FROM {p}wc_download_permissions"
        ))
        .ok()
        .and_then(|r| r.first().and_then(|row| row_i64(row, "cnt")))
        .unwrap_or(0);
    let coupon_orders: i64 = dash.coupons.iter().map(|c| c.orders_count).sum();

    let mut out = Vec::new();
    for stat in &requested {
        let (chart, label, format, value, api, report): (&str, &str, &str, f64, &str, &str) =
            match stat.as_str() {
                "revenue/total_sales" => (
                    "total_sales",
                    "Total sales",
                    "currency",
                    cents_to_amount(dash.gross_sales_cents, cur),
                    "/reports/revenue/stats",
                    "/analytics/revenue",
                ),
                "revenue/net_revenue" => (
                    "net_revenue",
                    "Net sales",
                    "currency",
                    cents_to_amount(dash.net_sales_cents, cur),
                    "/reports/revenue/stats",
                    "/analytics/revenue",
                ),
                "revenue/gross_sales" => (
                    "gross_sales",
                    "Gross sales",
                    "currency",
                    cents_to_amount(dash.gross_sales_cents, cur),
                    "/reports/revenue/stats",
                    "/analytics/revenue",
                ),
                "revenue/refunds" => (
                    "refunds",
                    "Returns",
                    "currency",
                    cents_to_amount(dash.total_refunds_cents, cur),
                    "/reports/revenue/stats",
                    "/analytics/revenue",
                ),
                "revenue/shipping" => (
                    "shipping",
                    "Shipping",
                    "currency",
                    cents_to_amount(dash.total_shipping_cents, cur),
                    "/reports/revenue/stats",
                    "/analytics/revenue",
                ),
                "orders/orders_count" => (
                    "orders_count",
                    "Orders",
                    "number",
                    dash.total_orders as f64,
                    "/reports/orders/stats",
                    "/analytics/orders",
                ),
                "orders/avg_order_value" => (
                    "avg_order_value",
                    "Average order value",
                    "currency",
                    cents_to_amount(dash.avg_order_value_cents, cur),
                    "/reports/orders/stats",
                    "/analytics/orders",
                ),
                "products/items_sold" => (
                    "items_sold",
                    "Items sold",
                    "number",
                    dash.total_items as f64,
                    "/reports/products/stats",
                    "/analytics/products",
                ),
                "coupons/amount" => (
                    "amount",
                    "Discounted orders",
                    "currency",
                    cents_to_amount(dash.total_discount_cents, cur),
                    "/reports/coupons/stats",
                    "/analytics/coupons",
                ),
                "coupons/orders_count" => (
                    "orders_count",
                    "Coupons used",
                    "number",
                    coupon_orders as f64,
                    "/reports/coupons/stats",
                    "/analytics/coupons",
                ),
                "taxes/total_tax" => (
                    "total_tax",
                    "Total tax",
                    "currency",
                    cents_to_amount(dash.total_tax_cents, cur),
                    "/reports/taxes/stats",
                    "/analytics/taxes",
                ),
                "taxes/order_tax" => (
                    "order_tax",
                    "Order tax",
                    "currency",
                    cents_to_amount(dash.total_tax_cents, cur),
                    "/reports/taxes/stats",
                    "/analytics/taxes",
                ),
                "taxes/shipping_tax" => (
                    "shipping_tax",
                    "Shipping tax",
                    "currency",
                    0.0,
                    "/reports/taxes/stats",
                    "/analytics/taxes",
                ),
                "downloads/download_count" => (
                    "download_count",
                    "Downloads",
                    "number",
                    download_count as f64,
                    "/reports/downloads/stats",
                    "/analytics/downloads",
                ),
                _ => continue,
            };
        out.push(json!({
            "stat": stat,
            "chart": chart,
            "label": label,
            "format": format,
            "value": value,
            "_links": {
                "api": [{ "href": format!("{base}/wp-json/wc-analytics{api}") }],
                "report": [{ "href": report }]
            }
        }));
    }
    json_ok(200, JsonValue::Array(out))
}

fn allowed_leaderboards() -> Vec<JsonValue> {
    vec![
        json!({
            "id": "customers",
            "label": "Top Customers - Total Spend",
            "headers": [
                { "label": "Customer Name" },
                { "label": "Orders" },
                { "label": "Total Spend" }
            ]
        }),
        json!({
            "id": "coupons",
            "label": "Top Coupons - Number of Orders",
            "headers": [
                { "label": "Coupon code" },
                { "label": "Orders" },
                { "label": "Amount discounted" }
            ]
        }),
        json!({
            "id": "categories",
            "label": "Top categories - Items sold",
            "headers": [
                { "label": "Category" },
                { "label": "Items sold" },
                { "label": "Net sales" }
            ]
        }),
        json!({
            "id": "products",
            "label": "Top products - Items sold",
            "headers": [
                { "label": "Product" },
                { "label": "Items sold" },
                { "label": "Net sales" }
            ]
        }),
    ]
}

fn handle_leaderboards<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    single_id: Option<&str>,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let (after, before, _, _) = resolve_analytics_dates(req);
    let per_page = query_usize(req, "per_page", 5, 1, 50);
    let cur = &settings.currency;

    let dash = match compute_analytics(cx, after.as_deref(), before.as_deref()) {
        Ok(d) => d,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let customers = list_customers(cx).unwrap_or_default();

    let customer_rows: Vec<JsonValue> = customers
        .iter()
        .take(per_page)
        .map(|c| {
            let name = if c.name.is_empty() { &c.email } else { &c.name };
            json!([
                { "display": name, "value": name },
                { "display": c.orders_count.to_string(), "value": c.orders_count },
                { "display": settings.format_price(c.total_spent_cents), "value": cents_to_amount(c.total_spent_cents, cur) }
            ])
        })
        .collect();

    let coupon_rows: Vec<JsonValue> = dash
        .coupons
        .iter()
        .take(per_page)
        .map(|c| {
            json!([
                { "display": c.code, "value": c.code },
                { "display": c.orders_count.to_string(), "value": c.orders_count },
                { "display": settings.format_price(c.total_discount_cents), "value": cents_to_amount(c.total_discount_cents, cur) }
            ])
        })
        .collect();

    let category_rows: Vec<JsonValue> = dash
        .categories
        .iter()
        .take(per_page)
        .map(|c| {
            json!([
                { "display": c.name, "value": c.name },
                { "display": c.items_sold.to_string(), "value": c.items_sold },
                { "display": settings.format_price(c.net_revenue_cents), "value": cents_to_amount(c.net_revenue_cents, cur) }
            ])
        })
        .collect();

    let product_rows: Vec<JsonValue> = dash
        .top_products
        .iter()
        .take(per_page)
        .map(|p| {
            json!([
                { "display": p.name, "value": p.name },
                { "display": p.items_sold.to_string(), "value": p.items_sold },
                { "display": settings.format_price(p.net_revenue_cents), "value": cents_to_amount(p.net_revenue_cents, cur) }
            ])
        })
        .collect();

    let all = vec![
        json!({
            "id": "customers",
            "label": "Top Customers - Total Spend",
            "headers": [
                { "label": "Customer Name" },
                { "label": "Orders" },
                { "label": "Total Spend" }
            ],
            "rows": customer_rows
        }),
        json!({
            "id": "coupons",
            "label": "Top Coupons - Number of Orders",
            "headers": [
                { "label": "Coupon code" },
                { "label": "Orders" },
                { "label": "Amount discounted" }
            ],
            "rows": coupon_rows
        }),
        json!({
            "id": "categories",
            "label": "Top categories - Items sold",
            "headers": [
                { "label": "Category" },
                { "label": "Items sold" },
                { "label": "Net sales" }
            ],
            "rows": category_rows
        }),
        json!({
            "id": "products",
            "label": "Top products - Items sold",
            "headers": [
                { "label": "Product" },
                { "label": "Items sold" },
                { "label": "Net sales" }
            ],
            "rows": product_rows
        }),
    ];

    if let Some(wanted) = single_id {
        match all.into_iter().find(|lb| lb["id"].as_str() == Some(wanted)) {
            Some(lb) => json_ok(200, lb),
            None => json_err(404, "rest_no_route", "Leaderboard not found."),
        }
    } else {
        json_ok(200, JsonValue::Array(all))
    }
}

fn handle_analytics_products<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 10, 1, 100);
    let filter = ProductFilter {
        search: req.query_str("search"),
        status: req.query_str("status"),
        page,
        per_page,
        ..Default::default()
    };
    match (list_products(cx, &filter), list_categories(cx)) {
        (Ok(res), Ok(cats)) => {
            let arr: Vec<JsonValue> = res
                .products
                .iter()
                .map(|p| product_to_wc_json(p, site_url, settings, &cats))
                .collect();
            json_list_paged(JsonValue::Array(arr), res.total, res.per_page)
        }
        (Err(e), _) | (_, Err(e)) => json_err(500, "wprs_commerce_error", &e),
    }
}

fn handle_analytics_orders<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let page = query_usize(req, "page", 1, 1, 1000);
    let per_page = query_usize(req, "per_page", 10, 1, 100);
    let status = req
        .query_str("status")
        .filter(|s| !s.is_empty() && s != "any");
    let filter = OrderFilter {
        status,
        search: req.query_str("search"),
        page,
        per_page,
        ..Default::default()
    };
    match list_orders(cx, &filter) {
        Ok(res) => {
            let arr: Vec<JsonValue> = res
                .orders
                .iter()
                .map(|o| order_to_wc_json(o, settings))
                .collect();
            json_list_paged(JsonValue::Array(arr), res.total, res.per_page)
        }
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

fn analytics_country_json(code: &str, name: &str, site_url: &str) -> JsonValue {
    let base = site_url.trim_end_matches('/');
    let states: Vec<JsonValue> = states_for_country(code)
        .iter()
        .map(|s| json!({ "code": s.code, "name": s.name }))
        .collect();
    json!({
        "code": code,
        "name": name,
        "states": states,
        "_links": {
            "self": [{
                "href": format!("{base}/wp-json/wc-analytics/data/countries/{}", code.to_ascii_lowercase()),
                "targetHints": { "allow": ["GET"] }
            }],
            "collection": [{
                "href": format!("{base}/wp-json/wc-analytics/data/countries")
            }]
        }
    })
}

fn handle_analytics_countries(site_url: &str) -> PluginRestResponse {
    let arr: Vec<JsonValue> = list_countries()
        .iter()
        .map(|c| analytics_country_json(c.code, c.name, site_url))
        .collect();
    json_ok(200, JsonValue::Array(arr))
}

fn handle_analytics_country_single(code: &str, site_url: &str) -> PluginRestResponse {
    match find_country(code) {
        Some(c) => json_ok(200, analytics_country_json(c.code, c.name, site_url)),
        None => json_err(
            404,
            "woocommerce_rest_data_invalid_location",
            "Country not found.",
        ),
    }
}

fn handle_activity_panel_counts<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let orders = fetch_all_orders(cx).unwrap_or_default();
    let actionable_orders = orders
        .iter()
        .filter(|o| matches!(o.status.as_str(), "processing" | "on-hold"))
        .count() as i64;
    let products = fetch_all_products(cx).unwrap_or_default();
    let low_stock = products
        .iter()
        .filter(|p| p.stock_status == "outofstock" || is_low_stock(p, settings.low_stock_threshold))
        .count() as i64;
    let pending_reviews = list_reviews(cx, None, Some("hold")).map_or(0, |r| r.len() as i64);
    json_ok(
        200,
        json!({
            "orders_count": actionable_orders,
            "stock_count": low_stock,
            "reviews_count": pending_reviews
        }),
    )
}

fn handle_analytics_settings<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    group_id: &str,
    setting_id: Option<&str>,
    site_url: &str,
) -> PluginRestResponse {
    let base = site_url.trim_end_matches('/');
    if matches!(req.method.as_str(), "POST" | "PUT" | "PATCH") {
        let body = match parse_body_json(req) {
            Ok(b) => b,
            Err(r) => return r,
        };
        if let Some(id) = setting_id
            && let Some(val) = body.get("value")
        {
            write_json_option(cx, id, val);
        } else if let Some(obj) = body.as_object() {
            for (k, v) in obj {
                if k.starts_with("woocommerce_") {
                    write_json_option(cx, k, v);
                }
            }
        }
    }

    let excluded: JsonValue = read_json_option(cx, OPTION_EXCLUDED_STATUSES)
        .unwrap_or_else(|| json!(["pending", "cancelled", "failed"]));
    let actionable: JsonValue = read_json_option(cx, OPTION_ACTIONABLE_STATUSES)
        .unwrap_or_else(|| json!(["processing", "on-hold"]));
    let default_range: JsonValue = read_json_option(cx, OPTION_DEFAULT_DATE_RANGE)
        .unwrap_or_else(|| json!("period=month&compare=previous_year"));
    let date_type: JsonValue =
        read_json_option(cx, OPTION_DATE_TYPE).unwrap_or_else(|| json!("date_paid"));

    let status_options = json!({
        "pending": "Pending payment",
        "processing": "Processing",
        "on-hold": "On hold",
        "completed": "Completed",
        "cancelled": "Cancelled",
        "refunded": "Refunded",
        "failed": "Failed",
        "checkout-draft": "Draft"
    });

    let all = vec![
        json!({
            "id": OPTION_EXCLUDED_STATUSES,
            "label": "Excluded report order statuses",
            "description": "Statuses that should not be included when calculating report totals.",
            "default": ["pending", "cancelled", "failed"],
            "type": "multiselect",
            "options": status_options,
            "value": excluded,
            "_links": {
                "self": [{ "href": format!("{base}/wp-json/wc-analytics/settings/{group_id}/{OPTION_EXCLUDED_STATUSES}") }],
                "collection": [{ "href": format!("{base}/wp-json/wc-analytics/settings/{group_id}") }]
            }
        }),
        json!({
            "id": OPTION_ACTIONABLE_STATUSES,
            "label": "Actionable order statuses",
            "description": "Statuses that require merchant action in the activity panel.",
            "default": ["processing", "on-hold"],
            "type": "multiselect",
            "options": status_options,
            "value": actionable,
            "_links": {
                "self": [{ "href": format!("{base}/wp-json/wc-analytics/settings/{group_id}/{OPTION_ACTIONABLE_STATUSES}") }],
                "collection": [{ "href": format!("{base}/wp-json/wc-analytics/settings/{group_id}") }]
            }
        }),
        json!({
            "id": OPTION_DEFAULT_DATE_RANGE,
            "label": "Default date range",
            "description": "Default date range shown on Analytics reports.",
            "default": "period=month&compare=previous_year",
            "type": "text",
            "value": default_range,
            "_links": {
                "self": [{ "href": format!("{base}/wp-json/wc-analytics/settings/{group_id}/{OPTION_DEFAULT_DATE_RANGE}") }],
                "collection": [{ "href": format!("{base}/wp-json/wc-analytics/settings/{group_id}") }]
            }
        }),
        json!({
            "id": OPTION_DATE_TYPE,
            "label": "Date type",
            "description": "Date column used for Analytics reports.",
            "default": "date_paid",
            "type": "select",
            "options": {
                "date_created": "Date created",
                "date_paid": "Date paid",
                "date_completed": "Date completed"
            },
            "value": date_type,
            "_links": {
                "self": [{ "href": format!("{base}/wp-json/wc-analytics/settings/{group_id}/{OPTION_DATE_TYPE}") }],
                "collection": [{ "href": format!("{base}/wp-json/wc-analytics/settings/{group_id}") }]
            }
        }),
    ];

    if let Some(id) = setting_id {
        match all.into_iter().find(|s| s["id"].as_str() == Some(id)) {
            Some(item) => json_ok(200, item),
            None => json_err(404, "rest_setting_setting_invalid", "Setting not found."),
        }
    } else {
        json_ok(200, JsonValue::Array(all))
    }
}

// ============================================================================
// `/wp-json/wc-admin/*` CONTROLLER
// ============================================================================

/// Handle `/wp-json/wc-admin/*` REST API requests.
pub fn handle_wc_admin<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> Option<PluginRestResponse> {
    if req.method == "OPTIONS" {
        return Some(json_ok(200, json!({"ok": true})));
    }
    if let Err(resp) = require_wc_admin_cap(cx, req) {
        return Some(resp);
    }
    if let Err(e) = ensure_schema(cx) {
        return Some(json_err(500, "wprs_commerce_db_error", &e));
    }

    let sub = req
        .route
        .strip_prefix("/wc-admin")
        .unwrap_or("")
        .trim_matches('/');
    let segs: Vec<&str> = if sub.is_empty() {
        Vec::new()
    } else {
        sub.split('/').collect()
    };

    let settings = load_settings(cx);
    let site_url = cx.host_site_url();

    match segs.as_slice() {
        [] if req.method == "GET" => Some(json_ok(
            200,
            json!({
                "namespace": "wc-admin",
                "routes": [
                    "/wc-admin/options",
                    "/wc-admin/onboarding/tasks",
                    "/wc-admin/onboarding/profile",
                    "/wc-admin/notes",
                    "/wc-admin/notes/delete/all",
                    "/wc-admin/settings/payments/providers",
                    "/wc-admin/settings/email/listing",
                    "/wc-admin/features",
                    "/wc-admin/navigation/favorites",
                    "/wc-admin/plugins/active"
                ]
            }),
        )),

        // --- Options ---
        ["options"] if req.method == "GET" => Some(handle_admin_options_get(cx, req, &settings)),
        ["options"] if req.method == "POST" => Some(handle_admin_options_post(cx, req, settings)),

        // --- Onboarding Tasks & Profile ---
        ["onboarding", "tasks"] if req.method == "GET" => {
            Some(handle_onboarding_tasks(cx, &settings, &site_url))
        }
        ["onboarding", "tasks", task_id, action] if req.method == "POST" => {
            Some(handle_onboarding_task_action(cx, task_id, action))
        }
        ["onboarding", "profile"] if req.method == "GET" => Some(handle_onboarding_profile_get(cx)),
        ["onboarding", "profile"] if matches!(req.method.as_str(), "POST" | "PUT" | "PATCH") => {
            Some(handle_onboarding_profile_post(cx, req))
        }
        ["onboarding", "profile", "progress"] if req.method == "GET" => {
            Some(json_ok(200, json!({ "core_profiler_completed": true })))
        }
        ["onboarding", "free-extensions"] if req.method == "GET" => Some(json_ok(200, json!([]))),
        ["onboarding", "product-types"] if req.method == "GET" => Some(json_ok(
            200,
            json!({
                "physical": { "label": "Physical products", "default": true },
                "downloads": { "label": "Downloads", "default": false }
            }),
        )),

        // --- Notes (alias under /wc-admin/notes as well as /wc-analytics/admin/notes) ---
        ["notes", rest @ ..] => Some(handle_notes_subroute(cx, req, rest, &site_url)),

        // --- Payments Settings Providers ---
        ["settings", "payments", "providers"] if matches!(req.method.as_str(), "GET" | "POST") => {
            Some(handle_payments_providers(cx, &settings, &site_url))
        }
        ["settings", "payments", "providers", "order"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            if let Some(order_map) = body.get("order_map") {
                write_json_option(cx, OPTION_GATEWAY_ORDER, order_map);
            }
            Some(json_ok(200, json!({ "success": true })))
        }
        ["settings", "payments", "country"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let loc = body
                .get("location")
                .and_then(JsonValue::as_str)
                .unwrap_or(&settings.store_country);
            Some(json_ok(200, json!({ "success": true, "location": loc })))
        }

        // --- Email Listing ---
        ["settings", "email", "listing"] if req.method == "GET" => {
            Some(handle_email_listing(cx, &settings))
        }

        // --- Features ---
        ["features"] if req.method == "GET" => Some(json_ok(
            200,
            json!([
                "activity-panels",
                "analytics",
                "coupons",
                "customize-store",
                "homescreen",
                "marketing",
                "onboarding",
                "onboarding-tasks",
                "payment-gateway-suggestions",
                "product-custom-fields",
                "remote-inbox-notifications",
                "transient-notices",
                "launch-your-store",
                "store-alerts"
            ]),
        )),

        // --- Navigation Favorites ---
        ["navigation", "favorites"] if req.method == "GET" => {
            let favs: Vec<String> = read_json_option(cx, OPTION_NAV_FAVORITES).unwrap_or_default();
            Some(json_ok(
                200,
                JsonValue::Array(favs.into_iter().map(JsonValue::String).collect()),
            ))
        }
        ["navigation", "favorites"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let mut favs: Vec<String> =
                read_json_option(cx, OPTION_NAV_FAVORITES).unwrap_or_default();
            if let Some(id) = body.get("id").and_then(JsonValue::as_str)
                && !favs.iter().any(|f| f == id)
            {
                favs.push(id.to_owned());
            } else if let Some(arr) = body.as_array() {
                favs = arr
                    .iter()
                    .filter_map(JsonValue::as_str)
                    .map(str::to_owned)
                    .collect();
            }
            write_json_option(cx, OPTION_NAV_FAVORITES, &favs);
            Some(json_ok(
                200,
                JsonValue::Array(favs.into_iter().map(JsonValue::String).collect()),
            ))
        }

        // --- Plugins Active / Installed ---
        ["plugins", "active"] | ["plugins", "installed"] if req.method == "GET" => {
            Some(json_ok(200, json!({ "plugins": ["woocommerce"] })))
        }

        // --- Marketing & Misc SPA endpoints (clean 200 responses, zero 404s) ---
        ["marketing", "channels"]
        | ["marketing", "campaigns"]
        | ["marketing", "campaign-types"]
        | ["marketing", "knowledge-base"]
        | ["marketing", "recommendations"]
        | ["marketing", "recommended"]
        | ["marketing", "misc-recommendations"]
        | ["shipping-partner-suggestions"]
        | ["payment-gateway-suggestions"]
            if req.method == "GET" =>
        {
            Some(json_ok(200, json!([])))
        }
        ["marketing", "overview", "installed-plugins"] if req.method == "GET" => {
            Some(json_ok(200, json!({ "installed_plugins": [] })))
        }
        ["launch-your-store", "woopayments", "test-orders", "count"] if req.method == "GET" => {
            Some(json_ok(200, json!({ "count": 0 })))
        }
        ["notice", "dismiss"] | ["tax", "recommendations", "dismiss"] if req.method == "POST" => {
            Some(json_ok(200, json!({ "success": true })))
        }
        ["experiments", "assignment"] if req.method == "GET" => {
            Some(json_ok(200, json!({ "variations": {} })))
        }

        _ => Some(json_err(
            404,
            "rest_no_route",
            &format!("No wc-admin route matched {} {}", req.method, req.route),
        )),
    }
}

fn is_allowed_wc_admin_option(name: &str) -> bool {
    name.starts_with("woocommerce_")
        || matches!(
            name,
            "blogname"
                | "blogdescription"
                | "date_format"
                | "time_format"
                | "start_of_week"
                | "gmt_offset"
                | "timezone_string"
        )
}

fn read_wc_admin_option<C: PluginHost>(
    cx: &mut C,
    name: &str,
    settings: &CommerceSettings,
) -> JsonValue {
    // Bridge well-known settings directly from CommerceSettings first when not overridden
    match name {
        "woocommerce_currency" => return JsonValue::String(settings.currency.clone()),
        "woocommerce_currency_pos" => {
            return JsonValue::String(settings.currency_position.as_str().to_owned());
        }
        "woocommerce_price_thousand_sep" => {
            return JsonValue::String(settings.thousand_sep.clone());
        }
        "woocommerce_price_decimal_sep" => return JsonValue::String(settings.decimal_sep.clone()),
        "woocommerce_price_num_decimals" => {
            if let Some(v) =
                wp_options::get_option_as::<_, String>(cx, "woocommerce_price_num_decimals")
                && !v.trim().is_empty()
            {
                return JsonValue::String(v);
            }
            return JsonValue::String(currency_info(&settings.currency).minor_units.to_string());
        }
        "woocommerce_default_country" => {
            let loc = if settings.store_state.is_empty() {
                settings.store_country.clone()
            } else {
                format!("{}:{}", settings.store_country, settings.store_state)
            };
            return JsonValue::String(loc);
        }
        "woocommerce_store_address" => return JsonValue::String(settings.store_address.clone()),
        "woocommerce_store_city" => return JsonValue::String(settings.store_city.clone()),
        "woocommerce_store_postcode" => return JsonValue::String(settings.store_postcode.clone()),
        "woocommerce_calc_taxes" => {
            return JsonValue::String(if settings.taxes_enabled { "yes" } else { "no" }.into());
        }
        "woocommerce_prices_include_tax" => {
            return JsonValue::String(
                if settings.prices_include_tax {
                    "yes"
                } else {
                    "no"
                }
                .into(),
            );
        }
        "woocommerce_enable_coupons" => {
            return JsonValue::String(if settings.enable_coupons { "yes" } else { "no" }.into());
        }
        "woocommerce_enable_reviews" => {
            return JsonValue::String(if settings.enable_reviews { "yes" } else { "no" }.into());
        }
        "woocommerce_manage_stock" => {
            return JsonValue::String(
                if settings.manage_stock_default {
                    "yes"
                } else {
                    "no"
                }
                .into(),
            );
        }
        "woocommerce_notify_low_stock_amount" => {
            return JsonValue::String(settings.low_stock_threshold.to_string());
        }
        "woocommerce_weight_unit" => return JsonValue::String(settings.weight_unit.clone()),
        "woocommerce_dimension_unit" => return JsonValue::String(settings.dimension_unit.clone()),
        "blogname" => return JsonValue::String(cx.host_blogname()),
        _ => {}
    }

    match wp_options::get_option(cx, name, None) {
        Ok(PhpValue::Bool(false)) | Err(_) => match name {
            OPTION_TASK_LIST_HIDDEN => JsonValue::String("no".into()),
            "woocommerce_task_list_complete" => JsonValue::String("no".into()),
            "woocommerce_coming_soon" => JsonValue::String("no".into()),
            "woocommerce_store_pages_only" => JsonValue::String("no".into()),
            "woocommerce_analytics_enabled" => JsonValue::String("yes".into()),
            "woocommerce_show_marketplace_suggestions" => JsonValue::String("no".into()),
            _ => JsonValue::Bool(false),
        },
        Ok(PhpValue::Bool(b)) => JsonValue::Bool(b),
        Ok(PhpValue::Int(i)) => JsonValue::Number(i.into()),
        Ok(PhpValue::Float(f)) => {
            serde_json::Number::from_f64(f).map_or(JsonValue::Null, JsonValue::Number)
        }
        Ok(PhpValue::String(bytes)) => {
            let s = String::from_utf8_lossy(&bytes).into_owned();
            if (s.starts_with('{') && s.ends_with('}')) || (s.starts_with('[') && s.ends_with(']'))
            {
                serde_json::from_str(&s).unwrap_or(JsonValue::String(s))
            } else {
                JsonValue::String(s)
            }
        }
        Ok(_) => JsonValue::Bool(false),
    }
}

fn handle_admin_options_get<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let raw = req.query_str("options").unwrap_or_default();
    let names: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if names.is_empty() {
        return json_ok(200, json!({}));
    }
    let mut out = JsonMap::new();
    for name in names {
        if !is_allowed_wc_admin_option(name) {
            return json_err(
                403,
                "woocommerce_rest_cannot_view",
                "Sorry, you cannot view these options.",
            );
        }
        out.insert(name.to_owned(), read_wc_admin_option(cx, name, settings));
    }
    json_ok(200, JsonValue::Object(out))
}

fn handle_admin_options_post<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    mut settings: CommerceSettings,
) -> PluginRestResponse {
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let Some(obj) = body.as_object() else {
        return json_err(
            400,
            "rest_invalid_param",
            "Options payload must be a JSON object.",
        );
    };

    let mut settings_dirty = false;
    let mut results = JsonMap::new();
    for (name, val) in obj {
        if !is_allowed_wc_admin_option(name) {
            return json_err(
                403,
                "woocommerce_rest_cannot_edit",
                "Sorry, you cannot update these options.",
            );
        }
        let str_val = match val {
            JsonValue::String(s) => s.clone(),
            JsonValue::Bool(b) => if *b { "yes" } else { "no" }.to_owned(),
            JsonValue::Number(n) => n.to_string(),
            other => serde_json::to_string(other).unwrap_or_default(),
        };
        match name.as_str() {
            "woocommerce_currency" => {
                settings.currency = str_val.clone();
                settings_dirty = true;
            }
            "woocommerce_store_address" => {
                settings.store_address = str_val.clone();
                settings_dirty = true;
            }
            "woocommerce_store_city" => {
                settings.store_city = str_val.clone();
                settings_dirty = true;
            }
            "woocommerce_store_postcode" => {
                settings.store_postcode = str_val.clone();
                settings_dirty = true;
            }
            "woocommerce_default_country" => {
                if let Some((c, s)) = str_val.split_once(':') {
                    settings.store_country = c.to_owned();
                    settings.store_state = s.to_owned();
                } else {
                    settings.store_country = str_val.clone();
                    settings.store_state.clear();
                }
                settings_dirty = true;
            }
            "woocommerce_calc_taxes" => {
                settings.taxes_enabled = matches!(str_val.as_str(), "yes" | "true" | "1");
                settings_dirty = true;
            }
            "woocommerce_prices_include_tax" => {
                settings.prices_include_tax = matches!(str_val.as_str(), "yes" | "true" | "1");
                settings_dirty = true;
            }
            "woocommerce_enable_coupons" => {
                settings.enable_coupons = matches!(str_val.as_str(), "yes" | "true" | "1");
                settings_dirty = true;
            }
            "woocommerce_enable_reviews" => {
                settings.enable_reviews = matches!(str_val.as_str(), "yes" | "true" | "1");
                settings_dirty = true;
            }
            _ => {}
        }
        let ok = wp_options::update_option(cx, name, str_val).is_ok();
        results.insert(name.clone(), JsonValue::Bool(ok));
    }
    if settings_dirty {
        let _ = save_settings(cx, &settings);
    }
    json_ok(200, JsonValue::Object(results))
}

fn handle_onboarding_tasks<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let base = site_url.trim_end_matches('/');
    let products = fetch_all_products(cx).unwrap_or_default();
    let has_products = !products.is_empty();
    let gateways = list_gateways_with_custom(cx, settings);
    let has_payments = gateways.iter().any(|g| g.enabled);
    let has_tax_rates = !list_tax_rates(cx).unwrap_or_default().is_empty();
    let has_shipping = !list_shipping_zones(cx).unwrap_or_default().is_empty();
    let has_store_details = !settings.store_country.is_empty() && !settings.store_name.is_empty();

    let dismissed: HashSet<String> =
        read_json_option::<_, Vec<String>>(cx, OPTION_TASK_LIST_DISMISSED)
            .unwrap_or_default()
            .into_iter()
            .collect();
    let is_hidden = wp_options::get_option_as::<_, String>(cx, OPTION_TASK_LIST_HIDDEN)
        .is_some_and(|v| v == "yes");

    let make_task = |id: &str,
                     title: &str,
                     content: &str,
                     action_url: Option<String>,
                     is_complete: bool,
                     time: &str,
                     additional_data: JsonValue| {
        let is_dismissed = dismissed.contains(id);
        json!({
            "id": id,
            "parentId": "setup",
            "title": title,
            "badge": "",
            "canView": true,
            "content": content,
            "additionalInfo": "",
            "actionLabel": "Let's go",
            "actionUrl": action_url,
            "imageUrl": format!("{base}/wp-content/plugins/wprs-commerce/assets/images/task_list/sales-section-illustration.svg"),
            "imageAlt": title,
            "isComplete": is_complete,
            "isInProgress": false,
            "inProgressLabel": "In progress",
            "time": time,
            "level": 3,
            "isActioned": is_complete,
            "isDismissed": is_dismissed,
            "isDismissable": true,
            "isSnoozed": false,
            "isSnoozeable": false,
            "isVisited": false,
            "isDisabled": false,
            "snoozedUntil": null,
            "additionalData": additional_data,
            "eventPrefix": "tasklist_",
            "recordViewEvent": false
        })
    };

    let tasks = vec![
        make_task(
            "products",
            "Add your products",
            "Start by adding the first product to your store. You can add your products manually or import via CSV.",
            Some(cx.host_admin_url("edit.php?post_type=product")),
            has_products,
            "1 minute per product",
            json!({ "hasProducts": has_products }),
        ),
        make_task(
            "payments",
            "Set up payments",
            "Choose payment providers and enable payment methods at checkout.",
            Some(cx.host_admin_url("admin.php?page=wc-settings&tab=checkout")),
            has_payments,
            "2 minutes",
            json!({}),
        ),
        make_task(
            "tax",
            "Collect sales tax",
            "Configure tax rates and calculation options for your store.",
            Some(cx.host_admin_url("admin.php?page=wc-settings&tab=tax")),
            has_tax_rates || !settings.taxes_enabled,
            "1 minute",
            json!({}),
        ),
        make_task(
            "shipping",
            "Set up shipping",
            "Configure shipping zones and delivery rates for your customers.",
            Some(cx.host_admin_url("admin.php?page=wc-settings&tab=shipping")),
            has_shipping,
            "1 minute",
            json!({}),
        ),
        make_task(
            "store_details",
            "Personalize your store",
            "Review your store address, currency, and storefront appearance.",
            Some(cx.host_admin_url("admin.php?page=wc-settings&tab=general")),
            has_store_details,
            "1 minute",
            json!({}),
        ),
    ];

    let all_complete = has_products && has_payments && has_shipping && has_store_details;
    json_ok(
        200,
        json!([
            {
                "id": "setup",
                "title": "Get ready to start selling",
                "isHidden": is_hidden,
                "isVisible": !is_hidden,
                "isComplete": all_complete,
                "tasks": tasks
            }
        ]),
    )
}

fn handle_onboarding_task_action<C: PluginHost>(
    cx: &mut C,
    task_id: &str,
    action: &str,
) -> PluginRestResponse {
    let mut dismissed: Vec<String> =
        read_json_option(cx, OPTION_TASK_LIST_DISMISSED).unwrap_or_default();
    match action {
        "dismiss" => {
            if !dismissed.iter().any(|d| d == task_id) {
                dismissed.push(task_id.to_owned());
            }
            write_json_option(cx, OPTION_TASK_LIST_DISMISSED, &dismissed);
        }
        "undo_dismiss" => {
            dismissed.retain(|d| d != task_id);
            write_json_option(cx, OPTION_TASK_LIST_DISMISSED, &dismissed);
        }
        "hide" => {
            let _ = wp_options::update_option(cx, OPTION_TASK_LIST_HIDDEN, "yes".to_owned());
        }
        "unhide" => {
            let _ = wp_options::update_option(cx, OPTION_TASK_LIST_HIDDEN, "no".to_owned());
        }
        _ => {}
    }
    json_ok(
        200,
        json!({
            "id": task_id,
            "isDismissed": dismissed.iter().any(|d| d == task_id),
            "isActioned": action == "action"
        }),
    )
}

fn handle_onboarding_profile_get<C: PluginHost>(cx: &mut C) -> PluginRestResponse {
    let stored: Option<JsonValue> = read_json_option(cx, OPTION_ONBOARDING_PROFILE);
    let profile = stored.unwrap_or_else(|| {
        json!({
            "completed": true,
            "skipped": true,
            "industry": null,
            "business_extensions": null,
            "is_agree_marketing": null,
            "store_email": null,
            "is_store_country_set": true,
            "is_plugins_page_skipped": true,
            "business_choice": null,
            "selling_online_answer": null,
            "selling_platforms": null,
            "wccom_connected": false
        })
    });
    json_ok(200, profile)
}

fn handle_onboarding_profile_post<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> PluginRestResponse {
    let patch = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let mut profile: JsonMap<String, JsonValue> = read_json_option(cx, OPTION_ONBOARDING_PROFILE)
        .and_then(|v: JsonValue| v.as_object().cloned())
        .unwrap_or_default();
    if let Some(obj) = patch.as_object() {
        for (k, v) in obj {
            profile.insert(k.clone(), v.clone());
        }
    }
    let val = JsonValue::Object(profile);
    write_json_option(cx, OPTION_ONBOARDING_PROFILE, &val);
    json_ok(200, val)
}

fn handle_payments_providers<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let base = site_url.trim_end_matches('/');
    let gateways = list_gateways_with_custom(cx, settings);
    let offline_ids = ["bacs", "cheque", "cod"];

    let mut providers = Vec::new();
    let mut offline_payment_methods = Vec::new();
    let mut order_idx = 0i64;

    for g in &gateways {
        let is_offline = offline_ids.contains(&g.id.as_str());
        let icon_file = match g.id.as_str() {
            "bacs" => "bacs.svg",
            "cheque" => "cheque.svg",
            "cod" => "cod.svg",
            _ => "cod.svg",
        };
        let icon = format!(
            "{base}/wp-content/plugins/wprs-commerce/assets/images/payment_methods/{icon_file}"
        );
        let settings_url = if is_offline {
            cx.host_admin_url(&format!(
                "admin.php?page=wc-settings&tab=checkout&path=%2Foffline%2F{}&from=WCADMIN_PAYMENT_SETTINGS",
                g.id
            ))
        } else {
            cx.host_admin_url(&format!(
                "admin.php?page=wc-settings&tab=checkout&section={}",
                g.id
            ))
        };

        let entry = json!({
            "id": g.id,
            "_order": order_idx,
            "_type": if is_offline { "offline_pm" } else { "gateway" },
            "title": g.title,
            "description": g.description,
            "supports": g.supports,
            "plugin": {
                "_type": "wporg",
                "slug": "woocommerce",
                "file": "",
                "status": "active"
            },
            "icon": icon,
            "links": [],
            "state": {
                "enabled": g.enabled,
                "account_connected": true,
                "needs_setup": false,
                "test_mode": g.id == "stripe" && settings.stripe_test_mode,
                "dev_mode": false
            },
            "management": {
                "_links": {
                    "settings": { "href": settings_url }
                }
            },
            "onboarding": {
                "type": "external",
                "state": {
                    "supported": true,
                    "started": true,
                    "completed": true,
                    "test_mode": false
                },
                "messages": [],
                "_links": {
                    "onboard": { "href": settings_url }
                },
                "recommended_payment_methods": []
            }
        });
        order_idx += 1;

        if is_offline {
            offline_payment_methods.push(entry);
        } else {
            providers.push(entry);
        }
    }

    providers.push(json!({
        "id": "_wc_offline_payment_methods_group",
        "_order": order_idx,
        "_type": "offline_pms_group",
        "title": "Take offline payments",
        "description": "Accept payments offline using multiple different methods. These can also be used to test purchases.",
        "plugin": {
            "_type": "wporg",
            "slug": "woocommerce",
            "file": "",
            "status": "active"
        },
        "icon": format!("{base}/wp-content/plugins/wprs-commerce/assets/images/payment_methods/cod.svg"),
        "management": {
            "_links": {
                "settings": {
                    "href": cx.host_admin_url("admin.php?page=wc-settings&tab=checkout&path=/offline")
                }
            }
        },
        "_links": []
    }));

    json_ok(
        200,
        json!({
            "providers": providers,
            "offline_payment_methods": offline_payment_methods,
            "suggestions": [],
            "suggestion_categories": [
                {
                    "id": "express_checkout",
                    "_priority": 10,
                    "title": "Wallets & Express checkouts",
                    "description": "Allow shoppers to fast-track the checkout process with express options."
                },
                {
                    "id": "bnpl",
                    "_priority": 20,
                    "title": "Buy Now, Pay Later",
                    "description": "Offer flexible payment options to your shoppers."
                },
                {
                    "id": "psp",
                    "_priority": 40,
                    "title": "Payment Providers",
                    "description": "Give your shoppers additional ways to pay."
                }
            ]
        }),
    )
}

fn handle_email_listing<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let templates = list_email_templates(settings);
    let items: Vec<JsonValue> = templates
        .into_iter()
        .map(|t| {
            json!({
                "id": t.id,
                "title": t.title,
                "description": t.description,
                "recipient_type": t.recipient_type,
                "recipients": t.recipient_display,
                "enabled": t.enabled,
                "subject": t.default_subject,
                "heading": t.default_heading,
                "manage_url": cx.host_admin_url(&format!(
                    "admin.php?page=wc-settings&tab=email&section={}",
                    t.id
                ))
            })
        })
        .collect();
    json_ok(200, JsonValue::Array(items))
}
