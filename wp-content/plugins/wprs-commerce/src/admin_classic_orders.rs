//! Classic WP-Admin Orders screens (`Orders List`, `Add New Order`, `Edit Order`)
//! matching WooCommerce 11.3.1 HPOS DOM structure, CSS classes, form field names,
//! metaboxes, Backbone modal templates, and interactive behavior 1:1.

use crate::cart::Address;
use crate::catalog::{ProductFilter, list_products};
use crate::coupons::get_coupon_by_code;
use crate::downloads::{grant_downloads_for_order, list_downloads_for_order};
use crate::emails::{
    send_customer_invoice_email, send_customer_note_email, send_new_order_admin_email,
};
use crate::locale::{format_address, list_countries};
use crate::money::{cents_to_decimal_str, parse_decimal_to_cents};
use crate::orders::{
    Order, OrderFilter, OrderNote, OrderRefund, VALID_ORDER_STATUSES, add_order_line_item,
    add_order_note, create_order_direct, create_refund, delete_order, get_order, list_customers,
    list_order_notes, list_order_refunds, list_orders, remove_order_line_item,
    update_order_details, update_order_status,
};
use crate::payments::list_gateways;
use crate::schema::{ensure_schema, sql_str};
use crate::settings::{CommerceSettings, load_settings};
use crate::storefront::esc;
use crate::wc_settings_js::{ClassicScreenKind, classic_admin_head_and_footer, wc_11_chrome_bar};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Write as _;
use wprs_php::{Key, Value as PhpValue};
use wprs_sdk::{AdminPageRequest, AdminPageResponse, PluginHost};

const ADMIN_NONCE_ACTION: &str = "wprs_commerce_admin";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OrderCustomField {
    id: i64,
    key: String,
    value: String,
}

fn check_admin_access<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> Result<(), AdminPageResponse> {
    if !crate::roles::can_manage_commerce(cx) {
        return Err(AdminPageResponse::Error {
            status: 403,
            message: "Sorry, you are not allowed to manage Commerce orders.".into(),
        });
    }
    if let Err(e) = ensure_schema(cx) {
        return Err(AdminPageResponse::Error {
            status: 500,
            message: format!("Commerce database error: {e}"),
        });
    }
    if req.is_post() {
        let sent = req
            .post_str("wprs_commerce_nonce")
            .or_else(|| req.post_str("_wpnonce"))
            .unwrap_or_default();
        if !cx.host_verify_nonce(&sent, ADMIN_NONCE_ACTION) {
            return Err(AdminPageResponse::Error {
                status: 403,
                message: "Security check failed (invalid nonce). Please refresh and try again."
                    .into(),
            });
        }
    }
    Ok(())
}

fn post_i64_list(req: &AdminPageRequest, name: &str) -> Vec<i64> {
    match req.post.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(PhpValue::Array(arr)) => {
            let mut ids = Vec::new();
            for (_, v) in arr.iter() {
                let parsed = match v {
                    PhpValue::Int(n) => Some(*n),
                    PhpValue::String(b) => String::from_utf8_lossy(b).trim().parse::<i64>().ok(),
                    _ => None,
                };
                if let Some(id) = parsed
                    && id > 0
                    && !ids.contains(&id)
                {
                    ids.push(id);
                }
            }
            ids
        }
        Some(PhpValue::Int(n)) if *n > 0 => vec![*n],
        Some(PhpValue::String(b)) => String::from_utf8_lossy(b)
            .split(',')
            .filter_map(|p| p.trim().parse::<i64>().ok())
            .filter(|&id| id > 0)
            .collect(),
        _ => Vec::new(),
    }
}

fn normalize_status_input(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let stripped = trimmed.strip_prefix("wc-").unwrap_or(&trimmed);
    match stripped {
        "pending" | "processing" | "on-hold" | "completed" | "cancelled" | "refunded"
        | "failed" => stripped.to_owned(),
        "checkout-draft" | "auto-draft" | "draft" => "pending".to_owned(),
        _ => "pending".to_owned(),
    }
}

fn order_status_label(status: &str) -> &'static str {
    match status {
        "pending" => "Pending payment",
        "processing" => "Processing",
        "on-hold" => "On hold",
        "completed" => "Completed",
        "cancelled" => "Cancelled",
        "refunded" => "Refunded",
        "failed" => "Failed",
        "trash" => "Trash",
        _ => "Pending payment",
    }
}

fn order_status_tooltip(status: &str) -> &'static str {
    match status {
        "pending" => {
            "The order has been received, but no payment has been made. Pending payment orders are generally awaiting customer action."
        }
        "on-hold" => {
            "The order is awaiting payment confirmation. Stock is reduced, but you need to confirm payment."
        }
        "processing" => {
            "Payment has been received (paid), and the stock has been reduced. The order is awaiting fulfillment."
        }
        "completed" => "Order fulfilled and complete.",
        "failed" => {
            "The customer's payment failed or was declined, and no payment has been successfully made."
        }
        "cancelled" => "The order was canceled by an admin or the customer.",
        "refunded" => {
            "Orders are automatically put in the Refunded status when an admin or shop manager has fully refunded the order's value after payment."
        }
        _ => "",
    }
}

/// Order attribution origin (`OrderAttributionController::get_origin_label()`): orders without
/// attribution data show `Unknown`; admin-created orders are `Web admin`.
fn format_order_origin(created_via: &str) -> &'static str {
    match created_via.trim().to_ascii_lowercase().as_str() {
        "admin" | "manual" => "Web admin",
        "pos-rest-api" => "Point of Sale",
        _ => "Unknown",
    }
}

/// `WC_Order::get_formatted_*_address()`: country line omitted for the store base country.
fn format_admin_address(addr: &Address, base_country: &str) -> String {
    let formatted = format_address(addr);
    let cc = addr.country.trim();
    if !cc.is_empty() && cc.eq_ignore_ascii_case(base_country.trim()) {
        let name = crate::locale::country_name(&cc.to_ascii_uppercase());
        let mut lines: Vec<&str> = formatted.lines().collect();
        if lines.last().is_some_and(|l| l.trim() == name) {
            lines.pop();
        }
        return lines.join("\n");
    }
    formatted
}

/// Order note timestamp (`F j, Y \a\t g:i a`), e.g. `December 5, 2026 at 2:34 am`.
fn format_note_date(raw: &str) -> String {
    let t = raw.trim().replace('T', " ");
    let head = t.get(..19).unwrap_or(&t);
    match chrono::NaiveDateTime::parse_from_str(head, "%Y-%m-%d %H:%M:%S") {
        Ok(dt) => format!("{} at {}", dt.format("%B %-d, %Y"), dt.format("%-I:%M %P")),
        Err(_) => t,
    }
}

/// Sales channel bucket used by the `_created_via` list filter (`admin`, `checkout`, `store-api`, `pos-rest-api`).
fn sales_channel_of(created_via: &str) -> &'static str {
    match created_via.trim().to_ascii_lowercase().as_str() {
        "admin" | "manual" => "admin",
        "store_api" | "store-api" | "blocks" => "store-api",
        "pos-rest-api" => "pos-rest-api",
        _ => "checkout",
    }
}

/// `ListTable::render_order_date_column()`: `X minutes ago` within 24 hours, otherwise `M j, Y`;
/// title is `F j, Y g:i a`.
fn format_list_date(raw: &str, now: chrono::NaiveDateTime) -> (String, String, String) {
    let t = raw.trim().replace('T', " ");
    let head = t.get(..19).unwrap_or(&t);
    let Ok(dt) = chrono::NaiveDateTime::parse_from_str(head, "%Y-%m-%d %H:%M:%S") else {
        return format_wc_date_display(raw);
    };
    let iso = format!("{}+00:00", dt.format("%Y-%m-%dT%H:%M:%S"));
    let title = format!("{} {}", dt.format("%B %-d, %Y"), dt.format("%-I:%M %P"));
    let diff = now.signed_duration_since(dt).num_seconds();
    let shown = if (0..86_400).contains(&diff) {
        let plural = |n: i64, unit: &str| {
            if n == 1 {
                format!("1 {unit} ago")
            } else {
                format!("{n} {unit}s ago")
            }
        };
        if diff < 60 {
            plural(diff.max(1), "second")
        } else if diff < 3600 {
            plural(diff / 60, "minute")
        } else {
            plural((diff + 1800) / 3600, "hour")
        }
    } else {
        dt.format("%b %-d, %Y").to_string()
    };
    (shown, title, iso)
}

fn format_wc_date_display(raw: &str) -> (String, String, String) {
    let trimmed = raw.trim();
    if trimmed.len() >= 10 {
        let parts: Vec<&str> = trimmed[..10].split('-').collect();
        if parts.len() == 3 {
            let month = match parts[1] {
                "01" => "Jan",
                "02" => "Feb",
                "03" => "Mar",
                "04" => "Apr",
                "05" => "May",
                "06" => "Jun",
                "07" => "Jul",
                "08" => "Aug",
                "09" => "Sep",
                "10" => "Oct",
                "11" => "Nov",
                "12" => "Dec",
                _ => parts[1],
            };
            let day = parts[2].trim_start_matches('0');
            let day = if day.is_empty() { "1" } else { day };
            let short_date = format!("{month} {day}, {}", parts[0]);
            let time_hm = trimmed.get(11..16).unwrap_or("00:00");
            let full_title = format!("{short_date} at {time_hm}");
            let iso = if trimmed.len() >= 19 {
                format!("{}T{}+00:00", &trimmed[..10], &trimmed[11..19])
            } else {
                format!("{}T00:00:00+00:00", &trimmed[..10])
            };
            return (short_date, full_title, iso);
        }
    }
    (trimmed.to_owned(), trimmed.to_owned(), trimmed.to_owned())
}

fn split_order_datetime(raw: &str) -> (String, String, String, String) {
    let t = raw.trim();
    if t.len() >= 16 {
        let d = t[..10].to_owned();
        let h = t[11..13].to_owned();
        let m = t[14..16].to_owned();
        let s = t.get(17..19).unwrap_or("00").to_owned();
        return (d, h, m, s);
    }
    let now = chrono::Utc::now();
    (
        now.format("%Y-%m-%d").to_string(),
        now.format("%H").to_string(),
        now.format("%M").to_string(),
        now.format("%S").to_string(),
    )
}

fn wc_price_html(cents: i64, settings: &CommerceSettings) -> String {
    let formatted = settings.format_price(cents);
    format!(
        r##"<span class="woocommerce-Price-amount amount"><bdi>{}</bdi></span>"##,
        esc(&formatted)
    )
}

fn render_postbox(
    id: &str,
    title_html: &str,
    aria_label: &str,
    extra_class: &str,
    inside_html: &str,
) -> String {
    format!(
        r##"<div id="{id}" class="postbox {extra_class}" role="region" aria-label="{aria}">
<div class="postbox-header"><h2 class="hndle" id="{id}-title">{title_html}</h2>
<div class="handle-actions hide-if-no-js">
<button type="button" class="handle-order-higher" aria-disabled="false" aria-describedby="{id}-title"><span class="screen-reader-text">Move up</span><span class="order-higher-indicator" aria-hidden="true"></span></button>
<button type="button" class="handle-order-lower" aria-disabled="false" aria-describedby="{id}-title"><span class="screen-reader-text">Move down</span><span class="order-lower-indicator" aria-hidden="true"></span></button>
<button type="button" class="handlediv" aria-expanded="true" aria-describedby="{id}-title"><span class="screen-reader-text">Toggle panel: {aria}</span><span class="toggle-indicator" aria-hidden="true"></span></button>
</div></div><div class="inside">{inside_html}</div>
</div>"##,
        id = esc(id),
        extra_class = esc(extra_class),
        aria = esc(aria_label),
    )
}

fn load_order_custom_fields<C: PluginHost>(cx: &mut C, order_id: i64) -> Vec<OrderCustomField> {
    if order_id <= 0 {
        return Vec::new();
    }
    let key = format!("wprs_wc_order_meta_{order_id}");
    wprs_sdk::options::get_option_as::<_, String>(cx, &key)
        .and_then(|raw| serde_json::from_str::<Vec<OrderCustomField>>(&raw).ok())
        .unwrap_or_default()
}

fn save_order_custom_fields<C: PluginHost>(cx: &mut C, order_id: i64, fields: &[OrderCustomField]) {
    if order_id <= 0 {
        return;
    }
    let key = format!("wprs_wc_order_meta_{order_id}");
    if let Ok(json) = serde_json::to_string(fields) {
        let _ = wprs_sdk::options::update_option(cx, &key, json);
    }
}

fn parse_address_from_post(req: &AdminPageRequest, prefix: &str, fallback: &Address) -> Address {
    let field = |name: &str, def: &str| -> String {
        req.post_str(&format!("{prefix}{name}"))
            .unwrap_or_else(|| def.to_owned())
            .trim()
            .to_owned()
    };
    Address {
        first_name: field("first_name", &fallback.first_name),
        last_name: field("last_name", &fallback.last_name),
        company: field("company", &fallback.company),
        address_1: field("address_1", &fallback.address_1),
        address_2: field("address_2", &fallback.address_2),
        city: field("city", &fallback.city),
        state: field("state", &fallback.state),
        postcode: field("postcode", &fallback.postcode),
        country: field("country", &fallback.country),
        email: field("email", &fallback.email),
        phone: field("phone", &fallback.phone),
    }
}

fn render_country_options(selected: &str) -> String {
    let mut out = String::from(r##"<option value="">Select a country / region&hellip;</option>"##);
    for c in list_countries() {
        let sel = if c.code.eq_ignore_ascii_case(selected) {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(
            out,
            r##"<option value="{}"{sel}>{}</option>"##,
            esc(c.code),
            esc(c.name)
        );
    }
    out
}

fn notice_banner(notice: Option<&(bool, String)>) -> String {
    let Some((ok, msg)) = notice else {
        return String::new();
    };
    let cls = if *ok {
        "notice notice-success is-dismissible"
    } else {
        "notice notice-error is-dismissible"
    };
    format!(
        r##"<div id="message" class="{cls}"><p>{}</p></div>"##,
        esc(msg)
    )
}

fn orders_body_classes() -> Vec<String> {
    vec![
        "woocommerce-page".into(),
        "woocommerce-admin-page".into(),
        "woocommerce-embed-page".into(),
        "woocommerce_page_wc-orders".into(),
        "post-type-shop_order".into(),
        "wc-wp-version-gte-53".into(),
        "wc-wp-version-gte-55".into(),
        "wc-wp-version-gte-70".into(),
    ]
}

/// Main entrypoint for WooCommerce 11.3.1 Classic Orders screens (`admin.php?page=wc-orders`).
///
/// Dispatches to:
/// - Orders List (`page=wc-orders`)
/// - Add New Order (`page=wc-orders&action=new`)
/// - Edit Order (`page=wc-orders&action=edit&id=N`)
pub fn handle_wc_orders<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let action_q = req.get_str("action").unwrap_or_default();
    let order_id_q = req
        .get_str("id")
        .or_else(|| req.get_str("order_id"))
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);

    // CSV export of orders
    if req.get_str("export").as_deref() == Some("csv") {
        return export_orders_csv(cx, &settings);
    }

    // Direct trash link from edit screen (requires per-order CSRF nonce)
    if action_q == "trash" && order_id_q > 0 {
        let sent = req.get_str("_wpnonce").unwrap_or_default();
        if !cx.host_verify_nonce(&sent, &format!("trash-order_{order_id_q}")) {
            return AdminPageResponse::Error {
                status: 403,
                message: "Security check failed (invalid nonce). Please refresh and try again."
                    .into(),
            };
        }
        let _ = delete_order(cx, order_id_q);
        return AdminPageResponse::Redirect("/wp-admin/admin.php?page=wc-orders&trashed=1".into());
    }

    // Add New Order or Edit Order screen
    if action_q == "new" || (action_q == "edit" && order_id_q > 0) || order_id_q > 0 {
        return handle_order_edit_screen(cx, req, &settings, action_q == "new", order_id_q);
    }

    // Default: Orders List screen
    handle_orders_list_screen(cx, req, &settings)
}

fn export_orders_csv<C: PluginHost>(cx: &mut C, settings: &CommerceSettings) -> AdminPageResponse {
    let page = list_orders(
        cx,
        &OrderFilter {
            page: 1,
            per_page: 5000,
            ..Default::default()
        },
    )
    .unwrap_or(crate::orders::OrderPage {
        orders: Vec::new(),
        total: 0,
        page: 1,
        per_page: 5000,
    });
    let mut csv = String::from(
        "order_id,order_number,status,date,customer_name,customer_email,total,currency,payment_method,origin\n",
    );
    for o in &page.orders {
        let row = crate::csv_io::format_csv_row(&[
            &o.id.to_string(),
            &o.order_number,
            &o.status,
            &o.created_at,
            &o.billing.full_name(),
            &o.customer_email,
            &cents_to_decimal_str(o.total_cents, &settings.currency),
            &o.currency,
            &o.payment_method_title,
            format_order_origin(&o.created_via),
        ]);
        csv.push_str(&row);
        csv.push('\n');
    }
    AdminPageResponse::Download {
        content_type: "text/csv; charset=utf-8".into(),
        filename: "woocommerce-orders.csv".into(),
        body: csv.into_bytes(),
    }
}

fn handle_orders_list_screen<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    settings: &CommerceSettings,
) -> AdminPageResponse {
    let mut notice: Option<(bool, String)> = None;

    if req.get_str("trashed").as_deref() == Some("1") {
        notice = Some((true, "Order moved to the Trash.".into()));
    } else if let Some(changed) = req.get_str("changed") {
        notice = Some((true, format!("{changed} order(s) updated.")));
    }

    // Handle POST bulk actions or quick status change
    if req.is_post() {
        let bulk = req
            .post_str("action")
            .filter(|a| !a.is_empty() && a != "-1")
            .or_else(|| {
                req.post_str("action2")
                    .filter(|a| !a.is_empty() && a != "-1")
            })
            .unwrap_or_default();
        let mut ids = post_i64_list(req, "id");
        if ids.is_empty() {
            ids = post_i64_list(req, "post");
        }
        if !bulk.is_empty() && !ids.is_empty() {
            let mut changed = 0usize;
            for oid in ids {
                if bulk == "trash" || bulk == "delete" {
                    if delete_order(cx, oid).unwrap_or(false) {
                        changed += 1;
                    }
                } else if let Some(st) = bulk.strip_prefix("mark_")
                    && update_order_status(cx, oid, st, None, "admin").is_ok()
                {
                    changed += 1;
                }
            }
            return AdminPageResponse::Redirect(format!(
                "/wp-admin/admin.php?page=wc-orders&changed={changed}"
            ));
        }

        if req.post_str("op").as_deref() == Some("mark_status")
            && let (Some(oid), Some(st)) = (
                req.post_str("order_id").and_then(|s| s.parse::<i64>().ok()),
                req.post_str("new_status"),
            )
        {
            match update_order_status(cx, oid, &st, None, "admin") {
                Ok(_) => {
                    return AdminPageResponse::Redirect(
                        "/wp-admin/admin.php?page=wc-orders&changed=1".into(),
                    );
                }
                Err(e) => notice = Some((false, e)),
            }
        }
    }

    let status_filter = req
        .get_str("status")
        .filter(|s| !s.is_empty() && s != "all")
        .map(|s| s.strip_prefix("wc-").unwrap_or(&s).to_owned());
    let search = req.get_str("s").filter(|s| !s.trim().is_empty());
    let search_filter = req.get_str("search-filter").unwrap_or_else(|| "all".into());
    let customer_filter = req
        .get_str("_customer_user")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&id| id > 0);
    let month_filter = req.get_str("m").filter(|m| !m.is_empty() && m != "0");
    let created_via_filter = req.get_str("_created_via").filter(|v| !v.trim().is_empty());
    let paged = req
        .get_str("paged")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = 20usize;

    // Fetch all orders for counts and date dropdown
    let all_orders_page = list_orders(
        cx,
        &OrderFilter {
            page: 1,
            per_page: 2000,
            ..Default::default()
        },
    )
    .unwrap_or(crate::orders::OrderPage {
        orders: Vec::new(),
        total: 0,
        page: 1,
        per_page: 2000,
    });

    let mut status_counts: HashMap<String, i64> = HashMap::new();
    let mut months: Vec<String> = Vec::new();
    for o in &all_orders_page.orders {
        *status_counts.entry(o.status.clone()).or_insert(0) += 1;
        if o.created_at.len() >= 7 {
            let ym = o.created_at[..7].replace('-', "");
            if !months.contains(&ym) {
                months.push(ym);
            }
        }
    }
    let total_all = all_orders_page.total;

    // Filtered orders. Month / sales-channel filters are applied before pagination.
    let needs_memory_filter = month_filter.is_some() || created_via_filter.is_some();
    let mut filtered_page = list_orders(
        cx,
        &OrderFilter {
            status: status_filter.clone(),
            customer_id: customer_filter,
            search: search.clone(),
            page: if needs_memory_filter { 1 } else { paged },
            per_page: if needs_memory_filter { 5000 } else { per_page },
            ..Default::default()
        },
    )
    .unwrap_or(crate::orders::OrderPage {
        orders: Vec::new(),
        total: 0,
        page: paged,
        per_page,
    });

    if needs_memory_filter {
        if let Some(ref ym) = month_filter
            && ym.len() == 6
        {
            let prefix = format!("{}-{}", &ym[..4], &ym[4..6]);
            filtered_page
                .orders
                .retain(|o| o.created_at.starts_with(&prefix));
        }
        if let Some(ref via) = created_via_filter {
            let wanted: Vec<&str> = via.split(',').map(str::trim).collect();
            filtered_page
                .orders
                .retain(|o| wanted.contains(&sales_channel_of(&o.created_via)));
        }
        filtered_page.total = filtered_page.orders.len() as i64;
        let start = (paged - 1) * per_page;
        filtered_page.orders = filtered_page
            .orders
            .into_iter()
            .skip(start)
            .take(per_page)
            .collect();
    }

    let customers = list_customers(cx).unwrap_or_default();
    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let total_pages = ((filtered_page.total as usize).max(1)).div_ceil(per_page);

    let (head_html, mut footer_html) =
        classic_admin_head_and_footer(cx, settings, ClassicScreenKind::OrdersList);

    let mut html = String::with_capacity(16384);
    html.push_str(&wc_11_chrome_bar("Orders"));
    html.push_str(r##"<div class="wrap">"##);
    html.push_str(r##"<h1 class="wp-heading-inline">Orders</h1>"##);
    html.push_str(
        r##" <a href="/wp-admin/admin.php?page=wc-orders&amp;action=new" class="page-title-action">Add order</a>"##,
    );
    html.push_str(r##"<hr class="wp-header-end">"##);
    html.push_str(
        r##"<div id="wc-lost-connection-notice" class="notice error hidden"><p><span class="spinner"></span> <strong>Connection lost.</strong> Saving has been disabled until you are reconnected.</p></div>"##,
    );
    html.push_str(&notice_banner(notice.as_ref()));

    if total_all == 0 && search.is_none() && status_filter.is_none() {
        html.push_str(
            r##"<div class="woocommerce-BlankState woocommerce-BlankState--orders">
<h2 class="woocommerce-BlankState-message">When you receive a new order, it will appear here.</h2>
<div class="woocommerce-BlankState-buttons">
<a class="woocommerce-BlankState-cta button-primary button" href="/wp-admin/admin.php?page=wc-orders&amp;action=new">Create order</a>
</div>
</div>"##,
        );
    } else {
        // `ListTable::get_views()` status links.
        html.push_str(r##"<ul class="subsubsub">"##);
        let all_cls = if status_filter.is_none() {
            r##" class="current" aria-current="page""##
        } else {
            ""
        };
        let mut status_items = vec![format!(
            r##"<li class="all"><a href="/wp-admin/admin.php?page=wc-orders&amp;status=all"{all_cls}>All <span class="count">({total_all})</span></a>"##
        )];
        for &st in VALID_ORDER_STATUSES {
            let cnt = *status_counts.get(st).unwrap_or(&0);
            if cnt == 0 && status_filter.as_deref() != Some(st) {
                continue;
            }
            let cur = if status_filter.as_deref() == Some(st) {
                r##" class="current" aria-current="page""##
            } else {
                ""
            };
            status_items.push(format!(
                r##"<li class="wc-{st}"><a href="/wp-admin/admin.php?page=wc-orders&amp;status=wc-{st}"{cur}>{} <span class="count">({cnt})</span></a>"##,
                order_status_label(st)
            ));
        }
        let last = status_items.len().saturating_sub(1);
        for (idx, item) in status_items.iter().enumerate() {
            html.push_str(item);
            html.push_str(if idx < last { " |</li>" } else { "</li>" });
        }
        html.push_str("</ul>");

        // Single `#wc-orders-filter` form (search box, tablenav, table) like `ListTable::display()`.
        // Bulk actions POST back to this screen; the search/filter buttons switch to GET.
        html.push_str(
            r##"<form id="wc-orders-filter" method="post" action="/wp-admin/admin.php?page=wc-orders">"##,
        );
        html.push_str(r##"<input type="hidden" name="page" value="wc-orders" />"##);
        if let Some(ref st) = status_filter {
            let _ = write!(
                html,
                r##"<input type="hidden" name="status" value="wc-{}" />"##,
                esc(st)
            );
        }
        html.push_str(r##"<p class="search-box">"##);
        html.push_str(
            r##"<label class="screen-reader-text" for="orders-search-input-search-input">Search orders:</label>"##,
        );
        let _ = write!(
            html,
            r##"<input type="search" id="orders-search-input-search-input" name="s" value="{}" />"##,
            esc(search.as_deref().unwrap_or(""))
        );
        html.push_str(r##" <select name="search-filter" id="order-search-filter">"##);
        for (val, label) in [
            ("order_id", "Order ID"),
            ("customer_email", "Customer Email"),
            ("customers", "Customers"),
            ("products", "Products"),
            ("all", "All"),
        ] {
            let sel = if search_filter == val {
                r##" selected="selected""##
            } else {
                ""
            };
            let _ = write!(html, r##"<option value="{val}"{sel}>{label}</option>"##);
        }
        html.push_str(
            r##"</select> <input type="submit" id="search-submit" class="button" value="Search orders" formmethod="get" formaction="/wp-admin/admin.php" /></p>"##,
        );
        let _ = write!(
            html,
            r##"<input type="hidden" id="_wpnonce" name="_wpnonce" value="{n}" /><input type="hidden" name="_wp_http_referer" value="/wp-admin/admin.php?page=wc-orders" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />"##,
            n = esc(&nonce)
        );

        let bulk_select = |name: &str, id: &str, submit_id: &str| -> String {
            format!(
                r##"<div class="alignleft actions bulkactions">
<label for="{id}" class="screen-reader-text">Select bulk action</label><select name="{name}" id="{id}">
<option value="-1">Bulk actions</option>
<option value="mark_processing">Change status to processing</option>
<option value="mark_on-hold">Change status to on-hold</option>
<option value="mark_completed">Change status to completed</option>
<option value="mark_cancelled">Change status to cancelled</option>
<option value="trash">Move to Trash</option>
</select>
<input type="submit" name="bulk_action" id="{submit_id}" class="button action button-compact" value="Apply" />
</div>"##
            )
        };

        // Pagination (`WP_List_Table::pagination()`).
        let pagination = |which: &str| -> String {
            let one_page_cls = if total_pages <= 1 { " one-page" } else { "" };
            let mut p = format!(
                r##"<div class="tablenav-pages{one_page_cls}"><span class="displaying-num">{} {}</span><span class="pagination-links">"##,
                filtered_page.total,
                if filtered_page.total == 1 {
                    "item"
                } else {
                    "items"
                }
            );
            if paged <= 1 {
                p.push_str(
                    r##"<span class="tablenav-pages-navspan button disabled" aria-hidden="true">&laquo;</span> <span class="tablenav-pages-navspan button disabled" aria-hidden="true">&lsaquo;</span> "##,
                );
            } else {
                let _ = write!(
                    p,
                    r##"<a class="first-page button" href="/wp-admin/admin.php?page=wc-orders&amp;paged=1"><span class="screen-reader-text">First page</span><span aria-hidden="true">&laquo;</span></a> <a class="prev-page button" href="/wp-admin/admin.php?page=wc-orders&amp;paged={}"><span class="screen-reader-text">Previous page</span><span aria-hidden="true">&lsaquo;</span></a> "##,
                    paged - 1
                );
            }
            if which == "top" {
                let _ = write!(
                    p,
                    r##"<span class="paging-input"><label for="current-page-selector" class="screen-reader-text">Current Page</label><input class="current-page" id="current-page-selector" type="text" name="paged" value="{paged}" size="1" aria-describedby="table-paging" /><span class="tablenav-paging-text"> of <span class="total-pages">{total_pages}</span></span></span> "##
                );
            } else {
                let _ = write!(
                    p,
                    r##"<span class="screen-reader-text">Current Page</span><span id="table-paging" class="paging-input"><span class="tablenav-paging-text">{paged} of <span class="total-pages">{total_pages}</span></span></span> "##
                );
            }
            if paged >= total_pages {
                p.push_str(
                    r##"<span class="tablenav-pages-navspan button disabled" aria-hidden="true">&rsaquo;</span> <span class="tablenav-pages-navspan button disabled" aria-hidden="true">&raquo;</span>"##,
                );
            } else {
                let _ = write!(
                    p,
                    r##"<a class="next-page button" href="/wp-admin/admin.php?page=wc-orders&amp;paged={}"><span class="screen-reader-text">Next page</span><span aria-hidden="true">&rsaquo;</span></a> <a class="last-page button" href="/wp-admin/admin.php?page=wc-orders&amp;paged={total_pages}"><span class="screen-reader-text">Last page</span><span aria-hidden="true">&raquo;</span></a>"##,
                    paged + 1
                );
            }
            p.push_str("</span></div>");
            p
        };

        // Top tablenav: bulk actions + `ListTable::extra_tablenav()` filters.
        html.push_str(r##"<div class="tablenav top">"##);
        html.push_str(&bulk_select(
            "action",
            "bulk-action-selector-top",
            "doaction",
        ));
        html.push_str(r##"<div class="alignleft actions"><select name="m" id="filter-by-date">"##);
        let _ = write!(
            html,
            r##"<option{} value="0">All dates</option>"##,
            if month_filter.is_none() {
                r##" selected="selected""##
            } else {
                ""
            }
        );
        for ym in &months {
            if ym.len() == 6 {
                let sel = if month_filter.as_deref() == Some(ym.as_str()) {
                    r##" selected="selected""##
                } else {
                    ""
                };
                let month_name = chrono::NaiveDate::parse_from_str(&format!("{ym}01"), "%Y%m%d")
                    .map(|d| d.format("%B %Y").to_string())
                    .unwrap_or_else(|_| format!("{}-{}", &ym[..4], &ym[4..6]));
                let _ = write!(
                    html,
                    r##"<option{sel} value="{ym}">{}</option>"##,
                    esc(&month_name)
                );
            }
        }
        html.push_str("</select> ");
        html.push_str(r##"<select name="_created_via" id="filter-by-created-via">"##);
        for (val, label) in [
            ("", "All sales channels"),
            ("admin", "Admin"),
            ("checkout,store-api", "Checkout"),
            ("pos-rest-api", "Point of Sale"),
        ] {
            let sel = if created_via_filter.as_deref().unwrap_or("") == val {
                r##" selected="selected""##
            } else {
                ""
            };
            let _ = write!(html, r##"<option value="{val}"{sel}>{label}</option>"##);
        }
        html.push_str("</select> ");
        html.push_str(
            r##"<select class="wc-customer-search" name="_customer_user" data-placeholder="Filter by registered customer" data-allow_clear="true"><option value=""></option>"##,
        );
        if let Some(cid) = customer_filter
            && let Some(c) = customers.iter().find(|c| c.customer_id == cid)
        {
            let _ = write!(
                html,
                r##"<option value="{}" selected="selected">{} (#{} &ndash; {})</option>"##,
                c.customer_id,
                esc(&c.name),
                c.customer_id,
                esc(&c.email)
            );
        }
        html.push_str(
            r##"</select> <input type="submit" name="filter_action" id="order-query-submit" class="button" value="Filter" formmethod="get" formaction="/wp-admin/admin.php" /></div>"##,
        );
        html.push_str(&pagination("top"));
        html.push_str(r##"<br class="clear" /></div>"##);

        // Default `ListTable` columns; Billing, Ship to and Actions are hidden via Screen Options.
        let header_cols = |footer: bool| -> String {
            let (cb_id, idattr) = if footer {
                ("cb-select-all-2", false)
            } else {
                ("cb-select-all-1", true)
            };
            let id = |name: &str| {
                if idattr {
                    format!(r##" id="{name}""##)
                } else {
                    String::new()
                }
            };
            let sortable = |key: &str, label: &str, orderby: &str| {
                format!(
                    r##"<th scope="col"{} class="manage-column column-{key}{primary} sortable desc"><a href="/wp-admin/admin.php?page=wc-orders&amp;orderby={orderby}&amp;order=asc"><span>{label}</span><span class="sorting-indicators"><span class="sorting-indicator asc" aria-hidden="true"></span><span class="sorting-indicator desc" aria-hidden="true"></span></span> <span class="screen-reader-text">Sort ascending.</span></a></th>"##,
                    id(key),
                    primary = if key == "order_number" {
                        " column-primary"
                    } else {
                        ""
                    },
                )
            };
            format!(
                r##"<tr><td{cbid} class="manage-column column-cb check-column"><input id="{cb_id}" type="checkbox" /><label for="{cb_id}"><span class="screen-reader-text">Select All</span></label></td>{order}{date}<th scope="col"{st} class="manage-column column-order_status">Status</th><th scope="col"{bill} class="manage-column column-billing_address hidden">Billing</th><th scope="col"{ship} class="manage-column column-shipping_address hidden">Ship to</th>{total}<th scope="col"{act} class="manage-column column-wc_actions hidden">Actions</th><th scope="col"{orig} class="manage-column column-origin">Origin</th></tr>"##,
                cbid = id("cb"),
                order = sortable("order_number", "Order", "ID"),
                date = sortable("order_date", "Date", "date"),
                st = id("order_status"),
                bill = id("billing_address"),
                ship = id("shipping_address"),
                total = sortable("order_total", "Total", "order_total"),
                act = id("wc_actions"),
                orig = id("origin"),
            )
        };

        html.push_str(
            r##"<table class="wp-list-table widefat fixed striped table-view-list orders wc-orders-list-table wc-orders-list-table-shop_order"><thead>"##,
        );
        html.push_str(&header_cols(false));
        html.push_str(r##"</thead><tbody id="the-list" data-wp-lists="list:order">"##);

        if filtered_page.orders.is_empty() {
            html.push_str(
                r##"<tr class="no-items"><td class="colspanchange" colspan="6">No orders found.</td></tr>"##,
            );
        } else {
            let now = chrono::Utc::now().naive_utc();
            for o in &filtered_page.orders {
                let buyer = {
                    let full = o.billing.full_name();
                    if !full.is_empty() {
                        full
                    } else if !o.billing.company.is_empty() {
                        o.billing.company.clone()
                    } else if !o.customer_email.is_empty() {
                        o.customer_email.clone()
                    } else {
                        "Guest".into()
                    }
                };
                let edit_url = format!(
                    "/wp-admin/admin.php?page=wc-orders&amp;action=edit&amp;id={}",
                    o.id
                );
                let (date_short, date_title, date_iso) = format_list_date(&o.created_at, now);
                let st_label = order_status_label(&o.status);
                let st_tip = order_status_tooltip(&o.status);
                let address_cell = |addr: &Address, via: &str| -> String {
                    let formatted = format_address(addr).replace('\n', ", ");
                    if formatted.is_empty() {
                        "&ndash;".to_owned()
                    } else if !via.is_empty() {
                        format!(
                            r##"{}<span class="description">via {}</span>"##,
                            esc(&formatted),
                            esc(via)
                        )
                    } else {
                        esc(&formatted)
                    }
                };
                let billing_line = address_cell(&o.billing, &o.payment_method_title);
                let shipping_line = address_cell(&o.shipping, &o.shipping_method_title);

                let mark_status_nonce = cx.host_create_nonce("woocommerce-mark-order-status");
                let mut actions_html = String::from("<p>");
                if matches!(o.status.as_str(), "pending" | "on-hold") {
                    let _ = write!(
                        actions_html,
                        r##"<a class="button wc-action-button wc-action-button-processing processing" href="/wp-admin/admin-ajax.php?action=woocommerce_mark_order_status&amp;status=processing&amp;order_id={}&amp;_wpnonce={}" aria-label="Processing">Processing</a>"##,
                        o.id,
                        esc(&mark_status_nonce)
                    );
                }
                if matches!(o.status.as_str(), "pending" | "on-hold" | "processing") {
                    let _ = write!(
                        actions_html,
                        r##"<a class="button wc-action-button wc-action-button-complete complete" href="/wp-admin/admin-ajax.php?action=woocommerce_mark_order_status&amp;status=completed&amp;order_id={}&amp;_wpnonce={}" aria-label="Complete">Complete</a>"##,
                        o.id,
                        esc(&mark_status_nonce)
                    );
                }
                actions_html.push_str("</p>");

                let total_tip = if !o.payment_method_title.is_empty() {
                    format!(r##" data-tip="via {}""##, esc(&o.payment_method_title))
                } else {
                    String::new()
                };
                let st_tip_attr = if st_tip.is_empty() {
                    String::new()
                } else {
                    format!(r##" data-tip="{}""##, esc(st_tip))
                };

                let _ = write!(
                    html,
                    r##"<tr id="order-{id}" class="order-{id} type-shop_order status-{st}"><td class="check-column"><input id="cb-select-{id}" type="checkbox" name="id[]" value="{id}" /><div class="locked-indicator"><span class="locked-indicator-icon" aria-hidden="true"></span><span class="screen-reader-text">Order {id} is locked.</span></div></td><th class="order_number column-order_number has-row-actions column-primary" data-colname="Order" scope="row"><a href="#" class="order-preview" data-order-id="{id}" title="Preview">Preview</a><a href="{edit_url}" class="order-view"><strong>#{num} {buyer}</strong></a><div class="order_date small-screen-only"><time datetime="{date_iso}" title="{date_title}">{date_short}</time></div><div class="order_status small-screen-only"><mark class="order-status status-{st} tips"{st_tip_attr}><span>{st_label}</span></mark></div><button type="button" class="toggle-row"><span class="screen-reader-text">Show more details</span></button></th><td class="order_date column-order_date" data-colname="Date"><time datetime="{date_iso}" title="{date_title}">{date_short}</time></td><td class="order_status column-order_status" data-colname="Status"><mark class="order-status status-{st} tips"{st_tip_attr}><span>{st_label}</span></mark></td><td class="billing_address column-billing_address hidden" data-colname="Billing">{billing_line}</td><td class="shipping_address column-shipping_address hidden" data-colname="Ship to">{shipping_line}</td><td class="order_total column-order_total" data-colname="Total"><span class="tips"{total_tip}>{total_html}</span></td><td class="wc_actions column-wc_actions hidden" data-colname="Actions">{actions_html}</td><td class="origin column-origin" data-colname="Origin">{origin}</td></tr>"##,
                    id = o.id,
                    st = esc(&o.status),
                    num = esc(&o.order_number),
                    buyer = esc(&buyer),
                    date_iso = esc(&date_iso),
                    date_title = esc(&date_title),
                    date_short = esc(&date_short),
                    st_label = esc(st_label),
                    total_html = wc_price_html(o.total_cents, settings),
                    origin = esc(format_order_origin(&o.created_via)),
                );
            }
        }
        html.push_str("</tbody><tfoot>");
        html.push_str(&header_cols(true));
        html.push_str("</tfoot></table>");

        // Bottom tablenav
        html.push_str(r##"<div class="tablenav bottom">"##);
        html.push_str(&bulk_select(
            "action2",
            "bulk-action-selector-bottom",
            "doaction2",
        ));
        html.push_str(r##"<div class="alignleft actions"></div>"##);
        html.push_str(&pagination("bottom"));
        html.push_str(r##"<br class="clear" /></div></form>"##);
    }

    // Backbone Order Preview modal template (exact WooCommerce 11.3.1 ListTable.php)
    html.push_str(ORDER_PREVIEW_MODAL_TEMPLATE);
    html.push_str("</div>");

    footer_html.push_str(ORDERS_LIST_FALLBACK_JS);

    AdminPageResponse::Page {
        body_classes: orders_body_classes(),
        head_html,
        content: html,
        footer_html,
    }
}

fn handle_order_edit_screen<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    settings: &CommerceSettings,
    is_new_req: bool,
    order_id_param: i64,
) -> AdminPageResponse {
    let mut notice: Option<(bool, String)> = None;
    if req.get_str("saved").as_deref() == Some("1") {
        notice = Some((true, "Order updated.".into()));
    } else if req.get_str("created").as_deref() == Some("1") {
        notice = Some((true, "Order created.".into()));
    }

    let order_id = if order_id_param > 0 {
        order_id_param
    } else {
        req.post_str("post_ID")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
    };

    // Handle POST actions on Add/Edit Order
    if req.is_post() {
        let op = req.post_str("op").unwrap_or_default();

        // Fallback sub-operations (work cleanly alongside AJAX handlers)
        if order_id > 0 && !op.is_empty() {
            match op.as_str() {
                "add_item" => {
                    let pid = req
                        .post_str("add_product_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    let qty = req
                        .post_str("add_quantity")
                        .and_then(|s| s.parse::<i32>().ok())
                        .unwrap_or(1)
                        .max(1);
                    if pid > 0 {
                        match add_order_line_item(cx, order_id, pid, 0, qty, None) {
                            Ok(_) => {
                                return AdminPageResponse::Redirect(format!(
                                    "/wp-admin/admin.php?page=wc-orders&action=edit&id={order_id}&saved=1"
                                ));
                            }
                            Err(e) => notice = Some((false, e)),
                        }
                    }
                }
                "remove_item" => {
                    let item_id = req
                        .post_str("item_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    if item_id > 0 {
                        match remove_order_line_item(cx, order_id, item_id) {
                            Ok(_) => {
                                return AdminPageResponse::Redirect(format!(
                                    "/wp-admin/admin.php?page=wc-orders&action=edit&id={order_id}&saved=1"
                                ));
                            }
                            Err(e) => notice = Some((false, e)),
                        }
                    }
                }
                "apply_coupon" => {
                    let code = req.post_str("coupon_code").unwrap_or_default();
                    if let Ok(Some(coupon)) = get_coupon_by_code(cx, &code)
                        && let Ok(Some(o)) = get_order(cx, order_id)
                    {
                        let disc = match coupon.discount_type {
                            crate::coupons::DiscountType::Percent => {
                                crate::money::apply_bps(o.subtotal_cents, coupon.amount)
                            }
                            crate::coupons::DiscountType::FixedCart => {
                                coupon.amount.min(o.subtotal_cents)
                            }
                            crate::coupons::DiscountType::FixedProduct => {
                                let total_qty: i64 =
                                    o.items.iter().map(|i| i64::from(i.quantity)).sum();
                                (coupon.amount * total_qty.max(1)).min(o.subtotal_cents)
                            }
                        };
                        let new_disc = (o.discount_total_cents + disc).min(o.subtotal_cents);
                        let _ = update_order_details(
                            cx,
                            order_id,
                            o.billing.clone(),
                            o.shipping.clone(),
                            &o.payment_method,
                            o.shipping_total_cents,
                            new_disc,
                            o.tax_total_cents,
                            &o.customer_note,
                        );
                        let mut coupons = o.coupons;
                        if !coupons.contains(&coupon.code) {
                            coupons.push(coupon.code.clone());
                            let p = cx.host_table_prefix();
                            let cj =
                                serde_json::to_string(&coupons).unwrap_or_else(|_| "[]".into());
                            let _ = cx.host_db_execute(&format!(
                                "UPDATE {p}wc_orders SET coupons_json = {} WHERE id = {order_id}",
                                sql_str(cx, &cj)
                            ));
                        }
                        let _ = add_order_note(
                            cx,
                            order_id,
                            "admin",
                            &format!("Coupon {} applied.", coupon.code),
                            false,
                        );
                        return AdminPageResponse::Redirect(format!(
                            "/wp-admin/admin.php?page=wc-orders&action=edit&id={order_id}&saved=1"
                        ));
                    } else {
                        notice = Some((false, format!("Coupon \"{code}\" does not exist.")));
                    }
                }
                "refund" => {
                    let amt = req
                        .post_str("refund_amount")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0);
                    let reason = req.post_str("refund_reason").unwrap_or_default();
                    let restock = req.post_str("restock_refunded_items").is_some();
                    match create_refund(cx, order_id, amt, &reason, restock) {
                        Ok(_) => {
                            return AdminPageResponse::Redirect(format!(
                                "/wp-admin/admin.php?page=wc-orders&action=edit&id={order_id}&saved=1"
                            ));
                        }
                        Err(e) => notice = Some((false, e)),
                    }
                }
                "add_note" => {
                    let note_text = req.post_str("order_note").unwrap_or_default();
                    let is_customer =
                        req.post_str("order_note_type").as_deref() == Some("customer");
                    if !note_text.trim().is_empty()
                        && add_order_note(cx, order_id, "admin", note_text.trim(), is_customer)
                            .is_ok()
                    {
                        if is_customer && let Ok(Some(o)) = get_order(cx, order_id) {
                            let _ = send_customer_note_email(cx, &o, note_text.trim(), settings);
                        }
                        return AdminPageResponse::Redirect(format!(
                            "/wp-admin/admin.php?page=wc-orders&action=edit&id={order_id}&saved=1"
                        ));
                    }
                }
                "delete_note" => {
                    let note_id = req
                        .post_str("note_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    if note_id > 0 {
                        let p = cx.host_table_prefix();
                        let _ = cx.host_db_execute(&format!(
                            "DELETE FROM {p}wc_order_notes WHERE id = {note_id} AND order_id = {order_id}"
                        ));
                        return AdminPageResponse::Redirect(format!(
                            "/wp-admin/admin.php?page=wc-orders&action=edit&id={order_id}&saved=1"
                        ));
                    }
                }
                "delete_meta" => {
                    let meta_id = req
                        .post_str("meta_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    let mut fields = load_order_custom_fields(cx, order_id);
                    fields.retain(|f| f.id != meta_id);
                    save_order_custom_fields(cx, order_id, &fields);
                    return AdminPageResponse::Redirect(format!(
                        "/wp-admin/admin.php?page=wc-orders&action=edit&id={order_id}&saved=1"
                    ));
                }
                _ => {}
            }
        }

        // Handle "Add Custom Field" submit button inside main form
        if req.post_str("addmeta").is_some() && order_id > 0 {
            let key_new = req.post_str("metakeyinput").unwrap_or_default();
            let key_sel = req.post_str("metakeyselect").unwrap_or_default();
            let key = if !key_new.trim().is_empty() {
                key_new.trim().to_owned()
            } else if !key_sel.trim().is_empty() && key_sel != "#NONE#" {
                key_sel.trim().to_owned()
            } else {
                String::new()
            };
            let val = req.post_str("metavalue").unwrap_or_default();
            if !key.is_empty() {
                let mut fields = load_order_custom_fields(cx, order_id);
                let next_id = fields.iter().map(|f| f.id).max().unwrap_or(0) + 1;
                fields.push(OrderCustomField {
                    id: next_id,
                    key,
                    value: val,
                });
                save_order_custom_fields(cx, order_id, &fields);
                return AdminPageResponse::Redirect(format!(
                    "/wp-admin/admin.php?page=wc-orders&action=edit&id={order_id}&saved=1"
                ));
            }
        }

        // Main Create / Update order submission
        if op.is_empty() && req.post_str("addmeta").is_none() {
            let status = normalize_status_input(&req.post_str("order_status").unwrap_or_default());
            let payment_method = req.post_str("_payment_method").unwrap_or_default();
            let customer_note = req.post_str("customer_note").unwrap_or_default();
            let wc_order_action = req.post_str("wc_order_action").unwrap_or_default();
            let note_text = req.post_str("order_note").unwrap_or_default();
            let note_is_customer = req.post_str("order_note_type").as_deref() == Some("customer");

            if order_id == 0 || is_new_req {
                let billing = parse_address_from_post(req, "_billing_", &Address::default());
                let shipping = parse_address_from_post(req, "_shipping_", &billing);
                let mut items = Vec::new();
                if let Some(pid) = req
                    .post_str("add_product_id")
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|&id| id > 0)
                {
                    let qty = req
                        .post_str("add_quantity")
                        .and_then(|s| s.parse::<i32>().ok())
                        .unwrap_or(1)
                        .max(1);
                    items.push((pid, 0, qty));
                }
                match create_order_direct(
                    cx,
                    billing,
                    shipping,
                    &payment_method,
                    &status,
                    items,
                    &customer_note,
                ) {
                    Ok(created) => {
                        if !note_text.trim().is_empty() {
                            let _ = add_order_note(
                                cx,
                                created.id,
                                "admin",
                                note_text.trim(),
                                note_is_customer,
                            );
                        }
                        run_wc_order_action(cx, &created, &wc_order_action, settings);
                        return AdminPageResponse::Redirect(format!(
                            "/wp-admin/admin.php?page=wc-orders&action=edit&id={}&created=1",
                            created.id
                        ));
                    }
                    Err(e) => notice = Some((false, e)),
                }
            } else if let Ok(Some(existing)) = get_order(cx, order_id) {
                let billing = parse_address_from_post(req, "_billing_", &existing.billing);
                let shipping = parse_address_from_post(req, "_shipping_", &existing.shipping);
                let shipping_cents = req
                    .post_str("shipping_total")
                    .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                    .unwrap_or(existing.shipping_total_cents);
                let discount_cents = req
                    .post_str("discount_total")
                    .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                    .unwrap_or(existing.discount_total_cents);
                let tax_cents = req
                    .post_str("tax_total")
                    .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                    .unwrap_or(existing.tax_total_cents);

                let pm = if payment_method.is_empty() {
                    existing.payment_method.clone()
                } else {
                    payment_method
                };

                let res = update_order_details(
                    cx,
                    order_id,
                    billing,
                    shipping,
                    &pm,
                    shipping_cents,
                    discount_cents,
                    tax_cents,
                    &customer_note,
                );
                if let Err(e) = res {
                    notice = Some((false, e));
                } else {
                    if status != existing.status {
                        let _ = update_order_status(cx, order_id, &status, None, "admin");
                    }
                    if !note_text.trim().is_empty() {
                        let _ = add_order_note(
                            cx,
                            order_id,
                            "admin",
                            note_text.trim(),
                            note_is_customer,
                        );
                        if note_is_customer && let Ok(Some(refreshed)) = get_order(cx, order_id) {
                            let _ = send_customer_note_email(
                                cx,
                                &refreshed,
                                note_text.trim(),
                                settings,
                            );
                        }
                    }
                    if let Ok(Some(refreshed)) = get_order(cx, order_id) {
                        run_wc_order_action(cx, &refreshed, &wc_order_action, settings);
                    }
                    return AdminPageResponse::Redirect(format!(
                        "/wp-admin/admin.php?page=wc-orders&action=edit&id={order_id}&saved=1"
                    ));
                }
            }
        }
    }

    let order_opt = if order_id > 0 {
        get_order(cx, order_id).ok().flatten()
    } else {
        None
    };
    let is_new = order_opt.is_none();
    let order = order_opt.unwrap_or_else(|| Order {
        id: 0,
        order_number: "New".into(),
        status: "pending".into(),
        currency: settings.currency.clone(),
        created_via: "admin".into(),
        created_at: chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        ..Default::default()
    });

    let notes: Vec<OrderNote> = if order.id > 0 {
        list_order_notes(cx, order.id).unwrap_or_default()
    } else {
        Vec::new()
    };
    let refunds: Vec<OrderRefund> = if order.id > 0 {
        list_order_refunds(cx, order.id).unwrap_or_default()
    } else {
        Vec::new()
    };
    let downloads = if order.id > 0 {
        list_downloads_for_order(cx, order.id).unwrap_or_default()
    } else {
        Vec::new()
    };
    let custom_fields = load_order_custom_fields(cx, order.id);
    let products_page = list_products(
        cx,
        &ProductFilter {
            page: 1,
            per_page: 200,
            ..Default::default()
        },
    )
    .ok();
    let all_products = products_page.map(|p| p.products).unwrap_or_default();
    let customers = list_customers(cx).unwrap_or_default();
    let gateways = list_gateways(settings);
    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let page_title = if is_new {
        "Add new order"
    } else {
        "Edit order"
    };
    // `WC_Order::is_editable()`.
    let editable = is_new
        || matches!(
            order.status.as_str(),
            "pending" | "on-hold" | "auto-draft" | "checkout-draft"
        );

    let (head_html, mut footer_html) =
        classic_admin_head_and_footer(cx, settings, ClassicScreenKind::OrderEdit);
    if order.id > 0 {
        footer_html = footer_html
            .replacen(
                "\"post_id\":\"0\"",
                &format!("\"post_id\":\"{}\"", order.id),
                1,
            )
            .replacen("\"post_id\":0", &format!("\"post_id\":{}", order.id), 1);
    }

    let form_action = if is_new {
        "/wp-admin/admin.php?page=wc-orders&amp;action=new".to_owned()
    } else {
        format!(
            "/wp-admin/admin.php?page=wc-orders&amp;action=edit&amp;id={}",
            order.id
        )
    };

    let mut html = String::with_capacity(32768);
    html.push_str(&wc_11_chrome_bar(page_title));
    html.push_str(r##"<div class="wrap">"##);
    let _ = write!(html, r##"<h1 class="wp-heading-inline">{page_title}</h1>"##);
    if !is_new {
        html.push_str(
            r##" <a href="/wp-admin/admin.php?page=wc-orders&amp;action=new" class="page-title-action">Add order</a>"##,
        );
    }
    html.push_str(r##"<hr class="wp-header-end">"##);
    html.push_str(&notice_banner(notice.as_ref()));

    let _ = write!(
        html,
        r##"<form name="order" action="{form_action}" method="post" id="order">
<input type="hidden" id="_wpnonce" name="_wpnonce" value="{nonce}" />
<input type="hidden" name="wprs_commerce_nonce" value="{nonce}" />
<input type="hidden" id="woocommerce_meta_nonce" name="woocommerce_meta_nonce" value="{nonce}" />
<input type="hidden" id="hiddenaction" name="action" value="edit_order" />
<input type="hidden" id="original_order_status" name="original_order_status" value="wc-{orig_st}" />
<input type="hidden" id="original_post_status" name="original_post_status" value="wc-{orig_st}" />
<input type="hidden" id="post_ID" name="post_ID" value="{oid}" />
<div id="poststuff">
<div id="post-body" class="metabox-holder columns-2">"##,
        nonce = esc(&nonce),
        orig_st = esc(&order.status),
        oid = order.id,
    );

    // =========================================================================
    // RIGHT SIDEBAR (#postbox-container-1, fixed 280px by WordPress core CSS)
    // =========================================================================
    html.push_str(
        r##"<div id="postbox-container-1" class="postbox-container"><div id="side-sortables" class="meta-box-sortables">"##,
    );

    // 1. Order actions metabox
    let save_label = if is_new { "Create" } else { "Update" };
    let trash_link = if is_new {
        String::new()
    } else {
        let trash_nonce = cx.host_create_nonce(&format!("trash-order_{}", order.id));
        format!(
            r##"<a class="submitdelete deletion" href="/wp-admin/admin.php?page=wc-orders&amp;action=trash&amp;id={}&amp;_wpnonce={}">Move to trash</a>"##,
            order.id,
            esc(&trash_nonce),
        )
    };
    let order_actions_inside = format!(
        r##"<ul class="order_actions submitbox">
<li class="wide" id="actions">
<select name="wc_order_action">
<option value="">Choose an action...</option>
<option value="send_order_details">Send order details to customer</option>
<option value="send_order_details_admin">Resend new order notification</option>
<option value="regenerate_download_permissions">Regenerate download permissions</option>
</select>
<button type="submit" class="button wc-reload"><span>Apply</span></button>
</li>
<li class="wide">
<div id="delete-action">{trash_link}</div>
<button type="submit" class="button save_order button-primary" name="save" value="{save_label}">{save_label}</button>
</li>
</ul>"##
    );
    html.push_str(&render_postbox(
        "woocommerce-order-actions",
        "Order actions",
        "Order actions",
        "",
        &order_actions_inside,
    ));

    // 2. Order attribution metabox (`OrderAttributionController::display_order_source_meta_box()`)
    let attribution_inside = format!(
        r##"<div class="order-attribution-metabox">
<h4>Origin</h4>
<div class="woocommerce-order-attribution-origin-container">
<span class="order-attribution-origin">{origin}</span>
</div>
<div class="woocommerce-order-attribution-details-container closed">
</div>
<div id="order-attribution-install-banner-slotfill"><div style="display: none;"></div></div>
</div>"##,
        origin = esc(if is_new {
            "Unknown"
        } else {
            format_order_origin(&order.created_via)
        }),
    );
    html.push_str(&render_postbox(
        "woocommerce-order-source-data",
        "Order attribution",
        "Order attribution",
        "",
        &attribution_inside,
    ));

    // 3. Customer history metabox (`CustomerHistory::output()`), existing orders only.
    if !is_new {
        let summary = customers.iter().find(|c| {
            (order.customer_id > 0 && c.customer_id == order.customer_id)
                || (order.customer_id == 0
                    && !order.customer_email.is_empty()
                    && c.email.eq_ignore_ascii_case(&order.customer_email))
        });
        let (total_orders, total_spent) =
            summary.map_or((0, 0), |c| (c.orders_count, c.total_spent_cents));
        let aov = if total_orders > 0 {
            total_spent / total_orders
        } else {
            0
        };
        let history_inside = format!(
            r##"<div class="customer-history order-attribution-metabox">
<h4>Total orders<span class="woocommerce-help-tip" tabindex="0" aria-label="Total number of orders for this customer, excluding pending payment, cancelled, and failed orders, including the current one." data-tip="Total number of orders for this customer, excluding pending payment, cancelled, and failed orders, including the current one."></span></h4>
<span class="order-attribution-total-orders">{total_orders}</span>
<h4>Total revenue<span class="woocommerce-help-tip" tabindex="0" aria-label="This is the Customer Lifetime Value, or the total amount you have earned from this customer's orders." data-tip="This is the Customer Lifetime Value, or the total amount you have earned from this customer's orders."></span></h4>
<span class="order-attribution-total-spend">{spent}</span>
<h4>Average order value</h4>
<span class="order-attribution-average-order-value">{aov}</span>
</div>"##,
            spent = wc_price_html(total_spent, settings),
            aov = wc_price_html(aov, settings),
        );
        html.push_str(&render_postbox(
            "woocommerce-customer-history",
            "Customer history",
            "Customer history",
            "",
            &history_inside,
        ));
    }

    // 3. Order notes metabox — WooCommerce 11.3.1 EXACT ORDER:
    //    Add note form AT THE TOP, ul.order_notes cards BELOW!
    let mut notes_list_html = String::from(r##"<ul class="order_notes">"##);
    if notes.is_empty() {
        notes_list_html.push_str(r##"<li class="no-items">There are no notes yet.</li>"##);
    } else {
        for n in &notes {
            let mut cls = vec!["note"];
            if n.is_customer_note {
                cls.push("customer-note");
            }
            // Automated notes (status changes, emails, payment) carry no user author.
            let is_system = matches!(n.author.as_str(), "" | "System" | "system" | "Admin");
            if is_system {
                cls.push("system-note");
            }
            let full_date = format_note_date(&n.created_at);
            let header_html = if n.is_customer_note {
                r##"<div class="note_header">Sent to customer</div>"##
            } else {
                ""
            };
            let by_author = if is_system {
                String::new()
            } else {
                format!(" by {}", esc(&n.author))
            };
            let _ = write!(
                notes_list_html,
                r##"<li rel="{nid}" class="{cls}">
<div class="note_content">{header_html}<div class="note_body"><p>{body}</p></div></div>
<p class="meta"><abbr class="exact-date" title="{raw_date}">{full_date}</abbr>{by_author} <a href="#" class="delete_note" role="button" aria-label="Delete {kind} note from {short_date}" data-note-id="{nid}">Delete</a></p>
</li>"##,
                nid = n.id,
                cls = cls.join(" "),
                body = esc(&n.note),
                raw_date = esc(&n.created_at),
                full_date = esc(&full_date),
                kind = if is_system { "system" } else { "private" },
                short_date = esc(full_date.split(" at ").next().unwrap_or("")),
            );
        }
    }
    notes_list_html.push_str("</ul>");

    let order_notes_inside = format!(
        r##"<div class="add_note">
<p>
<label for="add_order_note">Add note</label>
<textarea name="order_note" id="add_order_note" class="input-text" cols="20" rows="5"></textarea>
</p>
<div class="order_note_visibility">
<label for="order_note_type">Visibility</label>
<select name="order_note_type" id="order_note_type">
<option value="" data-button-label="Add private note">Private note</option>
<option value="customer" data-button-label="Send note to customer &rarr;">Public note to customer</option>
</select>
<p class="add_note_email_settings" hidden>
Preview or edit <a href="/wp-admin/admin.php?page=wc-settings&amp;tab=email&amp;section=wc_email_customer_note" target="_blank" rel="noopener noreferrer">email template <span aria-hidden="true">&#8599;</span></a>
</p>
</div>
<p class="add_note_actions">
<button type="button" class="add_note button">Add private note</button>
</p>
</div>
{notes_list_html}"##
    );
    html.push_str(&render_postbox(
        "woocommerce-order-notes",
        "Order notes",
        "Order notes",
        "",
        &order_notes_inside,
    ));

    html.push_str("</div></div>"); // end #side-sortables, #postbox-container-1

    // =========================================================================
    // LEFT COLUMN (#postbox-container-2, fluid width)
    // =========================================================================
    html.push_str(
        r##"<div id="postbox-container-2" class="postbox-container"><div id="normal-sortables" class="meta-box-sortables">"##,
    );

    // 1. #woocommerce-order-data (header hidden via WC admin.css)
    let (date_ymd, date_h, date_m, date_s) = split_order_datetime(&order.created_at);
    let heading_text = if is_new {
        "Order #New".to_owned()
    } else {
        format!("Order #{}", order.order_number)
    };
    let payment_meta = if is_new {
        String::new()
    } else if !order.payment_method_title.is_empty() {
        let mut s = format!("Payment via {}", esc(&order.payment_method_title));
        if !order.transaction_id.is_empty() {
            let _ = write!(s, " ({})", esc(&order.transaction_id));
        }
        if !order.date_paid.is_empty() {
            let (_, paid_fmt, _) = format_wc_date_display(&order.date_paid);
            let _ = write!(s, ". Paid on {}", esc(&paid_fmt));
        }
        s
    } else {
        String::new()
    };

    let mut status_options = String::new();
    for &st in VALID_ORDER_STATUSES.iter().chain(["checkout-draft"].iter()) {
        let sel = if order.status == st {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(
            status_options,
            r##"<option value="wc-{st}"{sel}>{}</option>"##,
            if st == "checkout-draft" {
                "Draft"
            } else {
                order_status_label(st)
            }
        );
    }

    // `wc-customer-search` is AJAX-backed: only the current customer is pre-rendered.
    let mut customer_options = String::from(r##"<option value="">Guest</option>"##);
    let mut customer_links = String::new();
    if order.customer_id > 0 {
        let cust = customers
            .iter()
            .find(|c| c.customer_id == order.customer_id);
        let _ = write!(
            customer_options,
            r##"<option value="{id}" selected="selected">{name} (#{id} &ndash; {email})</option>"##,
            id = order.customer_id,
            name = esc(cust.map_or("", |c| c.name.as_str())),
            email = esc(cust.map_or(order.customer_email.as_str(), |c| c.email.as_str())),
        );
        let _ = write!(
            customer_links,
            r##"<a href="/wp-admin/admin.php?page=wc-orders&amp;_customer_user={id}"> View other orders &rarr;</a><a href="/wp-admin/user-edit.php?user_id={id}"> Profile &rarr;</a>"##,
            id = order.customer_id
        );
    }

    let billing_formatted = format_admin_address(&order.billing, &settings.store_country);
    let billing_view = if billing_formatted.is_empty() {
        r##"<p class="none_set">No billing address set.</p>"##.to_owned()
    } else {
        format!("<p>{}</p>", esc(&billing_formatted).replace('\n', "<br />"))
    };
    let billing_email_view = if order.billing.email.is_empty() {
        r##"<p><strong>Email address:</strong> <span class="none_set">No email address set.</span></p>"##.to_owned()
    } else {
        format!(
            r##"<p><strong>Email address:</strong> <a href="mailto:{e}">{e}</a></p>"##,
            e = esc(&order.billing.email)
        )
    };
    let billing_phone_view = if order.billing.phone.is_empty() {
        String::new()
    } else {
        format!(
            r##"<p><strong>Phone:</strong> <a href="tel:{p}">{p}</a></p>"##,
            p = esc(&order.billing.phone)
        )
    };

    let shipping_formatted = format_admin_address(&order.shipping, &settings.store_country);
    let shipping_view = if shipping_formatted.is_empty() {
        r##"<p class="none_set">No shipping address set.</p>"##.to_owned()
    } else {
        format!(
            "<p>{}</p>",
            esc(&shipping_formatted).replace('\n', "<br />")
        )
    };
    let customer_note_view = if order.customer_note.is_empty() {
        String::new()
    } else {
        format!(
            r##"<p class="order_note"><strong>Customer provided note:</strong> {}</p>"##,
            esc(&order.customer_note)
        )
    };

    let mut payment_options = String::from(r##"<option value="">All methods available</option>"##);
    for g in &gateways {
        let sel = if order.payment_method == g.id {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(
            payment_options,
            r##"<option value="{}"{sel}>{}</option>"##,
            esc(&g.id),
            esc(&g.title)
        );
    }
    payment_options.push_str(r##"<option value="other">Other</option>"##);

    let billing_countries = render_country_options(&order.billing.country);
    let shipping_countries = render_country_options(&order.shipping.country);

    let order_data_inside = format!(
        r##"<div class="panel-wrap woocommerce">
<input name="post_title" type="hidden" value="Order" />
<div id="order_data" class="panel woocommerce-order-data">
<div class="order_data_header">
<div class="order_data_header_column">
<h2 class="woocommerce-order-data__heading">{heading_text}</h2>
<p class="woocommerce-order-data__meta order_number">{payment_meta}</p>
</div>
</div>
<div class="order_data_column_container">
<div class="order_data_column order_data_column_general">
<h3>General</h3>
<p class="form-field form-field-wide">
<label for="order_date">Date created</label>
<input type="text" class="date-picker" id="order_date" name="order_date" maxlength="10" value="{date_ymd}" pattern="[0-9]{{4}}-(0[1-9]|1[012])-(0[1-9]|1[0-9]|2[0-9]|3[01])" />&lrm;
<input type="number" class="hour" placeholder="h" name="order_date_hour" min="0" max="23" step="1" value="{date_h}" />:
<input type="number" class="minute" placeholder="m" name="order_date_minute" min="0" max="59" step="1" value="{date_m}" />
<input type="hidden" name="order_date_second" value="{date_s}" />
</p>
<p class="form-field form-field-wide wc-order-status">
<label for="order_status">Status</label>
<select id="order_status" name="order_status" class="wc-enhanced-select">{status_options}</select>
</p>
<p class="form-field form-field-wide wc-customer-user">
<label for="customer_user">Customer{customer_links}</label>
<select class="wc-customer-search" id="customer_user" name="customer_user" data-placeholder="Guest" data-allow_clear="true">{customer_options}</select>
</p>
</div>

<div class="order_data_column order_data_column_billing">
<h3>Billing <a href="#" class="edit_address">Edit</a>
<span><a href="#" class="load_customer_billing" style="display:none;">Load billing address</a></span>
</h3>
<div class="address">{billing_view}{billing_email_view}{billing_phone_view}</div>
<div class="edit_address">
<p class="form-field _billing_first_name_field"><label for="_billing_first_name">First name</label><input type="text" class="short" name="_billing_first_name" id="_billing_first_name" value="{bfn}" /></p>
<p class="form-field _billing_last_name_field"><label for="_billing_last_name">Last name</label><input type="text" class="short" name="_billing_last_name" id="_billing_last_name" value="{bln}" /></p>
<p class="form-field _billing_company_field"><label for="_billing_company">Company</label><input type="text" class="short" name="_billing_company" id="_billing_company" value="{bco}" /></p>
<p class="form-field _billing_address_1_field"><label for="_billing_address_1">Address line 1</label><input type="text" class="short" name="_billing_address_1" id="_billing_address_1" value="{ba1}" /></p>
<p class="form-field _billing_address_2_field"><label for="_billing_address_2">Address line 2</label><input type="text" class="short" name="_billing_address_2" id="_billing_address_2" value="{ba2}" /></p>
<p class="form-field _billing_city_field"><label for="_billing_city">City</label><input type="text" class="short" name="_billing_city" id="_billing_city" value="{bci}" /></p>
<p class="form-field _billing_postcode_field"><label for="_billing_postcode">Postcode / ZIP</label><input type="text" class="short" name="_billing_postcode" id="_billing_postcode" value="{bpc}" /></p>
<p class="form-field _billing_country_field"><label for="_billing_country">Country / Region</label><select id="_billing_country" name="_billing_country" class="js_field-country select short">{billing_countries}</select></p>
<p class="form-field _billing_state_field"><label for="_billing_state">State / County</label><input type="text" class="js_field-state select short" name="_billing_state" id="_billing_state" value="{bst}" /></p>
<p class="form-field _billing_email_field"><label for="_billing_email">Email address</label><input type="text" class="short" name="_billing_email" id="_billing_email" value="{bem}" /></p>
<p class="form-field _billing_phone_field"><label for="_billing_phone">Phone</label><input type="text" class="short" name="_billing_phone" id="_billing_phone" value="{bph}" /></p>
<p class="form-field form-field-wide"><label>Payment method:</label><select name="_payment_method" id="_payment_method" class="first">{payment_options}</select></p>
<p class="form-field _transaction_id_field"><label for="_transaction_id">Transaction ID</label><input type="text" class="short" name="_transaction_id" id="_transaction_id" value="{txid}" /></p>
</div>
</div>

<div class="order_data_column order_data_column_shipping">
<h3>Shipping <a href="#" class="edit_address">Edit</a>
<span><a href="#" class="load_customer_shipping" style="display:none;">Load shipping address</a> <a href="#" class="billing-same-as-shipping" style="display:none;">Copy billing address</a></span>
</h3>
<div class="address">{shipping_view}{customer_note_view}</div>
<div class="edit_address">
<p class="form-field _shipping_first_name_field"><label for="_shipping_first_name">First name</label><input type="text" class="short" name="_shipping_first_name" id="_shipping_first_name" value="{sfn}" /></p>
<p class="form-field _shipping_last_name_field"><label for="_shipping_last_name">Last name</label><input type="text" class="short" name="_shipping_last_name" id="_shipping_last_name" value="{sln}" /></p>
<p class="form-field _shipping_company_field"><label for="_shipping_company">Company</label><input type="text" class="short" name="_shipping_company" id="_shipping_company" value="{sco}" /></p>
<p class="form-field _shipping_address_1_field"><label for="_shipping_address_1">Address line 1</label><input type="text" class="short" name="_shipping_address_1" id="_shipping_address_1" value="{sa1}" /></p>
<p class="form-field _shipping_address_2_field"><label for="_shipping_address_2">Address line 2</label><input type="text" class="short" name="_shipping_address_2" id="_shipping_address_2" value="{sa2}" /></p>
<p class="form-field _shipping_city_field"><label for="_shipping_city">City</label><input type="text" class="short" name="_shipping_city" id="_shipping_city" value="{sci}" /></p>
<p class="form-field _shipping_postcode_field"><label for="_shipping_postcode">Postcode / ZIP</label><input type="text" class="short" name="_shipping_postcode" id="_shipping_postcode" value="{spc}" /></p>
<p class="form-field _shipping_country_field"><label for="_shipping_country">Country / Region</label><select id="_shipping_country" name="_shipping_country" class="js_field-country select short">{shipping_countries}</select></p>
<p class="form-field _shipping_state_field"><label for="_shipping_state">State / County</label><input type="text" class="js_field-state select short" name="_shipping_state" id="_shipping_state" value="{sst}" /></p>
<p class="form-field _shipping_phone_field"><label for="_shipping_phone">Phone</label><input type="text" class="short" name="_shipping_phone" id="_shipping_phone" value="{sph}" /></p>
<p class="form-field form-field-wide"><label for="excerpt">Customer provided note:</label><textarea rows="1" cols="40" name="customer_note" id="excerpt" placeholder="Customer notes about the order">{cnote}</textarea></p>
</div>
</div>
</div>
<div class="clear"></div>
</div>
</div>"##,
        heading_text = esc(&heading_text),
        bfn = esc(&order.billing.first_name),
        bln = esc(&order.billing.last_name),
        bco = esc(&order.billing.company),
        ba1 = esc(&order.billing.address_1),
        ba2 = esc(&order.billing.address_2),
        bci = esc(&order.billing.city),
        bpc = esc(&order.billing.postcode),
        bst = esc(&order.billing.state),
        bem = esc(&order.billing.email),
        bph = esc(&order.billing.phone),
        txid = esc(&order.transaction_id),
        sfn = esc(&order.shipping.first_name),
        sln = esc(&order.shipping.last_name),
        sco = esc(&order.shipping.company),
        sa1 = esc(&order.shipping.address_1),
        sa2 = esc(&order.shipping.address_2),
        sci = esc(&order.shipping.city),
        spc = esc(&order.shipping.postcode),
        sst = esc(&order.shipping.state),
        sph = esc(&order.shipping.phone),
        cnote = esc(&order.customer_note),
    );
    html.push_str(&render_postbox(
        "woocommerce-order-data",
        "Order data",
        "Order data",
        "",
        &order_data_inside,
    ));

    // 2. #woocommerce-order-items (NO extra header bar above table!)
    let mut line_items_rows = String::new();
    for item in &order.items {
        let sku_html = if item.sku.is_empty() {
            String::new()
        } else {
            format!(
                r##"<div class="wc-order-item-sku"><strong>SKU:</strong> {}</div>"##,
                esc(&item.sku)
            )
        };
        let var_html = if item.variation_id > 0 {
            format!(
                r##"<div class="wc-order-item-variation"><strong>Variation ID:</strong> {}</div>"##,
                item.variation_id
            )
        } else {
            String::new()
        };
        let name_link = if item.product_id > 0 {
            format!(
                r##"<a href="/wp-admin/admin.php?page=wc-products&amp;action=edit&amp;id={}" class="wc-order-item-name">{}</a>"##,
                item.product_id,
                esc(&item.name)
            )
        } else {
            format!(
                r##"<div class="wc-order-item-name">{}</div>"##,
                esc(&item.name)
            )
        };
        let tax_cell = if settings.taxes_enabled {
            format!(
                r##"<td class="line_tax" width="1%"><div class="view">{}</div></td>"##,
                wc_price_html(item.tax_cents, settings)
            )
        } else {
            String::new()
        };
        let _ = write!(
            line_items_rows,
            r##"<tr class="item" data-order_item_id="{iid}">
<td class="thumb"><div class="wc-order-item-thumbnail">{thumb}</div></td>
<td class="name" data-sort-value="{name_esc}">{name_link}{sku_html}{var_html}
<input type="hidden" class="order_item_id" name="order_item_id[]" value="{iid}" />
</td>
<td class="item_cost" width="1%" data-sort-value="{unit_dec}"><div class="view">{unit_price}</div></td>
<td class="quantity" width="1%">
<div class="view"><small class="times">&times;</small> {qty}</div>
<div class="edit" style="display:none;"><input type="number" step="1" min="0" name="order_item_qty[{iid}]" value="{qty}" size="4" class="quantity" /></div>
<div class="refund" style="display:none;"><input type="number" step="1" min="0" max="{qty}" name="refund_order_item_qty[{iid}]" placeholder="0" size="4" class="refund_order_item_qty" /></div>
</td>
<td class="line_cost" width="1%">
<div class="view">{line_total}</div>
<div class="edit" style="display:none;"><input type="text" name="line_total[{iid}]" value="{line_dec}" class="line_total wc_input_price" /></div>
<div class="refund" style="display:none;"><input type="text" name="refund_line_total[{iid}]" placeholder="0.00" class="refund_line_total wc_input_price" /></div>
</td>
{tax_cell}
<td class="wc-order-edit-line-item" width="1%">
<div class="wc-order-edit-line-item-actions">{item_actions}</div>
</td>
</tr>"##,
            iid = item.id,
            name_esc = esc(&item.name),
            unit_price = wc_price_html(item.unit_price_cents, settings),
            qty = item.quantity,
            line_total = wc_price_html(item.total_cents, settings),
            line_dec = esc(&cents_to_decimal_str(item.total_cents, &settings.currency)),
            unit_dec = esc(&cents_to_decimal_str(item.unit_price_cents, &settings.currency)),
            thumb = all_products
                .iter()
                .find(|p| p.id == item.product_id)
                .map(|p| p.image_url.trim().to_owned())
                .filter(|u| !u.is_empty())
                .map(|u| format!(
                    r##"<img width="150" height="150" src="{}" class="attachment-thumbnail size-thumbnail" alt="" decoding="async" />"##,
                    esc(&u)
                ))
                .unwrap_or_default(),
            item_actions = if editable {
                format!(
                    r##"<a class="edit-order-item tips" href="#" data-tip="Edit item" aria-label="Edit item"></a><a class="delete-order-item tips" href="#" data-tip="Delete item" aria-label="Delete item" data-item-id="{}"></a>"##,
                    item.id
                )
            } else {
                String::new()
            },
        );
    }

    let mut shipping_rows = String::new();
    if order.shipping_total_cents > 0 || !order.shipping_method_title.is_empty() {
        let stitle = if order.shipping_method_title.is_empty() {
            "Shipping"
        } else {
            &order.shipping_method_title
        };
        let tax_col_td = if settings.taxes_enabled {
            r##"<td class="line_tax" width="1%"><div class="view">&ndash;</div></td>"##
        } else {
            ""
        };
        let _ = write!(
            shipping_rows,
            r##"<tr class="shipping">
<td class="thumb"><div></div></td>
<td class="name"><div class="view">{stitle}</div></td>
<td class="item_cost" width="1%">&nbsp;</td>
<td class="quantity" width="1%">&nbsp;</td>
<td class="line_cost" width="1%"><div class="view">{scost}</div></td>
{tax_col_td}
<td class="wc-order-edit-line-item" width="1%"></td>
</tr>"##,
            stitle = esc(stitle),
            scost = wc_price_html(order.shipping_total_cents, settings),
        );
    }

    let mut refund_rows = String::new();
    for r in &refunds {
        let (_, rdate, _) = format_wc_date_display(&r.created_at);
        let tax_col_td = if settings.taxes_enabled {
            r##"<td class="line_tax" width="1%">&nbsp;</td>"##
        } else {
            ""
        };
        let _ = write!(
            refund_rows,
            r##"<tr class="refund" data-order_refund_id="{rid}">
<td class="thumb"><div></div></td>
<td class="name">Refund #{rid} &ndash; {rdate}{reason}</td>
<td class="item_cost" width="1%">&nbsp;</td>
<td class="quantity" width="1%">&nbsp;</td>
<td class="line_cost" width="1%"><div class="view">-{ramt}</div></td>
{tax_col_td}
<td class="wc-order-edit-line-item" width="1%"></td>
</tr>"##,
            rid = r.id,
            rdate = esc(&rdate),
            reason = if r.reason.is_empty() {
                String::new()
            } else {
                format!(r##"<p class="description">{}</p>"##, esc(&r.reason))
            },
            ramt = wc_price_html(r.amount_cents, settings),
        );
    }

    let coupons_chips = if order.coupons.is_empty() {
        String::new()
    } else {
        let mut s = String::from(
            r##"<div class="wc-used-coupons"><ul class="wc_coupon_list"><li><strong>Coupon(s)</strong></li>"##,
        );
        for c in &order.coupons {
            let _ = write!(
                s,
                r##"<li class="code editable"><span>{}</span><a class="remove-coupon" href="javascript:void(0)" aria-label="Remove" data-code="{}"></a></li>"##,
                esc(c),
                esc(c)
            );
        }
        s.push_str("</ul></div>");
        s
    };

    let tax_th = if settings.taxes_enabled {
        r##"<th class="line_tax">Tax</th>"##
    } else {
        ""
    };

    let mut totals_rows = format!(
        r##"<tr><td class="label">Items Subtotal:</td><td width="1%"></td><td class="total">{}</td></tr>"##,
        wc_price_html(order.subtotal_cents, settings)
    );
    if order.discount_total_cents > 0 || !order.coupons.is_empty() {
        let _ = write!(
            totals_rows,
            r##"<tr><td class="label">Coupon(s):</td><td width="1%"></td><td class="total">-{}</td></tr>"##,
            wc_price_html(order.discount_total_cents, settings)
        );
    }
    if order.shipping_total_cents > 0 || !order.shipping_method_title.is_empty() {
        let _ = write!(
            totals_rows,
            r##"<tr><td class="label">Shipping:</td><td width="1%"></td><td class="total">{}</td></tr>"##,
            wc_price_html(order.shipping_total_cents, settings)
        );
    }
    if settings.taxes_enabled {
        let _ = write!(
            totals_rows,
            r##"<tr><td class="label">Tax:</td><td width="1%"></td><td class="total">{}</td></tr>"##,
            wc_price_html(order.tax_total_cents, settings)
        );
    }
    let _ = write!(
        totals_rows,
        r##"<tr><td class="label">Order Total:</td><td width="1%"></td><td class="total">{}</td></tr>"##,
        wc_price_html(order.total_cents, settings)
    );
    if order.refunded_total_cents > 0 {
        let _ = write!(
            totals_rows,
            r##"<tr><td class="label refunded-total">Refunded:</td><td width="1%"></td><td class="total refunded-total">-{}</td></tr>
<tr><td class="label label-highlight">Net Payment:</td><td width="1%"></td><td class="total">{}</td></tr>"##,
            wc_price_html(order.refunded_total_cents, settings),
            wc_price_html(order.refundable_cents(), settings),
        );
    }

    let mut product_select_opts =
        String::from(r##"<option value="">Select a product&hellip;</option>"##);
    for p in &all_products {
        let _ = write!(
            product_select_opts,
            r##"<option value="{}">{} ({})</option>"##,
            p.id,
            esc(&p.name),
            esc(&settings.format_price(p.active_price_cents()))
        );
    }

    let refund_btn = if !is_new && order.refundable_cents() > 0 {
        r##"<button type="button" class="button refund-items">Refund</button>"##
    } else {
        ""
    };
    // `html-order-items.php`: editable orders get add/coupon/recalculate, others a notice.
    let bulk_actions_html = if editable {
        format!(
            r##"<button type="button" class="button add-line-item">Add item(s)</button>
<button type="button" class="button add-coupon">Apply coupon</button>
{refund_btn}
<button type="button" class="button button-primary calculate-action">Recalculate</button>"##
        )
    } else {
        format!(
            r##"<span class="description"><span class="woocommerce-help-tip" tabindex="0" aria-label="To edit this order change the status back to &quot;Pending payment&quot;" data-tip="To edit this order change the status back to &quot;Pending payment&quot;"></span> This order is no longer editable.</span>
{refund_btn}"##
        )
    };
    let add_tax_btn = if settings.taxes_enabled {
        r##"<button type="button" class="button add-order-tax">Add tax</button>"##
    } else {
        ""
    };
    let paid_table = if order.date_paid.trim().is_empty() || is_new {
        String::from(r##"<table class="wc-order-totals"></table>"##)
    } else {
        let (paid_short, _, _) = format_wc_date_display(&order.date_paid);
        let via = if order.payment_method_title.is_empty() {
            String::new()
        } else {
            format!(" via {}", esc(&order.payment_method_title))
        };
        format!(
            r##"<table class="wc-order-totals" style="border-top: 1px solid #999; margin-top:12px; padding-top:12px">
<tr><td class="label label-highlight">Paid: <br /></td><td width="1%"></td><td class="total">{paid}</td></tr>
<tr><td><span class="description">{date}{via}</span></td><td colspan="2"></td></tr>
</table>"##,
            paid = wc_price_html(order.total_cents, settings),
            date = esc(&paid_short),
        )
    };

    let order_items_inside = format!(
        r##"<div class="woocommerce_order_items_wrapper wc-order-items-editable">
<table cellpadding="0" cellspacing="0" class="woocommerce_order_items">
<thead>
<tr>
<th class="item sortable" colspan="2" data-sort="string-ins">Item</th>
<th class="item_cost sortable" data-sort="float">Price</th>
<th class="quantity sortable" data-sort="int">Qty</th>
<th class="line_cost sortable" data-sort="float">Total</th>
{tax_th}
<th class="wc-order-edit-line-item" width="1%">&nbsp;</th>
</tr>
</thead>
<tbody id="order_line_items">{line_items_rows}</tbody>
<tbody id="order_fee_line_items"></tbody>
<tbody id="order_shipping_line_items">{shipping_rows}</tbody>
<tbody id="order_refunds">{refund_rows}</tbody>
</table>
</div>
<div class="wc-order-data-row wc-order-totals-items wc-order-items-editable">
{coupons_chips}
<table class="wc-order-totals">{totals_rows}</table>
<div class="clear"></div>
<div class="clear"></div>
{paid_table}
<div class="clear"></div>
</div>
<div class="wc-order-data-row wc-order-bulk-actions wc-order-data-row-toggle">
<p class="add-items">
{bulk_actions_html}
</p>
</div>
<div class="wc-order-data-row wc-order-add-item wc-order-data-row-toggle" style="display:none;">
<button type="button" class="button add-order-item">Add product(s)</button>
<button type="button" class="button add-order-fee">Add fee</button>
<button type="button" class="button add-order-shipping">Add shipping</button>
{add_tax_btn}
<button type="button" class="button cancel-action">Cancel</button>
<button type="button" class="button button-primary save-action">Save</button>
</div>
<div class="wc-order-data-row wc-order-refund-items wc-order-data-row-toggle" style="display:none;">
<table class="wc-order-totals">
<tr>
<td class="label"><label for="restock_refunded_items">Restock refunded items:</label></td>
<td class="total"><input type="checkbox" id="restock_refunded_items" name="restock_refunded_items" checked="checked" /></td>
</tr>
<tr>
<td class="label">Amount already refunded:</td>
<td class="total">-{already_refunded}</td>
</tr>
<tr>
<td class="label">Total available to refund:</td>
<td class="total">{avail_refund}</td>
</tr>
<tr>
<td class="label"><label for="refund_amount"><span class="woocommerce-help-tip" tabindex="0" aria-label="Refund the line items above. This will show the total amount to be refunded" data-tip="Refund the line items above. This will show the total amount to be refunded"></span> Refund amount:</label></td>
<td class="total"><input type="text" id="refund_amount" name="refund_amount" class="wc_input_price" placeholder="0.00" /></td>
</tr>
<tr>
<td class="label"><label for="refund_reason"><span class="woocommerce-help-tip" tabindex="0" aria-label="Note: the refund reason will be visible by the customer." data-tip="Note: the refund reason will be visible by the customer."></span> Reason for refund (optional):</label></td>
<td class="total"><input type="text" id="refund_reason" name="refund_reason" /></td>
</tr>
</table>
<div class="clear"></div>
<div class="refund-actions">
<button type="button" class="button button-primary do-manual-refund">Refund manually</button>
<button type="button" class="button cancel-action">Cancel</button>
<div class="clear"></div>
</div>
</div>
<div id="wprs-fallback-add-item" class="wc-order-data-row" style="display:none;">
<p><label for="wprs_add_product_id"><strong>Add product:</strong></label>
<select id="wprs_add_product_id" name="add_product_id">{product_select_opts}</select>
<input type="number" name="add_quantity" value="1" min="1" style="width:70px;" />
<button type="button" class="button button-primary" id="wprs-add-item-submit">Add</button>
<button type="button" class="button" id="wprs-add-item-cancel">Cancel</button></p>
</div>
{ORDER_ITEMS_MODAL_TEMPLATES}"##,
        already_refunded = wc_price_html(order.refunded_total_cents, settings),
        avail_refund = wc_price_html(order.refundable_cents(), settings),
    );
    html.push_str(&render_postbox(
        "woocommerce-order-items",
        "Items",
        "Items",
        "",
        &order_items_inside,
    ));

    // 3. #woocommerce-order-downloads
    let mut dl_boxes = String::new();
    for perm in &downloads {
        let rem = if perm.downloads_remaining < 0 {
            "Unlimited".to_owned()
        } else {
            perm.downloads_remaining.to_string()
        };
        let _ = write!(
            dl_boxes,
            r##"<div class="wc-metabox closed">
<h3><strong>{}</strong> &mdash; Downloads remaining: {} (Downloaded {} times)</h3>
</div>"##,
            esc(&perm.file_name),
            esc(&rem),
            perm.download_count
        );
    }
    let downloads_inside = format!(
        r##"<div class="order_download_permissions wc-metaboxes-wrapper">
<div class="wc-metaboxes">{dl_boxes}</div>
<div class="toolbar">
<p class="buttons">
<select id="grant_access_id" class="wc-product-search" name="grant_access_id[]" multiple="multiple" style="width: 400px;" data-placeholder="Search for a downloadable product&hellip;" data-action="woocommerce_json_search_downloadable_products_and_variations">{product_select_opts}</select>
<button type="button" class="button grant_access">Grant access</button>
</p>
<div class="clear"></div>
</div>
</div>"##
    );
    html.push_str(&render_postbox(
        "woocommerce-order-downloads",
        r##"Downloadable product permissions<span class="woocommerce-help-tip" tabindex="0" data-tip="Note: Permissions for order items will automatically be granted when the order status changes to processing/completed."></span>"##,
        "Downloadable product permissions",
        "hide-if-js",
        &downloads_inside,
    ));

    // 4. #postcustom (Custom Fields metabox)
    let list_table_style = if custom_fields.is_empty() {
        r##" style="display: none;""##
    } else {
        ""
    };
    let mut meta_rows = String::new();
    for cf in &custom_fields {
        let _ = write!(
            meta_rows,
            r##"<tr id="meta-{mid}">
<td class="left"><input type="text" size="20" value="{k}" readonly="readonly" />
<div class="submit"><button type="button" class="button deletemeta button-small" data-meta-id="{mid}">Delete</button></div></td>
<td><textarea rows="2" cols="30" readonly="readonly">{v}</textarea></td>
</tr>"##,
            mid = cf.id,
            k = esc(&cf.key),
            v = esc(&cf.value),
        );
    }
    let postcustom_inside = format!(
        r##"<div id="postcustomstuff">
<div id="ajax-response"></div>
<table id="list-table"{list_table_style}>
<thead><tr><th class="left">Name</th><th>Value</th></tr></thead>
<tbody id="the-list" data-wp-lists="list:meta">{meta_rows}</tbody>
</table>
<p><strong>Add New Custom Field:</strong></p>
<table id="newmeta">
<thead><tr><th class="left"><label for="metakeyselect">Name</label></th><th><label for="metavalue">Value</label></th></tr></thead>
<tbody>
<tr>
<td id="newmetaleft" class="left">
<span id="metakey-search">
<select id="metakeyselect" name="metakeyselect" class="wc-order-metakey-search" data-placeholder="Add existing" data-minimum-input-length="0" data-order_id="{oid}" style="width:100%;">
<option value=""></option>
<option value="_order_reference">_order_reference</option>
<option value="_delivery_instructions">_delivery_instructions</option>
<option value="_gift_message">_gift_message</option>
</select>
</span>
<input class="hidden" type="text" id="metakeyinput" name="metakeyinput" value="" aria-label="New custom field name" />
<button type="button" id="newmeta-button" class="button button-small hide-if-no-js" onclick="var i=document.getElementById('metakeyinput'),s=document.getElementById('metakey-search'),e=document.getElementById('enternew'),c=document.getElementById('cancelnew');i.classList.toggle('hidden');s.classList.toggle('hidden');e.classList.toggle('hidden');c.classList.toggle('hidden');">
<span id="enternew">Enter new</span>
<span id="cancelnew" class="hidden">Cancel</span>
</button>
</td>
<td><textarea id="metavalue" name="metavalue" rows="2" cols="25"></textarea></td>
</tr>
</tbody>
</table>
<div class="submit add-custom-field">
<input type="submit" name="addmeta" id="newmeta-submit" class="button" value="Add Custom Field" />
</div>
</div>
<p>Custom fields can be used to add extra metadata to an order that you can <a href="https://wordpress.org/documentation/article/assign-custom-fields/" target="_blank" rel="noopener noreferrer">use in your theme</a>.</p>"##,
        oid = order.id,
    );
    html.push_str(&render_postbox(
        "order_custom",
        "Custom Fields",
        "Custom Fields",
        "",
        &postcustom_inside,
    ));

    html.push_str(
        r##"</div><div id="advanced-sortables" class="meta-box-sortables"></div></div>
</div>
</div>
</form>
</div>"##,
    );

    footer_html.push_str(&order_edit_fallback_js(order.id, &nonce));

    AdminPageResponse::Page {
        body_classes: orders_body_classes(),
        head_html,
        content: html,
        footer_html,
    }
}

fn run_wc_order_action<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    action: &str,
    settings: &CommerceSettings,
) {
    match action {
        "send_order_details" => {
            let _ = send_customer_invoice_email(cx, order, settings);
            let _ = add_order_note(
                cx,
                order.id,
                "admin",
                "Order details manually sent to customer.",
                false,
            );
        }
        "send_order_details_admin" => {
            send_new_order_admin_email(cx, order, settings);
            let _ = add_order_note(
                cx,
                order.id,
                "admin",
                "New order notification manually resent to store admin.",
                false,
            );
        }
        "regenerate_download_permissions" => {
            let _ = grant_downloads_for_order(cx, order);
            let _ = add_order_note(
                cx,
                order.id,
                "admin",
                "Download permissions regenerated.",
                false,
            );
        }
        _ => {}
    }
}

const ORDER_PREVIEW_MODAL_TEMPLATE: &str = r##"<script type="text/template" id="tmpl-wc-modal-view-order">
<div class="wc-backbone-modal wc-order-preview">
<div class="wc-backbone-modal-content">
<section class="wc-backbone-modal-main" role="main">
<header class="wc-backbone-modal-header">
<mark class="order-status status-{{ data.status }}"><span>{{ data.status_name }}</span></mark>
<h1>Order #{{ data.order_number }}</h1>
<button class="modal-close modal-close-link dashicons dashicons-no-alt">
<span class="screen-reader-text">Close modal panel</span>
</button>
</header>
<article>
<div class="wc-order-preview-addresses">
<div class="wc-order-preview-address">
<h2>Billing details</h2>
{{{ data.formatted_billing_address }}}
<# if ( data.data.billing.email ) { #>
<strong>Email</strong>
<a href="mailto:{{ data.data.billing.email }}">{{ data.data.billing.email }}</a>
<# } #>
<# if ( data.data.billing.phone ) { #>
<strong>Phone</strong>
<a href="tel:{{ data.data.billing.phone }}">{{ data.data.billing.phone }}</a>
<# } #>
<# if ( data.payment_via ) { #>
<strong>Payment via</strong>
{{ data.payment_via }}
<# } #>
</div>
<# if ( data.needs_shipping ) { #>
<div class="wc-order-preview-address">
<h2>Shipping details</h2>
<# if ( data.ship_to_billing ) { #>
{{{ data.formatted_billing_address }}}
<# } else { #>
{{{ data.formatted_shipping_address }}}
<# } #>
<# if ( data.shipping_via ) { #>
<strong>Shipping method</strong>
{{ data.shipping_via }}
<# } #>
</div>
<# } #>
<# if ( data.data.customer_note ) { #>
<div class="wc-order-preview-note">
<strong>Note</strong>
{{ data.data.customer_note }}
</div>
<# } #>
</div>
{{{ data.item_html }}}
</article>
<# if ( data.actions_html || data.is_editable ) { #>
<footer>
<div class="inner">
{{{ data.actions_html }}}
<# if ( data.is_editable ) { #>
<div class="wc-backbone-modal-buttons">
<a class="button button-primary button-large" aria-label="Edit this order" href="/wp-admin/admin.php?page=wc-orders&amp;action=edit&amp;id={{ data.data.id }}">Edit</a>
</div>
<# } #>
</div>
</footer>
<# } #>
</section>
</div>
</div>
<div class="wc-backbone-modal-backdrop modal-close"></div>
</script>"##;

const ORDER_ITEMS_MODAL_TEMPLATES: &str = r##"<script type="text/template" id="tmpl-wc-modal-add-products">
<div class="wc-backbone-modal wc-backbone-modal-add-products">
<div class="wc-backbone-modal-content">
<section class="wc-backbone-modal-main" role="main">
<header class="wc-backbone-modal-header">
<h1>Add products</h1>
<button class="modal-close modal-close-link dashicons dashicons-no-alt">
<span class="screen-reader-text">Close modal panel</span>
</button>
</header>
<article>
<form action="" method="post">
<table class="widefat">
<thead><tr><th>Product</th><th>Quantity</th></tr></thead>
<tbody data-row="&lt;td&gt;&lt;select class=&quot;wc-product-search&quot; name=&quot;item_id&quot; data-allow_clear=&quot;true&quot; data-display_stock=&quot;true&quot; data-placeholder=&quot;Search for a product&hellip;&quot;&gt;&lt;/select&gt;&lt;/td&gt;&lt;td&gt;&lt;input type=&quot;number&quot; step=&quot;1&quot; min=&quot;0&quot; max=&quot;9999&quot; autocomplete=&quot;off&quot; name=&quot;item_qty&quot; placeholder=&quot;1&quot; size=&quot;4&quot; class=&quot;quantity&quot; /&gt;&lt;/td&gt;">
<tr>
<td><select class="wc-product-search" name="item_id" data-allow_clear="true" data-display_stock="true" data-placeholder="Search for a product&hellip;"></select></td>
<td><input type="number" step="1" min="0" max="9999" autocomplete="off" name="item_qty" placeholder="1" size="4" class="quantity" /></td>
</tr>
</tbody>
</table>
</form>
</article>
<footer><div class="wc-backbone-modal-buttons"><button id="btn-ok" class="button button-primary button-large">Add</button></div></footer>
</section>
</div>
</div>
<div class="wc-backbone-modal-backdrop modal-close"></div>
</script>
<script type="text/template" id="tmpl-wc-modal-add-tax">
<div class="wc-backbone-modal wc-modal-add-tax">
<div class="wc-backbone-modal-content">
<section class="wc-backbone-modal-main" role="main">
<header class="wc-backbone-modal-header">
<h1>Add tax</h1>
<button class="modal-close modal-close-link dashicons dashicons-no-alt">
<span class="screen-reader-text">Close modal panel</span>
</button>
</header>
<article>
<form action="" method="post">
<table class="widefat striped wc-tax-rate-results">
<thead><tr><th></th><th>Rate name</th><th>Tax class</th><th>Rate code</th><th>Rate %</th></tr></thead>
<tbody><tr class="no-items"><td colspan="5">Loading tax rates&hellip;</td></tr></tbody>
</table>
</form>
</article>
<footer><div class="wc-backbone-modal-buttons"><button id="btn-ok" class="button button-primary button-large" disabled>Add</button></div></footer>
</section>
</div>
</div>
<div class="wc-backbone-modal-backdrop modal-close"></div>
</script>"##;

const ORDERS_LIST_FALLBACK_JS: &str = r##"<script>
(function(){
  var selectAll = document.getElementById('cb-select-all-1');
  if (selectAll) {
    selectAll.addEventListener('change', function() {
      document.querySelectorAll('#the-list input[type="checkbox"]').forEach(function(cb){ cb.checked = selectAll.checked; });
    });
  }
})();
</script>"##;

fn order_edit_fallback_js(order_id: i64, nonce: &str) -> String {
    format!(
        r##"<script>
(function(){{
  // Postbox collapse toggle
  document.querySelectorAll('.postbox .handlediv').forEach(function(btn){{
    btn.addEventListener('click', function(){{
      var box = btn.closest('.postbox');
      if (!box) return;
      var closed = box.classList.toggle('closed');
      btn.setAttribute('aria-expanded', String(!closed));
    }});
  }});
  // Order note visibility select swaps button text & email template link
  var noteType = document.getElementById('order_note_type');
  var addNoteBtn = document.querySelector('#woocommerce-order-notes button.add_note');
  var emailHint = document.querySelector('#woocommerce-order-notes .add_note_email_settings');
  if (noteType && addNoteBtn) {{
    noteType.addEventListener('change', function(){{
      var opt = noteType.options[noteType.selectedIndex];
      if (opt && opt.dataset.buttonLabel) addNoteBtn.textContent = opt.dataset.buttonLabel;
      if (emailHint) emailHint.hidden = (noteType.value !== 'customer');
    }});
  }}
  function submitOp(op, extra) {{
    var f = document.createElement('form');
    f.method = 'post';
    f.action = window.location.href;
    var add = function(k, v) {{
      var i = document.createElement('input');
      i.type = 'hidden'; i.name = k; i.value = v; f.appendChild(i);
    }};
    add('wprs_commerce_nonce', '{nonce}');
    add('_wpnonce', '{nonce}');
    add('post_ID', '{order_id}');
    add('op', op);
    Object.keys(extra || {{}}).forEach(function(k){{ add(k, extra[k]); }});
    document.body.appendChild(f);
    f.submit();
  }}
  // Progressive fallback if WooCommerce meta-boxes-order JS is not active
  if (typeof window.woocommerce_admin_meta_boxes === 'undefined' || !window.jQuery) {{
    document.querySelectorAll('#order_data a.edit_address').forEach(function(a){{
      a.addEventListener('click', function(e){{
        e.preventDefault();
        var col = a.closest('.order_data_column');
        if (!col) return;
        var v = col.querySelector('div.address'), ed = col.querySelector('div.edit_address');
        if (v) v.style.display = 'none';
        if (ed) ed.style.display = 'block';
      }});
    }});
    if (addNoteBtn && {order_id} > 0) {{
      addNoteBtn.addEventListener('click', function(){{
        var txt = (document.getElementById('add_order_note') || {{}}).value || '';
        if (!txt.trim()) return;
        submitOp('add_note', {{ order_note: txt, order_note_type: noteType ? noteType.value : '' }});
      }});
    }}
    var addLineBtn = document.querySelector('#woocommerce-order-items .add-line-item');
    var fallbackBox = document.getElementById('wprs-fallback-add-item');
    if (addLineBtn && fallbackBox) {{
      addLineBtn.addEventListener('click', function(){{ fallbackBox.style.display = 'block'; }});
    }}
    var cancelFb = document.getElementById('wprs-add-item-cancel');
    if (cancelFb && fallbackBox) {{
      cancelFb.addEventListener('click', function(){{ fallbackBox.style.display = 'none'; }});
    }}
    var submitFb = document.getElementById('wprs-add-item-submit');
    if (submitFb && {order_id} > 0) {{
      submitFb.addEventListener('click', function(){{
        var sel = document.getElementById('wprs_add_product_id');
        var qty = document.querySelector('#wprs-fallback-add-item input[name="add_quantity"]');
        if (sel && sel.value) submitOp('add_item', {{ add_product_id: sel.value, add_quantity: qty ? qty.value : '1' }});
      }});
    }}
  }}
  document.querySelectorAll('#postcustom button.deletemeta').forEach(function(btn){{
    btn.addEventListener('click', function(){{
      submitOp('delete_meta', {{ meta_id: btn.dataset.metaId || '' }});
    }});
  }});
  // Initialize SelectWoo searchable "Add existing" combobox on Custom Fields
  if (window.jQuery && window.jQuery.fn && typeof window.jQuery.fn.selectWoo === 'function') {{
    window.jQuery(function($){{
      var $mk = $('#metakeyselect.wc-order-metakey-search');
      if ($mk.length && !$mk.hasClass('select2-hidden-accessible')) {{
        $mk.selectWoo({{
          placeholder: 'Add existing',
          allowClear: true,
          minimumInputLength: 0,
          width: '100%',
          ajax: {{
            url: '/wp-admin/admin-ajax.php',
            dataType: 'json',
            delay: 150,
            data: function(params){{
              return {{
                action: 'woocommerce_json_search_order_metakeys',
                term: params.term || '',
                security: (window.woocommerce_admin_meta_boxes && window.woocommerce_admin_meta_boxes.search_order_metakeys_nonce) || '{nonce}'
              }};
            }},
            processResults: function(data){{
              var out = [];
              if (data && typeof data === 'object') {{
                Object.keys(data).forEach(function(k){{ out.push({{ id: k, text: data[k] }}); }});
              }}
              return {{ results: out }};
            }},
            cache: true
          }}
        }});
      }}
    }});
  }}
}})();
</script>"##,
        nonce = esc(nonce),
    )
}
