//! WooCommerce-compatible REST API (`/wc/v3/*`) and Headless Store API (`/wc/store/v1/*`).

use crate::cart::{
    Address, CartSession, ComputedCartBundle, add_to_cart_returning,
    apply_coupon_to_cart_with_settings, compute_cart_totals_with_context,
    compute_cart_totals_with_prefetched, load_session_or_new, remove_cart_item,
    remove_coupon_from_cart, resolve_session_key, save_session, session_cookie_header,
    update_cart_item_returning,
};
use crate::catalog::{
    Product, ProductAttribute, ProductCategory, ProductFilter, ProductReview, ProductType,
    ProductVariation, category_to_wc_json, create_category, create_product, create_review,
    create_variation, delete_category, delete_product, delete_review, delete_variation,
    get_product, get_product_by_slug, get_variations_for_products, list_categories, list_products,
    list_reviews, list_variations, product_to_wc_json, review_to_wc_json, update_product,
    update_review_status, variation_to_wc_json,
};
use crate::coupons::{
    Coupon, DiscountType, coupon_to_wc_json, create_coupon, delete_coupon, get_coupon,
    list_coupons, update_coupon,
};
use crate::crypto::{constant_time_eq, parse_basic_auth};
use crate::money::{
    CurrencyPosition, cents_to_decimal_str, parse_decimal_to_cents, parse_percent_to_bps,
};
use crate::orders::{
    CheckoutInput, Order, OrderFilter, add_order_note, compute_sales_report, create_order_direct,
    create_refund, delete_order, get_order, list_order_notes, list_order_refunds, list_orders,
    order_to_wc_json, place_order_from_cart, update_order_status,
};
use crate::payments::{
    enabled_gateway_ids_with_custom, enabled_gateways_with_custom, gateway_to_wc_json,
};
use crate::schema::{ensure_schema, row_i64};
use crate::settings::{CommerceSettings, load_settings_arc, save_settings};
use crate::tax_shipping::{
    ShippingZone, TaxRate, create_shipping_zone, create_tax_rate, delete_shipping_zone,
    delete_tax_rate, list_shipping_methods, list_shipping_zones, list_tax_rates,
    shipping_zone_to_wc_json, tax_rate_to_wc_json,
};
use crate::webhooks::{
    WebhookRecord, authenticate_api_key, create_webhook, delete_webhook, list_webhooks,
    webhook_to_wc_json,
};
use serde_json::{Value as JsonValue, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use wprs_sdk::{PluginHost, PluginRestRequest, PluginRestResponse, register_rest_route};

pub fn register_commerce_rest_routes<C: PluginHost + 'static>(cx: &mut C) {
    register_rest_route(cx, "/wc/v3", Arc::new(handle_wc_v3));
    register_rest_route(cx, "/wc/store/v1", Arc::new(handle_wc_store_v1));
}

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

fn json_str(v: &JsonValue, key: &str) -> Option<String> {
    v.get(key).and_then(|x| match x {
        JsonValue::String(s) => Some(s.clone()),
        JsonValue::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

fn json_i64(v: &JsonValue, key: &str) -> Option<i64> {
    v.get(key).and_then(|x| {
        x.as_i64()
            .or_else(|| x.as_str().and_then(|s| s.parse().ok()))
    })
}

fn json_bool(v: &JsonValue, key: &str) -> Option<bool> {
    v.get(key).and_then(|x| {
        x.as_bool().or_else(|| match x.as_str() {
            Some("true" | "1" | "yes") => Some(true),
            Some("false" | "0" | "no") => Some(false),
            _ => None,
        })
    })
}

fn is_https_or_loopback_site(site_url: &str) -> bool {
    let trimmed = site_url.trim().to_ascii_lowercase();
    if trimmed.starts_with("https://") {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix("http://") {
        let authority = rest.split('/').next().unwrap_or("");
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        if host_port.starts_with("[::1]") {
            return true;
        }
        let host = host_port.split(':').next().unwrap_or("");
        return matches!(host, "localhost" | "127.0.0.1" | "::1");
    }
    false
}

/// Authenticate `/wc/v3/*` via WooCommerce `ck_`/`cs_` API keys (Basic Auth, or query params
/// over HTTPS/loopback only) or an authenticated WPRS administrator/shop_manager session.
/// API keys are bound to their backing WordPress user, which must still exist and hold
/// `manage_woocommerce` or `manage_options`.
fn require_wc_v3_auth<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    write: bool,
) -> Result<(), PluginRestResponse> {
    if req.method == "OPTIONS" {
        return Ok(());
    }
    // 1. Consumer Key / Consumer Secret via HTTP Basic Auth
    if let Some(auth_hdr) = req.header("authorization")
        && let Some((user, pass)) = parse_basic_auth(auth_hdr)
        && user.starts_with("ck_")
    {
        return match authenticate_api_key(cx, &user, &pass) {
            Ok(Some(auth)) => {
                if !crate::roles::user_can_manage_commerce(cx, auth.user_id) {
                    return Err(json_err(
                        403,
                        "woocommerce_rest_cannot_view",
                        "API key user no longer exists or lacks required store management capabilities.",
                    ));
                }
                let ok = if write {
                    auth.can_write()
                } else {
                    auth.can_read()
                };
                if ok {
                    Ok(())
                } else {
                    Err(json_err(
                        403,
                        "woocommerce_rest_cannot_edit",
                        "API key lacks required permission for this action.",
                    ))
                }
            }
            _ => Err(json_err(
                401,
                "woocommerce_rest_authentication_error",
                "Invalid consumer key or consumer secret.",
            )),
        };
    }

    // 2. Consumer Key / Secret via query string (`?consumer_key=...&consumer_secret=...`)
    // Only allowed over HTTPS or local loopback; plain HTTP must use HTTP Basic Auth over TLS.
    if let (Some(ck), Some(cs)) = (
        req.query_str("consumer_key"),
        req.query_str("consumer_secret"),
    ) {
        let site_url = cx.host_site_url();
        if !is_https_or_loopback_site(&site_url) {
            return Err(json_err(
                401,
                "woocommerce_rest_authentication_error",
                "Query-string API credentials are not permitted over plain HTTP. Use HTTPS or HTTP Basic Auth.",
            ));
        }
        return match authenticate_api_key(cx, &ck, &cs) {
            Ok(Some(auth)) => {
                if !crate::roles::user_can_manage_commerce(cx, auth.user_id) {
                    return Err(json_err(
                        403,
                        "woocommerce_rest_cannot_view",
                        "API key user no longer exists or lacks required store management capabilities.",
                    ));
                }
                let ok = if write {
                    auth.can_write()
                } else {
                    auth.can_read()
                };
                if ok {
                    Ok(())
                } else {
                    Err(json_err(
                        403,
                        "woocommerce_rest_cannot_edit",
                        "API key lacks required permission for this action.",
                    ))
                }
            }
            _ => Err(json_err(
                401,
                "woocommerce_rest_authentication_error",
                "Invalid consumer key or consumer secret.",
            )),
        };
    }

    // 3. Logged-in WPRS admin or shop_manager
    if cx.host_current_user_id() > 0 && crate::roles::can_manage_commerce(cx) {
        return Ok(());
    }

    Err(json_err(
        401,
        "woocommerce_rest_cannot_view",
        "Authentication required. Provide WPRS Commerce API keys (ck_/cs_) or log in as an administrator.",
    ))
}

fn handle_wc_v3<C: PluginHost>(cx: &mut C, req: &PluginRestRequest) -> Option<PluginRestResponse> {
    if req.method == "OPTIONS" {
        return Some(json_ok(200, json!({"ok": true})));
    }
    if let Err(e) = ensure_schema(cx) {
        return Some(json_err(500, "wprs_commerce_db_error", &e));
    }

    let sub = req
        .route
        .strip_prefix("/wc/v3")
        .unwrap_or("")
        .trim_matches('/');
    let segs: Vec<&str> = if sub.is_empty() {
        Vec::new()
    } else {
        sub.split('/').collect()
    };

    // Public namespace discovery at `/wc/v3`
    if segs.is_empty() && req.method == "GET" {
        return Some(json_ok(
            200,
            json!({
                "namespace": "wc/v3",
                "routes": [
                    "/wc/v3/products",
                    "/wc/v3/products/batch",
                    "/wc/v3/products/export",
                    "/wc/v3/products/import",
                    "/wc/v3/products/(?P<id>[\\d]+)",
                    "/wc/v3/products/(?P<id>[\\d]+)/duplicate",
                    "/wc/v3/products/(?P<id>[\\d]+)/variations",
                    "/wc/v3/products/(?P<id>[\\d]+)/variations/generate",
                    "/wc/v3/products/categories",
                    "/wc/v3/products/categories/batch",
                    "/wc/v3/products/tags",
                    "/wc/v3/products/tags/batch",
                    "/wc/v3/products/attributes",
                    "/wc/v3/products/attributes/(?P<id>[\\d]+)/terms",
                    "/wc/v3/products/shipping_classes",
                    "/wc/v3/products/reviews",
                    "/wc/v3/orders",
                    "/wc/v3/orders/batch",
                    "/wc/v3/orders/(?P<id>[\\d]+)",
                    "/wc/v3/orders/(?P<id>[\\d]+)/notes",
                    "/wc/v3/orders/(?P<id>[\\d]+)/refunds",
                    "/wc/v3/orders/(?P<id>[\\d]+)/downloads",
                    "/wc/v3/refunds",
                    "/wc/v3/coupons",
                    "/wc/v3/coupons/batch",
                    "/wc/v3/customers",
                    "/wc/v3/customers/batch",
                    "/wc/v3/customers/(?P<id>[\\d]+)",
                    "/wc/v3/customers/(?P<id>[\\d]+)/downloads",
                    "/wc/v3/taxes",
                    "/wc/v3/taxes/classes",
                    "/wc/v3/taxes/classes/(?P<slug>[a-z0-9_-]+)",
                    "/wc/v3/shipping/zones",
                    "/wc/v3/shipping/zones/(?P<id>[\\d]+)",
                    "/wc/v3/shipping/zones/(?P<id>[\\d]+)/locations",
                    "/wc/v3/shipping/zones/(?P<id>[\\d]+)/methods",
                    "/wc/v3/shipping/zones/(?P<id>[\\d]+)/methods/(?P<instance_id>[\\d]+)",
                    "/wc/v3/shipping_methods",
                    "/wc/v3/shipping_methods/(?P<id>[a-z0-9_-]+)",
                    "/wc/v3/payment_gateways",
                    "/wc/v3/payment_gateways/(?P<id>[a-z0-9_-]+)",
                    "/wc/v3/data",
                    "/wc/v3/data/countries",
                    "/wc/v3/data/countries/(?P<code>[A-Z]{2})",
                    "/wc/v3/data/continents",
                    "/wc/v3/data/currencies",
                    "/wc/v3/data/currencies/current",
                    "/wc/v3/settings",
                    "/wc/v3/settings/groups",
                    "/wc/v3/settings/(?P<group>[a-z_-]+)",
                    "/wc/v3/settings/(?P<group>[a-z_-]+)/(?P<id>[a-z0-9_-]+)",
                    "/wc/v3/reports",
                    "/wc/v3/reports/sales",
                    "/wc/v3/reports/top_sellers",
                    "/wc/v3/reports/orders/totals",
                    "/wc/v3/reports/products/totals",
                    "/wc/v3/reports/customers/totals",
                    "/wc/v3/reports/coupons/totals",
                    "/wc/v3/reports/reviews/totals",
                    "/wc/v3/webhooks",
                    "/wc/v3/webhooks/square",
                    "/wc/v3/webhooks/btcpay",
                    "/wc/v3/system_status",
                    "/wc/v3/system_status/tools",
                    "/wc/v3/system_status/tools/(?P<id>[a-z0-9_-]+)",
                    "/wc/v3/scheduled-actions",
                    "/wc/v3/scheduled-actions/(?P<id>[\\d]+)",
                    "/wc/v3/scheduled-actions/(?P<id>[\\d]+)/run"
                ]
            }),
        ));
    }

    // Inbound payment gateway webhooks authenticate via HMAC signatures rather than WC API keys.
    if req.method == "POST" {
        match segs.as_slice() {
            ["webhooks", "square"] => {
                return Some(crate::rest_extended::handle_square_webhook(cx, req));
            }
            ["webhooks", "btcpay"] => {
                return Some(crate::rest_extended::handle_btcpay_webhook(cx, req));
            }
            _ => {}
        }
    }

    let is_write = !matches!(req.method.as_str(), "GET" | "HEAD");
    if let Err(err_resp) = require_wc_v3_auth(cx, req, is_write) {
        return Some(err_resp);
    }

    let settings = load_settings_arc(cx);
    let site_url = cx.host_site_url();

    if let Some(resp) =
        crate::rest_extended::handle_extended_wc_v3(cx, req, &segs, &settings, &site_url)
    {
        return Some(resp);
    }

    match segs.as_slice() {
        // --- Products ---
        ["products"] if req.method == "GET" => {
            let page = req
                .query_str("page")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1);
            let per_page = req
                .query_str("per_page")
                .and_then(|s| s.parse().ok())
                .unwrap_or(20);
            let filter = ProductFilter {
                search: req.query_str("search"),
                status: req.query_str("status"),
                product_type: req.query_str("type"),
                category_id: req.query_str("category").and_then(|s| s.parse().ok()),
                sku: req.query_str("sku"),
                featured: req.query_str("featured").map(|s| s == "true" || s == "1"),
                on_sale: req.query_str("on_sale").map(|s| s == "true" || s == "1"),
                orderby: req.query_str("orderby").unwrap_or_default(),
                page,
                per_page,
                ..Default::default()
            };
            match (list_products(cx, &filter), list_categories(cx)) {
                (Ok(res), Ok(cats)) => {
                    let arr: Vec<JsonValue> = res
                        .products
                        .iter()
                        .map(|p| product_to_wc_json(p, &site_url, &settings, &cats))
                        .collect();
                    Some(json_list_paged(
                        JsonValue::Array(arr),
                        res.total,
                        res.per_page,
                    ))
                }
                (Err(e), _) | (_, Err(e)) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let prod = product_from_json(&body, Product::default(), &settings.currency);
            match (create_product(cx, prod), list_categories(cx)) {
                (Ok(created), Ok(cats)) => {
                    if body.get("grouped_products").is_some() {
                        let _ = crate::tags_attrs::set_product_relations(
                            cx,
                            created.id,
                            "grouped",
                            &created.grouped_ids,
                        );
                    }
                    let j = product_to_wc_json(&created, &site_url, &settings, &cats);
                    crate::webhooks::dispatch_event(cx, "product.created", &j);
                    Some(json_ok(201, j))
                }
                (Err(e), _) | (_, Err(e)) => {
                    Some(json_err(400, "woocommerce_rest_product_invalid", &e))
                }
            }
        }
        ["products", "export"] if req.method == "GET" => {
            match crate::csv_io::export_products_csv(cx) {
                Ok(bytes) => Some(PluginRestResponse {
                    status: 200,
                    headers: vec![
                        ("Content-Type".into(), "text/csv; charset=UTF-8".into()),
                        (
                            "Content-Disposition".into(),
                            "attachment; filename=\"wprs-commerce-products.csv\"".into(),
                        ),
                    ],
                    body: bytes,
                }),
                Err(e) => Some(json_err(500, "wprs_commerce_export_error", &e)),
            }
        }
        ["products", "import"] if req.method == "POST" => {
            let ct = req.content_type.as_deref().unwrap_or("");
            let (csv_text, update_existing) = if ct.contains("json") {
                let body = match parse_body_json(req) {
                    Ok(b) => b,
                    Err(r) => return Some(r),
                };
                (
                    json_str(&body, "csv").unwrap_or_default(),
                    json_bool(&body, "update_existing").unwrap_or(true),
                )
            } else {
                (
                    String::from_utf8_lossy(&req.body).into_owned(),
                    req.query_str("update_existing")
                        .is_none_or(|v| v != "0" && v != "false"),
                )
            };
            match crate::csv_io::import_products_csv(cx, &csv_text, update_existing) {
                Ok(report) => Some(json_ok(
                    200,
                    serde_json::to_value(report).unwrap_or(json!({})),
                )),
                Err(e) => Some(json_err(400, "wprs_commerce_import_error", &e)),
            }
        }
        ["products", "categories"] if req.method == "GET" => match list_categories(cx) {
            Ok(cats) => {
                let arr: Vec<JsonValue> = cats.iter().map(category_to_wc_json).collect();
                Some(json_ok(200, JsonValue::Array(arr)))
            }
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["products", "categories"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let cat = ProductCategory {
                name: json_str(&body, "name").unwrap_or_default(),
                slug: json_str(&body, "slug").unwrap_or_default(),
                parent_id: json_i64(&body, "parent").unwrap_or(0),
                description: json_str(&body, "description").unwrap_or_default(),
                image_url: body
                    .pointer("/image/src")
                    .and_then(JsonValue::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                display_order: json_i64(&body, "menu_order").unwrap_or(0) as i32,
                ..Default::default()
            };
            match create_category(cx, cat) {
                Ok(c) => Some(json_ok(201, category_to_wc_json(&c))),
                Err(e) => Some(json_err(400, "woocommerce_rest_category_invalid", &e)),
            }
        }
        ["products", "categories", id_str] if req.method == "DELETE" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid category ID"));
            };
            match delete_category(cx, id) {
                Ok(true) => Some(json_ok(200, json!({"deleted": true, "id": id}))),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_term_invalid",
                    "Category not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", "reviews"] if req.method == "GET" => {
            let pid = req.query_str("product").and_then(|s| s.parse::<i64>().ok());
            let st = req.query_str("status");
            match list_reviews(cx, pid, st.as_deref()) {
                Ok(revs) => {
                    let arr: Vec<JsonValue> = revs.iter().map(review_to_wc_json).collect();
                    Some(json_ok(200, JsonValue::Array(arr)))
                }
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", "reviews"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let rev = ProductReview {
                product_id: json_i64(&body, "product_id").unwrap_or(0),
                reviewer_name: json_str(&body, "reviewer").unwrap_or_default(),
                reviewer_email: json_str(&body, "reviewer_email").unwrap_or_default(),
                rating: json_i64(&body, "rating").unwrap_or(5) as i32,
                review_text: json_str(&body, "review").unwrap_or_default(),
                status: json_str(&body, "status").unwrap_or_else(|| "approved".into()),
                ..Default::default()
            };
            match create_review(cx, rev) {
                Ok(r) => Some(json_ok(201, review_to_wc_json(&r))),
                Err(e) => Some(json_err(400, "woocommerce_rest_review_invalid", &e)),
            }
        }
        ["products", "reviews", id_str] if matches!(req.method.as_str(), "PUT" | "PATCH") => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid review ID"));
            };
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let status = json_str(&body, "status").unwrap_or_else(|| "approved".into());
            match update_review_status(cx, id, &status) {
                Ok(()) => Some(json_ok(200, json!({"id": id, "status": status}))),
                Err(e) => Some(json_err(400, "wprs_commerce_error", &e)),
            }
        }
        ["products", "reviews", id_str] if req.method == "DELETE" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid review ID"));
            };
            match delete_review(cx, id) {
                Ok(()) => Some(json_ok(200, json!({"deleted": true, "id": id}))),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", id_str] if req.method == "GET" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid product ID"));
            };
            match (get_product(cx, id), list_categories(cx)) {
                (Ok(Some(prod)), Ok(cats)) => Some(json_ok(
                    200,
                    product_to_wc_json(&prod, &site_url, &settings, &cats),
                )),
                (Ok(None), _) => Some(json_err(
                    404,
                    "woocommerce_rest_product_invalid_id",
                    "Product not found",
                )),
                (Err(e), _) | (_, Err(e)) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", id_str] if matches!(req.method.as_str(), "PUT" | "PATCH" | "POST") => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid product ID"));
            };
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let existing = match get_product(cx, id) {
                Ok(Some(p)) => p,
                Ok(None) => {
                    return Some(json_err(
                        404,
                        "woocommerce_rest_product_invalid_id",
                        "Product not found",
                    ));
                }
                Err(e) => return Some(json_err(500, "wprs_commerce_error", &e)),
            };
            let next = product_from_json(&body, existing, &settings.currency);
            match (update_product(cx, next), list_categories(cx)) {
                (Ok(updated), Ok(cats)) => {
                    if body.get("grouped_products").is_some() {
                        let _ = crate::tags_attrs::set_product_relations(
                            cx,
                            updated.id,
                            "grouped",
                            &updated.grouped_ids,
                        );
                    }
                    let j = product_to_wc_json(&updated, &site_url, &settings, &cats);
                    crate::webhooks::dispatch_event(cx, "product.updated", &j);
                    Some(json_ok(200, j))
                }
                (Err(e), _) | (_, Err(e)) => Some(json_err(400, "wprs_commerce_error", &e)),
            }
        }
        ["products", id_str] if req.method == "DELETE" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid product ID"));
            };
            let force = req
                .query_str("force")
                .is_some_and(|s| s == "true" || s == "1");
            match delete_product(cx, id, force) {
                Ok(true) => Some(json_ok(
                    200,
                    json!({"deleted": true, "id": id, "force": force}),
                )),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_product_invalid_id",
                    "Product not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", id_str, "variations"] if req.method == "GET" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid product ID"));
            };
            match list_variations(cx, id) {
                Ok(vars) => {
                    let arr: Vec<JsonValue> = vars
                        .iter()
                        .map(|v| variation_to_wc_json(v, &settings))
                        .collect();
                    Some(json_ok(200, JsonValue::Array(arr)))
                }
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", id_str, "variations"] if req.method == "POST" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid product ID"));
            };
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let mut attrs = BTreeMap::new();
            if let Some(arr) = body.get("attributes").and_then(JsonValue::as_array) {
                for a in arr {
                    if let (Some(n), Some(o)) = (json_str(a, "name"), json_str(a, "option")) {
                        attrs.insert(n, o);
                    }
                }
            }
            let var = ProductVariation {
                product_id: id,
                sku: json_str(&body, "sku").unwrap_or_default(),
                attributes: attrs,
                regular_price_cents: json_str(&body, "regular_price")
                    .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                    .unwrap_or(0),
                sale_price_cents: json_str(&body, "sale_price")
                    .and_then(|s| parse_decimal_to_cents(&s, &settings.currency)),
                manage_stock: json_bool(&body, "manage_stock").unwrap_or(false),
                stock_quantity: json_i64(&body, "stock_quantity").unwrap_or(0) as i32,
                stock_status: json_str(&body, "stock_status").unwrap_or_else(|| "instock".into()),
                weight_grams: json_str(&body, "weight")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0),
                status: json_str(&body, "status").unwrap_or_else(|| "publish".into()),
                ..Default::default()
            };
            match create_variation(cx, var) {
                Ok(v) => Some(json_ok(201, variation_to_wc_json(&v, &settings))),
                Err(e) => Some(json_err(400, "wprs_commerce_error", &e)),
            }
        }
        ["products", _pid, "variations", vid_str] if req.method == "DELETE" => {
            let Ok(vid) = vid_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid variation ID"));
            };
            match delete_variation(cx, vid) {
                Ok(true) => Some(json_ok(200, json!({"deleted": true, "id": vid}))),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_variation_invalid_id",
                    "Variation not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }

        // --- Orders ---
        ["orders"] if req.method == "GET" => {
            let filter = OrderFilter {
                status: req.query_str("status"),
                customer_id: req.query_str("customer").and_then(|s| s.parse().ok()),
                search: req.query_str("search"),
                page: req
                    .query_str("page")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(1),
                per_page: req
                    .query_str("per_page")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(20),
                ..Default::default()
            };
            match list_orders(cx, &filter) {
                Ok(res) => {
                    let arr: Vec<JsonValue> = res
                        .orders
                        .iter()
                        .map(|o| order_to_wc_json(o, &settings))
                        .collect();
                    Some(json_list_paged(
                        JsonValue::Array(arr),
                        res.total,
                        res.per_page,
                    ))
                }
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["orders"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let billing: Address = body
                .get("billing")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let shipping: Address = body
                .get("shipping")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let pm = json_str(&body, "payment_method").unwrap_or_else(|| "cod".into());
            let status = json_str(&body, "status").unwrap_or_default();
            let note = json_str(&body, "customer_note").unwrap_or_default();
            let mut items = Vec::new();
            if let Some(arr) = body.get("line_items").and_then(JsonValue::as_array) {
                for li in arr {
                    let pid = json_i64(li, "product_id").unwrap_or(0);
                    let vid = json_i64(li, "variation_id").unwrap_or(0);
                    let qty = json_i64(li, "quantity").unwrap_or(1) as i32;
                    if pid > 0 {
                        items.push((pid, vid, qty));
                    }
                }
            }
            match create_order_direct(cx, billing, shipping, &pm, &status, items, &note) {
                Ok(order) => Some(json_ok(201, order_to_wc_json(&order, &settings))),
                Err(e) => Some(json_err(400, "woocommerce_rest_order_invalid", &e)),
            }
        }
        ["orders", id_str] if req.method == "GET" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid order ID"));
            };
            match get_order(cx, id) {
                Ok(Some(o)) => Some(json_ok(200, order_to_wc_json(&o, &settings))),
                Ok(None) => Some(json_err(
                    404,
                    "woocommerce_rest_shop_order_invalid_id",
                    "Order not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["orders", id_str] if matches!(req.method.as_str(), "PUT" | "PATCH" | "POST") => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid order ID"));
            };
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let status = json_str(&body, "status").unwrap_or_default();
            if status.is_empty() {
                return match get_order(cx, id) {
                    Ok(Some(o)) => Some(json_ok(200, order_to_wc_json(&o, &settings))),
                    Ok(None) => Some(json_err(
                        404,
                        "woocommerce_rest_shop_order_invalid_id",
                        "Order not found",
                    )),
                    Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
                };
            }
            match update_order_status(cx, id, &status, None, "REST API") {
                Ok(o) => Some(json_ok(200, order_to_wc_json(&o, &settings))),
                Err(e) => Some(json_err(400, "woocommerce_rest_order_invalid", &e)),
            }
        }
        ["orders", id_str] if req.method == "DELETE" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid order ID"));
            };
            match delete_order(cx, id) {
                Ok(true) => Some(json_ok(200, json!({"deleted": true, "id": id}))),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_shop_order_invalid_id",
                    "Order not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["orders", id_str, "notes"] if req.method == "GET" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid order ID"));
            };
            match list_order_notes(cx, id) {
                Ok(notes) => Some(json_ok(
                    200,
                    serde_json::to_value(notes).unwrap_or(json!([])),
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["orders", id_str, "notes"] if req.method == "POST" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid order ID"));
            };
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let note = json_str(&body, "note").unwrap_or_default();
            let cust = json_bool(&body, "customer_note").unwrap_or(false);
            match add_order_note(cx, id, "REST API", &note, cust) {
                Ok(n) => Some(json_ok(201, serde_json::to_value(n).unwrap_or(json!({})))),
                Err(e) => Some(json_err(400, "wprs_commerce_error", &e)),
            }
        }
        ["orders", id_str, "refunds"] if req.method == "GET" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid order ID"));
            };
            match list_order_refunds(cx, id) {
                Ok(refs) => {
                    let arr: Vec<JsonValue> = refs
                        .iter()
                        .map(|r| {
                            json!({
                                "id": r.id,
                                "order_id": r.order_id,
                                "amount": cents_to_decimal_str(r.amount_cents, &settings.currency),
                                "reason": r.reason,
                                "refunded_by": r.refunded_by,
                                "restock_items": r.restock_items,
                                "date_created": r.created_at,
                            })
                        })
                        .collect();
                    Some(json_ok(200, JsonValue::Array(arr)))
                }
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["orders", id_str, "refunds"] if req.method == "POST" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid order ID"));
            };
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let custom_amount = json_str(&body, "amount")
                .and_then(|s| parse_decimal_to_cents(&s, &settings.currency));
            let reason = json_str(&body, "reason").unwrap_or_default();
            let restock = json_bool(&body, "restock_items").unwrap_or(true);
            let mut line_items = Vec::new();
            if let Some(arr) = body.get("line_items").and_then(JsonValue::as_array) {
                for li in arr {
                    let order_item_id = json_i64(li, "id").unwrap_or(0);
                    let product_id = json_i64(li, "product_id").unwrap_or(0);
                    let variation_id = json_i64(li, "variation_id").unwrap_or(0);
                    let qty = json_i64(li, "qty")
                        .or_else(|| json_i64(li, "quantity"))
                        .unwrap_or(0) as i32;
                    let refund_total_cents = json_str(li, "refund_total")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0);
                    let refund_tax_cents = json_str(li, "refund_tax")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0);
                    if qty > 0 || refund_total_cents > 0 {
                        line_items.push(crate::orders::RefundLineItem {
                            order_item_id,
                            product_id,
                            variation_id,
                            quantity: qty,
                            refund_total_cents,
                            refund_tax_cents,
                        });
                    }
                }
            }
            let res = if !line_items.is_empty() {
                crate::orders::create_itemized_refund(
                    cx,
                    id,
                    line_items,
                    custom_amount,
                    &reason,
                    restock,
                )
            } else {
                create_refund(cx, id, custom_amount.unwrap_or(0), &reason, restock)
            };
            match res {
                Ok(r) => Some(json_ok(
                    201,
                    json!({
                        "id": r.id,
                        "order_id": r.order_id,
                        "amount": cents_to_decimal_str(r.amount_cents, &settings.currency),
                        "reason": r.reason,
                        "restock_items": r.restock_items,
                        "transaction_id": r.transaction_id,
                        "line_items": r.line_items,
                        "date_created": r.created_at,
                    }),
                )),
                Err(e) => Some(json_err(400, "woocommerce_rest_refund_error", &e)),
            }
        }

        ["orders", id_str, "downloads"] if req.method == "GET" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid order ID"));
            };
            match crate::downloads::list_downloads_for_order(cx, id) {
                Ok(list) => {
                    let arr: Vec<JsonValue> = list
                        .iter()
                        .map(|d| crate::downloads::permission_to_wc_json(d, &site_url))
                        .collect();
                    Some(json_ok(200, JsonValue::Array(arr)))
                }
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        // --- Coupons ---
        ["coupons"] if req.method == "GET" => match list_coupons(cx) {
            Ok(list) => {
                let arr: Vec<JsonValue> = list
                    .iter()
                    .map(|c| coupon_to_wc_json(c, &settings))
                    .collect();
                Some(json_ok(200, JsonValue::Array(arr)))
            }
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["coupons"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let c = coupon_from_json(&body, Coupon::default(), &settings.currency);
            match create_coupon(cx, c) {
                Ok(created) => Some(json_ok(201, coupon_to_wc_json(&created, &settings))),
                Err(e) => Some(json_err(400, "woocommerce_rest_coupon_invalid", &e)),
            }
        }
        ["coupons", id_str] if req.method == "GET" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid coupon ID"));
            };
            match get_coupon(cx, id) {
                Ok(Some(c)) => Some(json_ok(200, coupon_to_wc_json(&c, &settings))),
                Ok(None) => Some(json_err(
                    404,
                    "woocommerce_rest_coupon_invalid_id",
                    "Coupon not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["coupons", id_str] if matches!(req.method.as_str(), "PUT" | "PATCH") => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid coupon ID"));
            };
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let existing = match get_coupon(cx, id) {
                Ok(Some(c)) => c,
                Ok(None) => {
                    return Some(json_err(
                        404,
                        "woocommerce_rest_coupon_invalid_id",
                        "Coupon not found",
                    ));
                }
                Err(e) => return Some(json_err(500, "wprs_commerce_error", &e)),
            };
            let next = coupon_from_json(&body, existing, &settings.currency);
            match update_coupon(cx, next) {
                Ok(c) => Some(json_ok(200, coupon_to_wc_json(&c, &settings))),
                Err(e) => Some(json_err(400, "wprs_commerce_error", &e)),
            }
        }
        ["coupons", id_str] if req.method == "DELETE" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid coupon ID"));
            };
            match delete_coupon(cx, id) {
                Ok(true) => Some(json_ok(200, json!({"deleted": true, "id": id}))),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_coupon_invalid_id",
                    "Coupon not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }

        // --- Taxes, Shipping, Gateways, Settings, Reports, Webhooks, Status ---
        ["taxes"] if req.method == "GET" => match list_tax_rates(cx) {
            Ok(rates) => {
                let arr: Vec<JsonValue> = rates.iter().map(tax_rate_to_wc_json).collect();
                Some(json_ok(200, JsonValue::Array(arr)))
            }
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["taxes"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let rate = TaxRate {
                country: json_str(&body, "country").unwrap_or_default(),
                state: json_str(&body, "state").unwrap_or_default(),
                postcode: json_str(&body, "postcode").unwrap_or_default(),
                city: json_str(&body, "city").unwrap_or_default(),
                rate_bps: json_str(&body, "rate")
                    .and_then(|s| parse_percent_to_bps(&s))
                    .unwrap_or(0),
                name: json_str(&body, "name").unwrap_or_else(|| "Tax".into()),
                priority: json_i64(&body, "priority").unwrap_or(1) as i32,
                compound: json_bool(&body, "compound").unwrap_or(false),
                shipping_taxable: json_bool(&body, "shipping").unwrap_or(true),
                tax_class: json_str(&body, "class").unwrap_or_default(),
                ..Default::default()
            };
            match create_tax_rate(cx, rate) {
                Ok(r) => Some(json_ok(201, tax_rate_to_wc_json(&r))),
                Err(e) => Some(json_err(400, "wprs_commerce_error", &e)),
            }
        }
        ["taxes", id_str] if req.method == "DELETE" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid tax rate ID"));
            };
            match delete_tax_rate(cx, id) {
                Ok(true) => Some(json_ok(200, json!({"deleted": true, "id": id}))),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_tax_invalid_id",
                    "Tax rate not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["shipping", "zones"] if req.method == "GET" => {
            match (list_shipping_zones(cx), list_shipping_methods(cx, None)) {
                (Ok(zones), Ok(methods)) => {
                    let arr: Vec<JsonValue> = zones
                        .iter()
                        .map(|z| shipping_zone_to_wc_json(z, &methods, &settings))
                        .collect();
                    Some(json_ok(200, JsonValue::Array(arr)))
                }
                (Err(e), _) | (_, Err(e)) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["shipping", "zones"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let zone = ShippingZone {
                name: json_str(&body, "name").unwrap_or_default(),
                countries: body
                    .get("countries")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
                states: body
                    .get("states")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
                postcodes: body
                    .get("postcodes")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default(),
                sort_order: json_i64(&body, "order").unwrap_or(0) as i32,
                ..Default::default()
            };
            match create_shipping_zone(cx, zone) {
                Ok(z) => Some(json_ok(201, shipping_zone_to_wc_json(&z, &[], &settings))),
                Err(e) => Some(json_err(400, "wprs_commerce_error", &e)),
            }
        }
        ["shipping", "zones", id_str] if req.method == "DELETE" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid zone ID"));
            };
            match delete_shipping_zone(cx, id) {
                Ok(true) => Some(json_ok(200, json!({"deleted": true, "id": id}))),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_zone_invalid_id",
                    "Shipping zone not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["settings"] if req.method == "GET" => {
            let mut safe = (*settings).clone();
            if !safe.stripe_secret_key.is_empty() {
                safe.stripe_secret_key = "••••••••".into();
            }
            if !safe.stripe_webhook_secret.is_empty() {
                safe.stripe_webhook_secret = "••••••••".into();
            }
            if !safe.paypal_client_secret.is_empty() {
                safe.paypal_client_secret = "••••••••".into();
            }
            if !safe.square_access_token.is_empty() {
                safe.square_access_token = "••••••••".into();
            }
            if !safe.square_webhook_signature_key.is_empty() {
                safe.square_webhook_signature_key = "••••••••".into();
            }
            if !safe.afterpay_secret_key.is_empty() {
                safe.afterpay_secret_key = "••••••••".into();
            }
            if !safe.klarna_password.is_empty() {
                safe.klarna_password = "••••••••".into();
            }
            if !safe.mollie_api_key.is_empty() {
                safe.mollie_api_key = "••••••••".into();
            }
            if !safe.btcpay_api_key.is_empty() {
                safe.btcpay_api_key = "••••••••".into();
            }
            if !safe.btcpay_webhook_secret.is_empty() {
                safe.btcpay_webhook_secret = "••••••••".into();
            }
            Some(json_ok(
                200,
                serde_json::to_value(safe).unwrap_or(json!({})),
            ))
        }
        ["settings"] if matches!(req.method.as_str(), "PUT" | "PATCH" | "POST") => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let mut next = (*settings).clone();
            if let Some(v) = json_str(&body, "currency") {
                next.currency = v.to_ascii_uppercase();
            }
            if let Some(v) = json_str(&body, "store_name") {
                next.store_name = v;
            }
            if let Some(v) = json_str(&body, "store_country") {
                next.store_country = v.to_ascii_uppercase();
            }
            if let Some(v) = json_bool(&body, "taxes_enabled") {
                next.taxes_enabled = v;
            }
            if let Some(v) = json_bool(&body, "prices_include_tax") {
                next.prices_include_tax = v;
            }
            if let Some(v) = json_bool(&body, "shipping_enabled") {
                next.shipping_enabled = v;
            }
            if let Some(v) = json_bool(&body, "guest_checkout") {
                next.guest_checkout = v;
            }
            if let Some(v) = json_bool(&body, "enable_coupons") {
                next.enable_coupons = v;
            }
            match save_settings(cx, &next) {
                Ok(()) => Some(json_ok(
                    200,
                    json!({"saved": true, "currency": next.currency}),
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["reports", "sales"] if req.method == "GET" => match compute_sales_report(cx) {
            Ok(rep) => {
                let total_customers = crate::orders::list_customers(cx)
                    .map(|v| v.len() as i64)
                    .unwrap_or(0);
                let avg_cents = if rep.total_orders > 0 {
                    rep.total_sales_cents / rep.total_orders
                } else {
                    0
                };
                Some(json_ok(
                    200,
                    json!([{
                        "total_sales": cents_to_decimal_str(rep.total_sales_cents, &rep.currency),
                        "net_sales": cents_to_decimal_str(rep.net_sales_cents, &rep.currency),
                        "average_sales": cents_to_decimal_str(avg_cents, &rep.currency),
                        "total_orders": rep.total_orders,
                        "total_items": rep.total_items,
                        "total_tax": cents_to_decimal_str(rep.total_tax_cents, &rep.currency),
                        "total_shipping": cents_to_decimal_str(rep.total_shipping_cents, &rep.currency),
                        "total_refunds": cents_to_decimal_str(rep.total_refunds_cents, &rep.currency),
                        "total_discount": cents_to_decimal_str(rep.total_discount_cents, &rep.currency),
                        "totals_grouped_by": "day",
                        "totals": {},
                        "total_customers": total_customers,
                        "currency": rep.currency,
                        "status_counts": rep.status_counts,
                    }]),
                ))
            }
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["webhooks"] if req.method == "GET" => match list_webhooks(cx) {
            Ok(hooks) => {
                let arr: Vec<JsonValue> = hooks.iter().map(webhook_to_wc_json).collect();
                Some(json_ok(200, JsonValue::Array(arr)))
            }
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["webhooks"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let wh = WebhookRecord {
                name: json_str(&body, "name").unwrap_or_default(),
                topic: json_str(&body, "topic").unwrap_or_else(|| "order.created".into()),
                delivery_url: json_str(&body, "delivery_url").unwrap_or_default(),
                secret: json_str(&body, "secret").unwrap_or_default(),
                status: json_str(&body, "status").unwrap_or_else(|| "active".into()),
                ..Default::default()
            };
            match create_webhook(cx, wh) {
                Ok(created) => Some(json_ok(201, webhook_to_wc_json(&created))),
                Err(e) => Some(json_err(400, "wprs_commerce_error", &e)),
            }
        }
        ["webhooks", id_str] if req.method == "DELETE" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid webhook ID"));
            };
            match delete_webhook(cx, id) {
                Ok(true) => Some(json_ok(200, json!({"deleted": true, "id": id}))),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_webhook_invalid_id",
                    "Webhook not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["system_status"] if req.method == "GET" => {
            Some(handle_system_status(cx, &settings, &site_url))
        }
        _ => Some(json_err(
            404,
            "rest_no_route",
            &format!("No route matched {} {}", req.method, req.route),
        )),
    }
}

fn handle_system_status<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let p = cx.host_table_prefix();
    let table_names = [
        "wc_products",
        "wc_product_variations",
        "wc_product_categories",
        "wc_product_tags",
        "wc_product_reviews",
        "wc_orders",
        "wc_order_items",
        "wc_order_refunds",
        "wc_coupons",
        "wc_tax_rates",
        "wc_shipping_zones",
        "wc_shipping_methods",
        "wc_sessions",
        "wc_customer_profiles",
        "wc_download_permissions",
        "wc_webhooks",
        "wc_scheduled_actions",
    ];
    let mut tables_map = serde_json::Map::new();
    for tbl in table_names {
        let full = format!("{p}{tbl}");
        let entry = match cx.host_db_query(&format!("SELECT COUNT(*) AS cnt FROM {full}")) {
            Ok(rows) => {
                let count = rows.first().and_then(|r| row_i64(r, "cnt")).unwrap_or(0);
                json!({ "exists": true, "rows": count })
            }
            Err(_) => json!({ "exists": false, "rows": 0 }),
        };
        tables_map.insert(full, entry);
    }

    let currency_meta = crate::money::currency_info(&settings.currency);
    let active_gateways: Vec<JsonValue> = enabled_gateways_with_custom(cx, settings)
        .iter()
        .map(gateway_to_wc_json)
        .collect();
    let scheduler_counts = crate::scheduler::count_actions_by_status(cx).unwrap_or_default();

    json_ok(
        200,
        json!({
            "environment": {
                "home_url": site_url,
                "site_url": site_url,
                "engine": "WPRS Commerce",
                "version": crate::WprsCommercePlugin::VERSION,
                "db_driver": cx.host_db_driver(),
                "table_prefix": p,
                "hpos_enabled": true,
                "php_version": "none (native Rust)",
                "wp_version": "6.7 (WPRS)",
            },
            "database": {
                "wc_database_version": crate::schema::SCHEMA_VERSION,
                "database_prefix": p,
                "database_tables": {
                    "woocommerce": tables_map,
                },
            },
            "settings": {
                "currency": settings.currency,
                "currency_symbol": currency_meta.symbol,
                "currency_position": settings.currency_position.as_str(),
                "thousand_separator": settings.thousand_sep,
                "decimal_separator": settings.decimal_sep,
                "taxes_enabled": settings.taxes_enabled,
                "prices_include_tax": settings.prices_include_tax,
                "shipping_enabled": settings.shipping_enabled,
                "guest_checkout": settings.guest_checkout,
                "enable_coupons": settings.enable_coupons,
                "store_country": settings.store_country,
                "store_state": settings.store_state,
            },
            "active_gateways": active_gateways,
            "action_scheduler": scheduler_counts,
        }),
    )
}

// --- Headless Store API (`/wc/store/v1/*`) ---

fn parse_query_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

fn parse_store_price_filter(raw: &str, currency: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains('.') || trimmed.contains(',') {
        parse_decimal_to_cents(trimmed, currency)
    } else {
        trimmed.parse::<i64>().ok()
    }
}

fn parse_store_product_filter(
    req: &PluginRestRequest,
    currency: &str,
) -> (ProductFilter, Option<bool>, Vec<String>) {
    let category_raw = req
        .query_str("category")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let (category_id, category_slug) = match category_raw {
        Some(c) => match c.parse::<i64>() {
            Ok(id) => (Some(id), None),
            Err(_) => (None, Some(c)),
        },
        None => (None, None),
    };

    let on_sale = req.query_str("on_sale").and_then(|s| parse_query_bool(&s));
    let featured = req.query_str("featured").and_then(|s| parse_query_bool(&s));
    let min_price_cents = req
        .query_str("min_price")
        .and_then(|s| parse_store_price_filter(&s, currency));
    let max_price_cents = req
        .query_str("max_price")
        .and_then(|s| parse_store_price_filter(&s, currency));

    let raw_orderby = req.query_str("orderby").unwrap_or_default();
    let order = req
        .query_str("order")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let orderby = match (
        raw_orderby.trim().to_ascii_lowercase().as_str(),
        order.as_str(),
    ) {
        ("price", "desc") | ("price_desc", _) => "price-desc".into(),
        (other, _) => other.to_owned(),
    };

    let stock_statuses: Vec<String> = req
        .query_str("stock_status")
        .map(|raw| {
            raw.split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let page = req
        .query_str("page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = req
        .query_str("per_page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(20)
        .clamp(1, 100);

    let filter = ProductFilter {
        search: req.query_str("search"),
        status: Some("publish".into()),
        category_id,
        category_slug,
        featured,
        on_sale: if on_sale == Some(true) {
            Some(true)
        } else {
            None
        },
        min_price_cents,
        max_price_cents,
        orderby,
        page,
        per_page,
        ..Default::default()
    };

    (filter, on_sale, stock_statuses)
}

fn fetch_all_matching_products<C: PluginHost>(
    cx: &mut C,
    base_filter: &ProductFilter,
) -> Result<Vec<Product>, String> {
    let mut all = Vec::new();
    let mut page = 1usize;
    loop {
        let mut f = base_filter.clone();
        f.page = page;
        f.per_page = 100;
        let res = list_products(cx, &f)?;
        let fetched = res.products.len();
        all.extend(res.products);
        if fetched < 100 || (all.len() as i64) >= res.total {
            break;
        }
        page += 1;
    }
    Ok(all)
}

fn store_currency_affixes(settings: &CommerceSettings, symbol: &str) -> (String, String) {
    match settings.currency_position {
        CurrencyPosition::Left => (symbol.to_owned(), String::new()),
        CurrencyPosition::LeftSpace => (format!("{symbol} "), String::new()),
        CurrencyPosition::Right => (String::new(), symbol.to_owned()),
        CurrencyPosition::RightSpace => (String::new(), format!(" {symbol}")),
    }
}

fn wrap_html_paragraph(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        String::new()
    } else if trimmed.starts_with('<') {
        trimmed.to_owned()
    } else {
        format!("<p>{}</p>", crate::storefront::esc(trimmed))
    }
}

struct StoreProductRenderCtx<'a> {
    base: &'a str,
    settings: &'a CommerceSettings,
    cat_map: HashMap<i64, &'a ProductCategory>,
    info: crate::money::CurrencyInfo,
    prefix: String,
    suffix: String,
}

impl<'a> StoreProductRenderCtx<'a> {
    fn new(site_url: &'a str, settings: &'a CommerceSettings, cats: &'a [ProductCategory]) -> Self {
        let info = crate::money::currency_info(&settings.currency);
        let (prefix, suffix) = store_currency_affixes(settings, info.symbol);
        let cat_map = cats.iter().map(|c| (c.id, c)).collect();
        Self {
            base: site_url.trim_end_matches('/'),
            settings,
            cat_map,
            info,
            prefix,
            suffix,
        }
    }
}

fn build_store_product_json(
    p: &Product,
    tags: &[crate::tags_attrs::ProductTag],
    var_list: &[ProductVariation],
    rctx: &StoreProductRenderCtx<'_>,
) -> JsonValue {
    let base = rctx.base;
    let settings = rctx.settings;
    let info = &rctx.info;
    let prefix = rctx.prefix.as_str();
    let suffix = rctx.suffix.as_str();
    let permalink = format!("{base}/product/{}/", p.slug);
    let active_price = p.active_price_cents();
    let sale_price_val = p.sale_price_cents.unwrap_or(p.regular_price_cents);
    let on_sale = p.is_on_sale();

    let mut images = Vec::with_capacity(usize::from(!p.image_url.is_empty()) + p.gallery.len());
    let mut img_id = 1i64;
    if !p.image_url.is_empty() {
        images.push(json!({
            "id": img_id,
            "src": p.image_url,
            "thumbnail": p.image_url,
            "srcset": "",
            "sizes": "",
            "name": p.name,
            "alt": p.name,
        }));
        img_id += 1;
    }
    for url in &p.gallery {
        if !url.is_empty() {
            images.push(json!({
                "id": img_id,
                "src": url,
                "thumbnail": url,
                "srcset": "",
                "sizes": "",
                "name": p.name,
                "alt": p.name,
            }));
            img_id += 1;
        }
    }

    let prod_cats: Vec<JsonValue> = p
        .category_ids
        .iter()
        .filter_map(|cid| rctx.cat_map.get(cid).copied())
        .map(|c| {
            json!({
                "id": c.id,
                "name": c.name,
                "slug": c.slug,
                "link": format!("{base}/product-category/{}/", c.slug),
            })
        })
        .collect();

    let prod_tags: Vec<JsonValue> = tags
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "name": t.name,
                "slug": t.slug,
                "link": format!("{base}/product-tag/{}/", t.slug),
            })
        })
        .collect();

    let attributes: Vec<JsonValue> = p
        .attributes
        .iter()
        .enumerate()
        .map(|(idx, a)| {
            let terms: Vec<JsonValue> = a
                .options
                .iter()
                .enumerate()
                .map(|(tidx, opt)| {
                    json!({
                        "id": tidx + 1,
                        "name": opt,
                        "slug": crate::catalog::slugify(opt),
                    })
                })
                .collect();
            json!({
                "id": idx + 1,
                "name": a.name,
                "taxonomy": format!("pa_{}", crate::catalog::slugify(&a.name)),
                "has_variations": a.variation,
                "terms": terms,
            })
        })
        .collect();

    let variations: Vec<JsonValue> = if p.product_type == ProductType::Variable {
        var_list
            .iter()
            .map(|v| {
                let attrs: Vec<JsonValue> = v
                    .attributes
                    .iter()
                    .map(|(name, value)| json!({ "name": name, "value": value }))
                    .collect();
                json!({
                    "id": v.id,
                    "attributes": attrs,
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    let price_html = if on_sale {
        format!(
            "<del aria-hidden=\"true\"><span class=\"woocommerce-Price-amount amount\">{}</span></del> <ins><span class=\"woocommerce-Price-amount amount\">{}</span></ins>",
            settings.format_price(p.regular_price_cents),
            settings.format_price(active_price),
        )
    } else {
        format!(
            "<span class=\"woocommerce-Price-amount amount\">{}</span>",
            settings.format_price(active_price),
        )
    };

    let is_in_stock = p.is_in_stock();
    let is_on_backorder = p.stock_status == "onbackorder";
    let stock_class = if is_on_backorder {
        "available-on-backorder"
    } else if is_in_stock {
        "in-stock"
    } else {
        "out-of-stock"
    };
    let low_stock_remaining = if p.manage_stock
        && p.stock_quantity > 0
        && p.stock_quantity <= settings.low_stock_threshold
    {
        Some(p.stock_quantity)
    } else {
        None
    };
    let max_qty = if p.manage_stock && p.stock_quantity > 0 {
        p.stock_quantity
    } else {
        9999
    };
    let add_text = match p.product_type {
        ProductType::Variable => "Select options",
        ProductType::Grouped => "View products",
        ProductType::External => {
            if p.button_text.is_empty() {
                "Buy product"
            } else {
                p.button_text.as_str()
            }
        }
        _ => "Add to cart",
    };

    let weight_str = if p.weight_grams > 0 {
        format!("{:.2}", p.weight_grams as f64 / 1000.0)
    } else {
        String::new()
    };
    let length_str = if p.length_mm > 0 {
        format!("{:.1}", p.length_mm as f64 / 10.0)
    } else {
        String::new()
    };
    let width_str = if p.width_mm > 0 {
        format!("{:.1}", p.width_mm as f64 / 10.0)
    } else {
        String::new()
    };
    let height_str = if p.height_mm > 0 {
        format!("{:.1}", p.height_mm as f64 / 10.0)
    } else {
        String::new()
    };
    let formatted_weight = if weight_str.is_empty() {
        "N/A".to_owned()
    } else {
        format!("{weight_str} {}", settings.weight_unit)
    };
    let formatted_dimensions =
        if length_str.is_empty() && width_str.is_empty() && height_str.is_empty() {
            "N/A".to_owned()
        } else {
            format!(
                "{length_str} x {width_str} x {height_str} {}",
                settings.dimension_unit
            )
        };

    json!({
        "id": p.id,
        "name": p.name,
        "slug": p.slug,
        "parent": 0,
        "type": p.product_type.as_str(),
        "variation": "",
        "permalink": permalink,
        "sku": p.sku,
        "short_description": wrap_html_paragraph(&p.short_description),
        "description": wrap_html_paragraph(&p.description),
        "on_sale": on_sale,
        "prices": {
            "price": active_price.to_string(),
            "regular_price": p.regular_price_cents.to_string(),
            "sale_price": sale_price_val.to_string(),
            "price_range": JsonValue::Null,
            "currency_code": settings.currency,
            "currency_symbol": info.symbol,
            "currency_minor_unit": info.minor_units,
            "currency_decimal_separator": settings.decimal_sep,
            "currency_thousand_separator": settings.thousand_sep,
            "currency_prefix": prefix,
            "currency_suffix": suffix,
        },
        "price_html": price_html,
        "average_rating": if p.review_count == 0 { "0".to_owned() } else { p.rating_average_str() },
        "review_count": p.review_count,
        "images": images,
        "categories": prod_cats,
        "tags": prod_tags,
        "brands": [],
        "attributes": attributes,
        "variations": variations,
        "grouped_products": p.grouped_ids,
        "has_options": matches!(p.product_type, ProductType::Variable | ProductType::Grouped),
        "is_purchasable": p.status == "publish" && p.product_type != ProductType::External,
        "is_in_stock": is_in_stock,
        "is_on_backorder": is_on_backorder,
        "low_stock_remaining": low_stock_remaining,
        "stock_availability": {
            "text": if is_in_stock { "" } else { "Out of stock" },
            "class": stock_class,
        },
        "sold_individually": false,
        "weight": weight_str,
        "dimensions": {
            "length": length_str,
            "width": width_str,
            "height": height_str,
        },
        "formatted_weight": formatted_weight,
        "formatted_dimensions": formatted_dimensions,
        "add_to_cart": {
            "text": add_text,
            "description": format!("Add to cart: &ldquo;{}&rdquo;", p.name),
            "url": format!("/?add-to-cart={}", p.id),
            "single_text": "Add to cart",
            "minimum": 1,
            "maximum": max_qty,
            "multiple_of": 1,
        },
        "is_password_protected": false,
        "extensions": {},
        "_links": {
            "self": [{
                "href": format!("{base}/wp-json/wc/store/v1/products/{}", p.id),
                "targetHints": { "allow": ["GET"] },
            }],
            "collection": [{
                "href": format!("{base}/wp-json/wc/store/v1/products"),
            }],
            "related": [{
                "embeddable": true,
                "href": format!("{base}/wp-json/wc/store/v1/products?related={}&per_page=10", p.id),
            }],
        },
    })
}

pub(crate) fn store_product_to_json<C: PluginHost>(
    cx: &mut C,
    p: &Product,
    site_url: &str,
    settings: &CommerceSettings,
    cats: &[ProductCategory],
) -> JsonValue {
    let rctx = StoreProductRenderCtx::new(site_url, settings, cats);
    let tags = crate::tags_attrs::get_tags_for_products_light(cx, &[p.id])
        .ok()
        .and_then(|mut m| m.remove(&p.id))
        .unwrap_or_default();
    let variations = if p.product_type == ProductType::Variable {
        list_variations(cx, p.id).unwrap_or_default()
    } else {
        Vec::new()
    };
    build_store_product_json(p, &tags, &variations, &rctx)
}

/// Batch-serialize a slice of Store API products using at most 2 DB queries (tags + variations)
/// instead of `2 * N` queries.
pub(crate) fn serialize_store_products_batch<C: PluginHost>(
    cx: &mut C,
    products: &[Product],
    site_url: &str,
    settings: &CommerceSettings,
    cats: &[ProductCategory],
) -> Vec<JsonValue> {
    if products.is_empty() {
        return Vec::new();
    }
    let rctx = StoreProductRenderCtx::new(site_url, settings, cats);

    let all_ids: Vec<i64> = products.iter().map(|p| p.id).collect();
    let var_pids: Vec<i64> = products
        .iter()
        .filter(|p| p.product_type == ProductType::Variable)
        .map(|p| p.id)
        .collect();

    let tags_map = crate::tags_attrs::get_tags_for_products_light(cx, &all_ids).unwrap_or_default();
    let vars_map = if var_pids.is_empty() {
        HashMap::new()
    } else {
        get_variations_for_products(cx, &var_pids).unwrap_or_default()
    };

    let empty_tags: &[crate::tags_attrs::ProductTag] = &[];
    let empty_vars: &[ProductVariation] = &[];
    products
        .iter()
        .map(|p| {
            let tags = tags_map.get(&p.id).map_or(empty_tags, Vec::as_slice);
            let vars = vars_map.get(&p.id).map_or(empty_vars, Vec::as_slice);
            build_store_product_json(p, tags, vars, &rctx)
        })
        .collect()
}

fn handle_store_list_products<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
    site_url: &str,
) -> StoreDispatchResp {
    let (filter, on_sale_opt, stock_statuses) = parse_store_product_filter(req, &settings.currency);
    let cats = match list_categories(cx) {
        Ok(c) => c,
        Err(e) => return store_err(500, "wprs_commerce_error", &e),
    };

    if stock_statuses.is_empty() && on_sale_opt != Some(false) {
        return match list_products(cx, &filter) {
            Ok(res) => {
                let arr =
                    serialize_store_products_batch(cx, &res.products, site_url, settings, &cats);
                store_list_paged(JsonValue::Array(arr), res.total, res.per_page)
            }
            Err(e) => store_err(500, "wprs_commerce_error", &e),
        };
    }

    let mut all = match fetch_all_matching_products(cx, &filter) {
        Ok(prods) => prods,
        Err(e) => return store_err(500, "wprs_commerce_error", &e),
    };
    if on_sale_opt == Some(false) {
        all.retain(|p| !p.is_on_sale());
    }
    if !stock_statuses.is_empty() {
        all.retain(|p| {
            let st = p.stock_status.trim().to_ascii_lowercase();
            stock_statuses.iter().any(|wanted| wanted == &st)
        });
    }

    let total = all.len() as i64;
    let start = (filter.page - 1).saturating_mul(filter.per_page);
    let page_items: Vec<JsonValue> = if start >= all.len() {
        Vec::new()
    } else {
        let end = (start + filter.per_page).min(all.len());
        serialize_store_products_batch(cx, &all[start..end], site_url, settings, &cats)
    };
    store_list_paged(JsonValue::Array(page_items), total, filter.per_page)
}

fn handle_store_collection_data<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let (mut filter, on_sale_opt, _) = parse_store_product_filter(req, &settings.currency);
    filter.min_price_cents = None;
    filter.max_price_cents = None;
    let mut products = match fetch_all_matching_products(cx, &filter) {
        Ok(list) => list,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    if on_sale_opt == Some(false) {
        products.retain(|p| !p.is_on_sale());
    }

    let mut min_price: Option<i64> = None;
    let mut max_price: Option<i64> = None;
    let mut instock = 0i64;
    let mut outofstock = 0i64;
    let mut onbackorder = 0i64;
    let mut rating_buckets = [0i64; 5];

    for p in &products {
        let price = p.active_price_cents();
        min_price = Some(min_price.map_or(price, |m| m.min(price)));
        max_price = Some(max_price.map_or(price, |m| m.max(price)));
        match p.stock_status.trim().to_ascii_lowercase().as_str() {
            "outofstock" => outofstock += 1,
            "onbackorder" => onbackorder += 1,
            _ => instock += 1,
        }
        let rounded_stars = ((p.rating_avg_x100 + 50) / 100).clamp(0, 5) as usize;
        if rounded_stars >= 1 {
            rating_buckets[rounded_stars - 1] += 1;
        }
    }

    let info = crate::money::currency_info(&settings.currency);
    let (prefix, suffix) = match settings.currency_position {
        CurrencyPosition::Left => (info.symbol.to_owned(), String::new()),
        CurrencyPosition::LeftSpace => (format!("{} ", info.symbol), String::new()),
        CurrencyPosition::Right => (String::new(), info.symbol.to_owned()),
        CurrencyPosition::RightSpace => (String::new(), format!(" {}", info.symbol)),
    };
    let rating_counts: Vec<JsonValue> = (1..=5)
        .filter_map(|star| {
            let cnt = rating_buckets[star - 1];
            (cnt > 0).then(|| json!({ "rating": star, "count": cnt }))
        })
        .collect();

    json_ok(
        200,
        json!({
            "price_range": {
                "min_price": min_price.unwrap_or(0).to_string(),
                "max_price": max_price.unwrap_or(0).to_string(),
                "currency_code": settings.currency,
                "currency_symbol": info.symbol,
                "currency_minor_unit": info.minor_units,
                "currency_decimal_separator": settings.decimal_sep,
                "currency_thousand_separator": settings.thousand_sep,
                "currency_prefix": prefix,
                "currency_suffix": suffix,
            },
            "stock_status_counts": [
                { "status": "instock", "count": instock.to_string() },
                { "status": "outofstock", "count": outofstock.to_string() },
                { "status": "onbackorder", "count": onbackorder.to_string() },
            ],
            "attribute_counts": JsonValue::Null,
            "rating_counts": rating_counts,
            "taxonomy_counts": JsonValue::Null,
        }),
    )
}

fn merge_address(target: &mut Address, patch: &JsonValue) {
    if let Some(v) = json_str(patch, "first_name") {
        target.first_name = v;
    }
    if let Some(v) = json_str(patch, "last_name") {
        target.last_name = v;
    }
    if let Some(v) = json_str(patch, "company") {
        target.company = v;
    }
    if let Some(v) = json_str(patch, "address_1") {
        target.address_1 = v;
    }
    if let Some(v) = json_str(patch, "address_2") {
        target.address_2 = v;
    }
    if let Some(v) = json_str(patch, "city") {
        target.city = v;
    }
    if let Some(v) = json_str(patch, "state") {
        target.state = v;
    }
    if let Some(v) = json_str(patch, "postcode") {
        target.postcode = v;
    }
    if let Some(v) = json_str(patch, "country") {
        target.country = v;
    }
    if let Some(v) = json_str(patch, "email") {
        target.email = v;
    }
    if let Some(v) = json_str(patch, "phone") {
        target.phone = v;
    }
}

enum StoreResponseBody {
    Json(JsonValue),
    Raw(Vec<u8>),
}

struct StoreDispatchResp {
    status: u16,
    headers: Vec<(String, String)>,
    body: StoreResponseBody,
}

impl StoreDispatchResp {
    fn from_rest(resp: PluginRestResponse) -> Self {
        Self {
            status: resp.status,
            headers: resp.headers,
            body: StoreResponseBody::Raw(resp.body),
        }
    }

    fn into_rest(self) -> PluginRestResponse {
        match self.body {
            StoreResponseBody::Json(val) => {
                let mut resp = PluginRestResponse::json(
                    self.status,
                    serde_json::to_string(&val).unwrap_or_else(|_| "{}".into()),
                );
                resp.headers.extend(self.headers);
                resp
            }
            StoreResponseBody::Raw(bytes) => PluginRestResponse {
                status: self.status,
                headers: self.headers,
                body: bytes,
            },
        }
    }

    fn into_batch_body(self) -> (u16, Vec<(String, String)>, JsonValue) {
        let mut headers = self.headers;
        let body = match self.body {
            StoreResponseBody::Json(val) => {
                if !headers
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                {
                    headers.insert(
                        0,
                        (
                            "Content-Type".into(),
                            "application/json; charset=UTF-8".into(),
                        ),
                    );
                }
                val
            }
            StoreResponseBody::Raw(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                JsonValue::String(String::from_utf8_lossy(&bytes).into_owned())
            }),
        };
        (self.status, headers, body)
    }
}

fn store_ok(status: u16, value: JsonValue) -> StoreDispatchResp {
    StoreDispatchResp {
        status,
        headers: Vec::new(),
        body: StoreResponseBody::Json(value),
    }
}

fn store_err(status: u16, code: &str, message: &str) -> StoreDispatchResp {
    store_ok(
        status,
        json!({
            "code": code,
            "message": message,
            "data": { "status": status }
        }),
    )
}

fn store_list_paged(items: JsonValue, total: i64, per_page: usize) -> StoreDispatchResp {
    let total_pages = if per_page == 0 {
        1
    } else {
        (total + per_page as i64 - 1) / (per_page as i64)
    };
    let mut resp = store_ok(200, items);
    resp.headers.push(("X-WP-Total".into(), total.to_string()));
    resp.headers
        .push(("X-WP-TotalPages".into(), total_pages.max(1).to_string()));
    resp
}

fn parse_store_body<'a>(
    req: &PluginRestRequest,
    pre_parsed: Option<&'a JsonValue>,
) -> Result<std::borrow::Cow<'a, JsonValue>, StoreDispatchResp> {
    if let Some(val) = pre_parsed {
        return Ok(std::borrow::Cow::Borrowed(val));
    }
    if req.body.is_empty() {
        return Ok(std::borrow::Cow::Owned(json!({})));
    }
    serde_json::from_slice(&req.body)
        .map(std::borrow::Cow::Owned)
        .map_err(|e| store_err(400, "rest_invalid_json", &format!("Invalid JSON body: {e}")))
}

struct StoreRequestCtx<'a> {
    settings: &'a CommerceSettings,
    site_url: &'a str,
    is_https: bool,
    store_nonce: &'a str,
    /// When a batch request minted a fresh session key that has not yet been persisted,
    /// sub-requests using that key can skip the initial DB lookup.
    unpersisted_session_key: Option<&'a str>,
}

fn prefetched_maps(
    loaded: Option<(Product, Option<ProductVariation>)>,
) -> (HashMap<i64, Product>, HashMap<i64, ProductVariation>) {
    let mut prods = HashMap::new();
    let mut vars = HashMap::new();
    if let Some((prod, var_opt)) = loaded {
        prods.insert(prod.id, prod);
        if let Some(var) = var_opt {
            vars.insert(var.id, var);
        }
    }
    (prods, vars)
}

fn handle_wc_store_v1<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> Option<PluginRestResponse> {
    if req.method == "OPTIONS" {
        return Some(json_ok(200, json!({"ok": true})));
    }
    if let Err(e) = ensure_schema(cx) {
        return Some(json_err(500, "wprs_commerce_db_error", &e));
    }

    let settings = load_settings_arc(cx);
    let site_url = cx.host_site_url();
    let is_https = site_url.starts_with("https://");
    let store_nonce = cx.host_create_nonce("wc_store_api");

    // Enforce Store API CSRF protection on all mutating routes (POST/PUT/PATCH/DELETE).
    // Browser / cookie-authenticated callers must present a valid `Nonce` (or `X-WP-Nonce`)
    // header verified against `wc_store_api` or `wp_rest`. Stateless anonymous headless clients
    // authenticating exclusively with a custom `Cart-Token` header may omit the nonce unless one
    // is explicitly provided (in which case it must still be valid).
    if matches!(req.method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE") {
        let provided = req
            .header("nonce")
            .or_else(|| req.header("x-wp-nonce"))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(n) = provided {
            if !cx.host_verify_nonce(n, "wc_store_api") && !cx.host_verify_nonce(n, "wp_rest") {
                return Some(json_err(
                    403,
                    "woocommerce_rest_invalid_nonce",
                    "Invalid Store API nonce.",
                ));
            }
        } else if cx.host_current_user_id() > 0
            || !req.cookies.is_empty()
            || req.header("cart-token").is_none()
        {
            return Some(json_err(
                403,
                "woocommerce_rest_missing_nonce",
                "Missing Store API Nonce header.",
            ));
        }
    }

    let ctx = StoreRequestCtx {
        settings: &settings,
        site_url: &site_url,
        is_https,
        store_nonce: &store_nonce,
        unpersisted_session_key: None,
    };

    dispatch_wc_store_v1(cx, req, &ctx, None).map(StoreDispatchResp::into_rest)
}

fn dispatch_wc_store_v1<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    ctx: &StoreRequestCtx<'_>,
    pre_parsed_body: Option<&JsonValue>,
) -> Option<StoreDispatchResp> {
    if req.method == "OPTIONS" {
        return Some(store_ok(200, json!({"ok": true})));
    }

    let sub = req
        .route
        .strip_prefix("/wc/store/v1")
        .unwrap_or("")
        .trim_matches('/');
    let segs: Vec<&str> = if sub.is_empty() {
        Vec::new()
    } else {
        sub.split('/').collect()
    };

    let settings = ctx.settings;
    let site_url = ctx.site_url;
    let is_https = ctx.is_https;
    let store_nonce = ctx.store_nonce;

    let attach_session = |mut resp: StoreDispatchResp, key: &str, set_cookie: bool| {
        resp.headers.reserve(if set_cookie { 4 } else { 3 });
        resp.headers
            .push(("Cache-Control".into(), "no-store".into()));
        resp.headers.push(("Nonce".into(), store_nonce.to_owned()));
        resp.headers.push(("Cart-Token".into(), key.to_owned()));
        if set_cookie {
            resp.headers
                .push(("Set-Cookie".into(), session_cookie_header(key, is_https)));
        }
        resp
    };

    let load_store_session = |cx: &mut C, session_key: &str, minted: bool| {
        let skip_db = minted || ctx.unpersisted_session_key == Some(session_key);
        load_session_or_new(cx, session_key, skip_db)
    };

    let attach_nonce = |mut resp: StoreDispatchResp| {
        resp.headers.push(("Nonce".into(), store_nonce.to_owned()));
        resp
    };

    match segs.as_slice() {
        ["products"] if req.method == "GET" => Some(attach_nonce(handle_store_list_products(
            cx, req, settings, site_url,
        ))),
        ["products", "collection-data"] if req.method == "GET" => Some(attach_nonce(
            StoreDispatchResp::from_rest(handle_store_collection_data(cx, req, settings)),
        )),
        ["products", "brands"] if req.method == "GET" => {
            Some(attach_nonce(store_ok(200, json!([]))))
        }
        ["products", "export"] if req.method == "GET" => {
            if let Err(r) = require_wc_v3_auth(cx, req, false) {
                return Some(StoreDispatchResp::from_rest(r));
            }
            match crate::csv_io::export_products_csv(cx) {
                Ok(bytes) => Some(StoreDispatchResp::from_rest(PluginRestResponse {
                    status: 200,
                    headers: vec![
                        ("Content-Type".into(), "text/csv; charset=UTF-8".into()),
                        (
                            "Content-Disposition".into(),
                            "attachment; filename=\"wprs-commerce-products.csv\"".into(),
                        ),
                    ],
                    body: bytes,
                })),
                Err(e) => Some(store_err(500, "wprs_commerce_export_error", &e)),
            }
        }
        ["products", "import"] if req.method == "POST" => {
            if let Err(r) = require_wc_v3_auth(cx, req, true) {
                return Some(StoreDispatchResp::from_rest(r));
            }
            let ct = req.content_type.as_deref().unwrap_or("");
            let (csv_text, update_existing) = if ct.contains("json") || pre_parsed_body.is_some() {
                let body = match parse_store_body(req, pre_parsed_body) {
                    Ok(b) => b,
                    Err(r) => return Some(r),
                };
                (
                    json_str(&body, "csv").unwrap_or_default(),
                    json_bool(&body, "update_existing").unwrap_or(true),
                )
            } else {
                (
                    String::from_utf8_lossy(&req.body).into_owned(),
                    req.query_str("update_existing")
                        .is_none_or(|v| v != "0" && v != "false"),
                )
            };
            match crate::csv_io::import_products_csv(cx, &csv_text, update_existing) {
                Ok(report) => Some(store_ok(
                    200,
                    serde_json::to_value(report).unwrap_or(json!({})),
                )),
                Err(e) => Some(store_err(400, "wprs_commerce_import_error", &e)),
            }
        }
        ["products", "categories"] if req.method == "GET" => Some(StoreDispatchResp::from_rest(
            handle_store_list_categories(cx, req, site_url),
        )),
        ["products", "categories", id_str] if req.method == "GET" => Some(
            StoreDispatchResp::from_rest(handle_store_get_category(cx, id_str, site_url)),
        ),
        ["products", "tags"] if req.method == "GET" => Some(StoreDispatchResp::from_rest(
            handle_store_list_tags(cx, req),
        )),
        ["products", "attributes"] if req.method == "GET" => {
            match crate::tags_attrs::list_attributes(cx) {
                Ok(attrs) => {
                    let arr: Vec<JsonValue> = attrs.iter().map(store_attribute_to_json).collect();
                    Some(store_ok(200, JsonValue::Array(arr)))
                }
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", "attributes", id_str] if req.method == "GET" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(store_err(400, "rest_invalid_param", "Invalid attribute ID"));
            };
            match crate::tags_attrs::list_attributes(cx) {
                Ok(attrs) => match attrs.iter().find(|a| a.id == id) {
                    Some(attr) => Some(store_ok(200, store_attribute_to_json(attr))),
                    None => Some(store_err(
                        404,
                        "woocommerce_rest_attribute_invalid_id",
                        "Attribute not found",
                    )),
                },
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", "attributes", id_str, "terms"] if req.method == "GET" => {
            let Ok(attr_id) = id_str.parse::<i64>() else {
                return Some(store_err(400, "rest_invalid_param", "Invalid attribute ID"));
            };
            let attrs = match crate::tags_attrs::list_attributes(cx) {
                Ok(list) => list,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            if !attrs.iter().any(|a| a.id == attr_id) {
                return Some(store_err(
                    404,
                    "woocommerce_rest_attribute_invalid_id",
                    "Attribute not found",
                ));
            }
            match crate::tags_attrs::list_attribute_terms(cx, attr_id) {
                Ok(terms) => {
                    let arr: Vec<JsonValue> = terms
                        .iter()
                        .map(|t| {
                            json!({
                                "id": t.id,
                                "attribute_id": t.attribute_id,
                                "name": t.name,
                                "slug": t.slug,
                                "description": t.description,
                                "parent": 0,
                                "count": 0,
                                "menu_order": t.sort_order,
                            })
                        })
                        .collect();
                    Some(store_ok(200, JsonValue::Array(arr)))
                }
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", "reviews"] if req.method == "GET" => Some(StoreDispatchResp::from_rest(
            handle_store_list_reviews(cx, req),
        )),
        ["products", id_or_slug] if req.method == "GET" => {
            let prod_res = if let Ok(id) = id_or_slug.parse::<i64>() {
                get_product(cx, id)
            } else {
                get_product_by_slug(cx, id_or_slug)
            };
            match (prod_res, list_categories(cx)) {
                (Err(e), _) | (_, Err(e)) => Some(store_err(500, "wprs_commerce_error", &e)),
                (Ok(Some(p)), Ok(cats)) if p.status == "publish" => Some(attach_nonce(store_ok(
                    200,
                    store_product_to_json(cx, &p, site_url, settings, &cats),
                ))),
                (Ok(_), Ok(_)) => Some(store_err(
                    404,
                    "woocommerce_rest_product_invalid_id",
                    "Product not found",
                )),
            }
        }
        ["order", id_str] if req.method == "GET" => Some(StoreDispatchResp::from_rest(
            handle_store_get_order(cx, req, id_str, settings),
        )),
        ["batch"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            Some(handle_store_batch(
                cx,
                req,
                ctx,
                &session_key,
                minted,
                pre_parsed_body,
            ))
        }
        ["cart"] if req.method == "GET" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(bundle) => Some(attach_session(
                    store_ok(
                        200,
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url),
                    ),
                    &session.session_key,
                    minted || session.session_key != session_key,
                )),
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "items"] if req.method == "GET" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(bundle) => {
                    let mut cart_json =
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url);
                    let items = cart_json
                        .as_object_mut()
                        .and_then(|o| o.remove("items"))
                        .unwrap_or_else(|| json!([]));
                    Some(attach_session(
                        store_ok(200, items),
                        &session.session_key,
                        minted || session.session_key != session_key,
                    ))
                }
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "items"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let pid = json_i64(&body, "id")
                .or_else(|| json_i64(&body, "product_id"))
                .unwrap_or(0);
            let vid = json_i64(&body, "variation_id").unwrap_or(0);
            let qty = json_i64(&body, "quantity").unwrap_or(1) as i32;
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            let loaded = match add_to_cart_returning(cx, &mut session, pid, vid, qty) {
                Ok(l) => l,
                Err(e) => return Some(store_err(400, "woocommerce_rest_cart_invalid_item", &e)),
            };
            let (prods, vars) = prefetched_maps(Some(loaded));
            match compute_cart_totals_with_prefetched(cx, &session, settings, prods, vars) {
                Ok(bundle) => {
                    let mut cart_json =
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url);
                    let added_item = cart_json
                        .as_object_mut()
                        .and_then(|o| o.remove("items"))
                        .and_then(|v| match v {
                            JsonValue::Array(arr) => arr.into_iter().find(|it| {
                                it["id"].as_i64() == Some(pid)
                                    && it["variation_id"].as_i64().unwrap_or(0) == vid
                            }),
                            _ => None,
                        })
                        .unwrap_or(cart_json);
                    Some(attach_session(
                        store_ok(201, added_item),
                        &session.session_key,
                        true,
                    ))
                }
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "items", item_key] if req.method == "PUT" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let qty = json_i64(&body, "quantity").unwrap_or(1) as i32;
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            let loaded = match update_cart_item_returning(cx, &mut session, item_key, qty) {
                Ok(l) => l,
                Err(e) => return Some(store_err(400, "woocommerce_rest_cart_invalid_item", &e)),
            };
            let (prods, vars) = prefetched_maps(loaded);
            match compute_cart_totals_with_prefetched(cx, &session, settings, prods, vars) {
                Ok(bundle) => {
                    let mut cart_json =
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url);
                    let item_json = cart_json
                        .as_object_mut()
                        .and_then(|o| o.remove("items"))
                        .and_then(|v| match v {
                            JsonValue::Array(arr) => arr
                                .into_iter()
                                .find(|it| it["key"].as_str() == Some(*item_key)),
                            _ => None,
                        })
                        .unwrap_or_else(|| json!({}));
                    Some(attach_session(
                        store_ok(200, item_json),
                        &session.session_key,
                        minted || session.session_key != session_key,
                    ))
                }
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "items", item_key] if req.method == "DELETE" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            if let Err(e) = remove_cart_item(cx, &mut session, item_key) {
                return Some(store_err(400, "wprs_commerce_error", &e));
            }
            Some(attach_session(
                StoreDispatchResp {
                    status: 204,
                    headers: vec![(
                        "Content-Type".into(),
                        "application/json; charset=UTF-8".into(),
                    )],
                    body: StoreResponseBody::Raw(Vec::new()),
                },
                &session.session_key,
                minted || session.session_key != session_key,
            ))
        }
        ["cart", "coupons"] if req.method == "GET" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(bundle) => {
                    let mut cart_json =
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url);
                    let coupons = cart_json
                        .as_object_mut()
                        .and_then(|o| o.remove("coupons"))
                        .unwrap_or_else(|| json!([]));
                    Some(attach_session(
                        store_ok(200, coupons),
                        &session.session_key,
                        minted || session.session_key != session_key,
                    ))
                }
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "coupons"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let code = json_str(&body, "code").unwrap_or_default();
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            if let Err(e) = apply_coupon_to_cart_with_settings(cx, &mut session, &code, settings) {
                return Some(store_err(400, "woocommerce_rest_cart_coupon_error", &e));
            }
            match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(bundle) => {
                    let mut cart_json =
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url);
                    let found = cart_json
                        .as_object_mut()
                        .and_then(|o| o.remove("coupons"))
                        .and_then(|v| match v {
                            JsonValue::Array(arr) => arr.into_iter().find(|c| {
                                c["code"]
                                    .as_str()
                                    .is_some_and(|s| s.eq_ignore_ascii_case(&code))
                            }),
                            _ => None,
                        })
                        .unwrap_or_else(|| json!({ "code": code }));
                    Some(attach_session(
                        store_ok(201, found),
                        &session.session_key,
                        minted || session.session_key != session_key,
                    ))
                }
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "coupons", code] if req.method == "DELETE" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            if let Err(e) = remove_coupon_from_cart(cx, &mut session, code) {
                return Some(store_err(400, "wprs_commerce_error", &e));
            }
            Some(attach_session(
                StoreDispatchResp {
                    status: 204,
                    headers: vec![(
                        "Content-Type".into(),
                        "application/json; charset=UTF-8".into(),
                    )],
                    body: StoreResponseBody::Raw(Vec::new()),
                },
                &session.session_key,
                minted || session.session_key != session_key,
            ))
        }
        ["cart", "add-item"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let pid = json_i64(&body, "id")
                .or_else(|| json_i64(&body, "product_id"))
                .unwrap_or(0);
            let vid = json_i64(&body, "variation_id").unwrap_or(0);
            let qty = json_i64(&body, "quantity").unwrap_or(1) as i32;
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            let loaded = match add_to_cart_returning(cx, &mut session, pid, vid, qty) {
                Ok(l) => l,
                Err(e) => return Some(store_err(400, "woocommerce_rest_cart_invalid_item", &e)),
            };
            let (prods, vars) = prefetched_maps(Some(loaded));
            match compute_cart_totals_with_prefetched(cx, &session, settings, prods, vars) {
                Ok(bundle) => Some(attach_session(
                    store_ok(
                        201,
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url),
                    ),
                    &session.session_key,
                    true,
                )),
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "update-item"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let key = json_str(&body, "key").unwrap_or_default();
            let qty = json_i64(&body, "quantity").unwrap_or(1) as i32;
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            let loaded = match update_cart_item_returning(cx, &mut session, &key, qty) {
                Ok(l) => l,
                Err(e) => return Some(store_err(400, "woocommerce_rest_cart_invalid_item", &e)),
            };
            let (prods, vars) = prefetched_maps(loaded);
            match compute_cart_totals_with_prefetched(cx, &session, settings, prods, vars) {
                Ok(bundle) => Some(attach_session(
                    store_ok(
                        200,
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url),
                    ),
                    &session.session_key,
                    minted || session.session_key != session_key,
                )),
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "remove-item"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let key = json_str(&body, "key").unwrap_or_default();
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            if let Err(e) = remove_cart_item(cx, &mut session, &key) {
                return Some(store_err(400, "wprs_commerce_error", &e));
            }
            match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(bundle) => Some(attach_session(
                    store_ok(
                        200,
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url),
                    ),
                    &session.session_key,
                    minted || session.session_key != session_key,
                )),
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "apply-coupon"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let code = json_str(&body, "code").unwrap_or_default();
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            if let Err(e) = apply_coupon_to_cart_with_settings(cx, &mut session, &code, settings) {
                return Some(store_err(400, "woocommerce_rest_cart_coupon_error", &e));
            }
            match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(bundle) => Some(attach_session(
                    store_ok(
                        200,
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url),
                    ),
                    &session.session_key,
                    minted || session.session_key != session_key,
                )),
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "remove-coupon"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let code = json_str(&body, "code").unwrap_or_default();
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            if let Err(e) = remove_coupon_from_cart(cx, &mut session, &code) {
                return Some(store_err(400, "wprs_commerce_error", &e));
            }
            match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(bundle) => Some(attach_session(
                    store_ok(
                        200,
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url),
                    ),
                    &session.session_key,
                    minted || session.session_key != session_key,
                )),
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "select-shipping-rate"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let rate_id = json_str(&body, "rate_id").unwrap_or_default();
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            session.chosen_shipping_method = rate_id;
            if let Err(e) = save_session(cx, &mut session) {
                return Some(store_err(500, "wprs_commerce_error", &e));
            }
            match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(bundle) => Some(attach_session(
                    store_ok(
                        200,
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url),
                    ),
                    &session.session_key,
                    minted || session.session_key != session_key,
                )),
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "update-customer"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            if let Some(billing_patch) = body
                .get("billing_address")
                .or_else(|| body.get("billing"))
                .filter(|v| v.is_object())
            {
                merge_address(&mut session.customer.billing, billing_patch);
            }
            if let Some(shipping_patch) = body
                .get("shipping_address")
                .or_else(|| body.get("shipping"))
                .filter(|v| v.is_object())
            {
                merge_address(&mut session.customer.shipping, shipping_patch);
            }
            if let Err(e) = save_session(cx, &mut session) {
                return Some(store_err(500, "wprs_commerce_error", &e));
            }
            match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(bundle) => Some(attach_session(
                    store_ok(
                        200,
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url),
                    ),
                    &session.session_key,
                    true,
                )),
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["cart", "extensions"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let namespace = json_str(&body, "namespace").unwrap_or_default();
            let ns = namespace.trim();
            if ns.is_empty() {
                return Some(store_err(
                    400,
                    "woocommerce_rest_cart_extensions_invalid_namespace",
                    "Missing required 'namespace' parameter.",
                ));
            }
            let data = body.get("data").cloned().unwrap_or_else(|| json!({}));
            let payload_str = serde_json::to_string(&data).unwrap_or_else(|_| "{}".into());
            wprs_sdk::hooks::do_action_dynamic(
                cx,
                &format!("woocommerce_store_api_cart_extension_{ns}"),
                &[wprs_php::Value::String(payload_str.into_bytes())],
            );
            let session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(bundle) => {
                    let mut cart_json =
                        cart_totals_to_store_json(cx, &bundle, &session, settings, site_url);
                    if let Some(obj) = cart_json.as_object_mut() {
                        let mut ext_map = serde_json::Map::new();
                        ext_map.insert(ns.to_owned(), data);
                        obj.insert("extensions".into(), JsonValue::Object(ext_map));
                    }
                    Some(attach_session(
                        store_ok(200, cart_json),
                        &session.session_key,
                        minted || session.session_key != session_key,
                    ))
                }
                Err(e) => Some(store_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["checkout"] if matches!(req.method.as_str(), "GET" | "PUT") => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            let mut customer_note = String::new();
            let mut chosen_payment = String::new();
            if req.method == "PUT" {
                let body = match parse_store_body(req, pre_parsed_body) {
                    Ok(b) => b,
                    Err(r) => return Some(r),
                };
                if let Some(billing_patch) = body
                    .get("billing_address")
                    .or_else(|| body.get("billing"))
                    .filter(|v| v.is_object())
                {
                    merge_address(&mut session.customer.billing, billing_patch);
                }
                if let Some(shipping_patch) = body
                    .get("shipping_address")
                    .or_else(|| body.get("shipping"))
                    .filter(|v| v.is_object())
                {
                    merge_address(&mut session.customer.shipping, shipping_patch);
                }
                if let Some(note) = json_str(&body, "customer_note") {
                    customer_note = note;
                }
                if let Some(pm) = json_str(&body, "payment_method") {
                    chosen_payment = pm;
                }
                let _ = save_session(cx, &mut session);
            }
            let bundle = match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(b) => b,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            let cart_json = cart_totals_to_store_json(cx, &bundle, &session, settings, site_url);
            let gateways: Vec<JsonValue> = enabled_gateways_with_custom(cx, settings)
                .iter()
                .map(gateway_to_wc_json)
                .collect();
            let billing_json = store_billing_address_json(&session.customer.billing, settings);
            let shipping_json = store_shipping_address_json(&session.customer.shipping, settings);
            Some(attach_session(
                store_ok(
                    200,
                    json!({
                        "order_id": 0,
                        "status": "checkout-draft",
                        "order_key": "",
                        "order_number": "0",
                        "customer_note": customer_note,
                        "customer_id": cx.host_current_user_id(),
                        "billing_address": billing_json,
                        "shipping_address": shipping_json,
                        "payment_method": chosen_payment,
                        "payment_result": JsonValue::Null,
                        "additional_fields": {},
                        "__experimentalCart": cart_json,
                        "extensions": {},
                        "payment_methods": gateways,
                    }),
                ),
                &session.session_key,
                minted || req.method == "PUT" || session.session_key != session_key,
            ))
        }
        ["checkout", "stripe-intent"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            let bundle = match compute_cart_totals_with_context(cx, &session, settings) {
                Ok(b) => b,
                Err(e) => return Some(store_err(400, "wprs_commerce_error", &e)),
            };
            let totals = &bundle.totals;
            let email =
                json_str(&body, "email").unwrap_or_else(|| session.customer.billing.email.clone());
            match crate::payments::create_stripe_payment_intent(
                cx,
                totals.total_cents,
                &settings.currency,
                &email,
                None,
                settings,
            ) {
                Ok(intent) => Some(attach_session(
                    store_ok(
                        200,
                        json!({
                            "client_secret": intent.client_secret,
                            "payment_intent_id": intent.payment_intent_id,
                            "publishable_key": intent.publishable_key,
                            "amount_cents": totals.total_cents,
                            "currency": settings.currency,
                        }),
                    ),
                    &session.session_key,
                    minted || session.session_key != session_key,
                )),
                Err(e) => Some(store_err(400, "woocommerce_rest_stripe_error", &e)),
            }
        }
        ["checkout"] if req.method == "POST" => {
            let (session_key, minted) =
                resolve_session_key(cx, &req.cookies, req.header("cart-token"));
            let body = match parse_store_body(req, pre_parsed_body) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let billing: Address = body
                .get("billing_address")
                .or_else(|| body.get("billing"))
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let shipping: Option<Address> = body
                .get("shipping_address")
                .or_else(|| body.get("shipping"))
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let payment_method = json_str(&body, "payment_method").unwrap_or_default();
            let shipping_method = json_str(&body, "shipping_method");
            let customer_note = json_str(&body, "customer_note").unwrap_or_default();
            let stripe_payment_intent_id = json_str(&body, "stripe_payment_intent_id");

            let mut session = match load_store_session(cx, &session_key, minted) {
                Ok(s) => s,
                Err(e) => return Some(store_err(500, "wprs_commerce_error", &e)),
            };
            match place_order_from_cart(
                cx,
                &mut session,
                CheckoutInput {
                    billing,
                    shipping,
                    payment_method,
                    shipping_method,
                    customer_note,
                    created_via: "store-api".into(),
                    stripe_payment_intent_id,
                },
            ) {
                Ok(res) => {
                    let post_cart = compute_cart_totals_with_context(cx, &session, settings)
                        .map(|b| cart_totals_to_store_json(cx, &b, &session, settings, site_url))
                        .unwrap_or_else(|_| json!({}));
                    Some(attach_session(
                        store_ok(
                            200,
                            json!({
                                "order_id": res.order.id,
                                "order_number": res.order.order_number,
                                "order_key": res.order.order_key,
                                "status": res.order.status,
                                "customer_note": res.order.customer_note,
                                "customer_id": res.order.customer_id,
                                "billing_address": store_billing_address_json(&res.order.billing, settings),
                                "shipping_address": store_shipping_address_json(&res.order.shipping, settings),
                                "payment_method": res.order.payment_method,
                                "payment_result": {
                                    "payment_status": if res.order.status == "failed" { "failure" } else { "success" },
                                    "payment_details": [],
                                    "redirect_url": res.redirect_url,
                                },
                                "additional_fields": {},
                                "__experimentalCart": post_cart,
                                "extensions": {},
                                "order": order_to_wc_json(&res.order, settings),
                            }),
                        ),
                        &session.session_key,
                        true,
                    ))
                }
                Err(e) => Some(store_err(400, "woocommerce_rest_checkout_error", &e)),
            }
        }
        _ => Some(store_err(
            404,
            "rest_no_route",
            &format!("No Store API route matched {} {}", req.method, req.route),
        )),
    }
}

fn store_category_to_json(c: &ProductCategory, site_url: &str) -> JsonValue {
    let base = site_url.trim_end_matches('/');
    let permalink = format!("{base}/product-category/{}/", c.slug);
    json!({
        "id": c.id,
        "name": c.name,
        "slug": c.slug,
        "description": c.description,
        "parent": c.parent_id,
        "count": c.count,
        "image": if c.image_url.is_empty() {
            JsonValue::Null
        } else {
            json!({
                "id": 0,
                "src": c.image_url,
                "thumbnail": c.image_url,
                "name": c.name,
                "alt": c.name,
            })
        },
        "review_count": 0,
        "permalink": permalink,
    })
}

fn handle_store_list_categories<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    site_url: &str,
) -> PluginRestResponse {
    let mut cats = match list_categories(cx) {
        Ok(list) => list,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    if let Some(parent_id) = req
        .query_str("parent")
        .and_then(|s| s.trim().parse::<i64>().ok())
    {
        cats.retain(|c| c.parent_id == parent_id);
    }
    if req
        .query_str("hide_empty")
        .and_then(|s| parse_query_bool(&s))
        == Some(true)
    {
        cats.retain(|c| c.count > 0);
    }
    let page = req
        .query_str("page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = req
        .query_str("per_page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(100)
        .clamp(1, 100);
    let total = cats.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let items: Vec<JsonValue> = if start >= cats.len() {
        Vec::new()
    } else {
        cats.iter()
            .skip(start)
            .take(per_page)
            .map(|c| store_category_to_json(c, site_url))
            .collect()
    };
    json_list_paged(JsonValue::Array(items), total, per_page)
}

fn handle_store_get_category<C: PluginHost>(
    cx: &mut C,
    id_str: &str,
    site_url: &str,
) -> PluginRestResponse {
    let Ok(id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid category ID");
    };
    match list_categories(cx) {
        Ok(cats) => match cats.iter().find(|c| c.id == id) {
            Some(cat) => json_ok(200, store_category_to_json(cat, site_url)),
            None => json_err(
                404,
                "woocommerce_rest_term_invalid",
                "Product category not found",
            ),
        },
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

fn handle_store_list_tags<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> PluginRestResponse {
    let mut tags = match crate::tags_attrs::list_tags(cx) {
        Ok(list) => list,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    if req
        .query_str("hide_empty")
        .and_then(|s| parse_query_bool(&s))
        == Some(true)
    {
        tags.retain(|t| t.count > 0);
    }
    let page = req
        .query_str("page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = req
        .query_str("per_page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(100)
        .clamp(1, 100);
    let total = tags.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let items: Vec<JsonValue> = if start >= tags.len() {
        Vec::new()
    } else {
        tags.iter()
            .skip(start)
            .take(per_page)
            .map(crate::tags_attrs::tag_to_wc_json)
            .collect()
    };
    json_list_paged(JsonValue::Array(items), total, per_page)
}

fn store_attribute_to_json(a: &crate::tags_attrs::GlobalAttribute) -> JsonValue {
    let taxonomy = if a.slug.starts_with("pa_") {
        a.slug.clone()
    } else {
        format!("pa_{}", a.slug)
    };
    json!({
        "id": a.id,
        "name": a.name,
        "slug": a.slug,
        "taxonomy": taxonomy,
        "type": a.attr_type,
        "order": a.order_by,
        "order_by": a.order_by,
        "has_archives": false,
    })
}

fn handle_store_list_reviews<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> PluginRestResponse {
    let product_id = req
        .query_str("product_id")
        .or_else(|| req.query_str("product"))
        .and_then(|s| s.trim().parse::<i64>().ok());
    let mut revs = match list_reviews(cx, product_id, Some("approved")) {
        Ok(list) => list,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    if req
        .query_str("order")
        .is_some_and(|o| o.trim().eq_ignore_ascii_case("asc"))
    {
        revs.reverse();
    }
    let page = req
        .query_str("page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = req
        .query_str("per_page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(20)
        .clamp(1, 100);
    let total = revs.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let items: Vec<JsonValue> = if start >= revs.len() {
        Vec::new()
    } else {
        revs.iter()
            .skip(start)
            .take(per_page)
            .map(|r| {
                json!({
                    "id": r.id,
                    "date_created": r.created_at,
                    "formatted_date_created": r.created_at,
                    "product_id": r.product_id,
                    "reviewer": r.reviewer_name,
                    "review": r.review_text,
                    "rating": r.rating,
                    "verified": r.verified_purchase,
                })
            })
            .collect()
    };
    json_list_paged(JsonValue::Array(items), total, per_page)
}

fn store_order_to_json(o: &Order, settings: &CommerceSettings) -> JsonValue {
    let cur = if o.currency.is_empty() {
        settings.currency.as_str()
    } else {
        o.currency.as_str()
    };
    let info = crate::money::currency_info(cur);
    let items: Vec<JsonValue> = o
        .items
        .iter()
        .map(|i| {
            json!({
                "id": i.id,
                "name": i.name,
                "product_id": i.product_id,
                "variation_id": i.variation_id,
                "quantity": i.quantity,
                "sku": i.sku,
                "prices": {
                    "price": i.unit_price_cents.to_string(),
                    "currency_code": cur,
                    "currency_symbol": info.symbol,
                    "currency_minor_unit": info.minor_units,
                },
                "totals": {
                    "line_subtotal": i.subtotal_cents.to_string(),
                    "line_total": i.total_cents.to_string(),
                    "line_total_tax": i.tax_cents.to_string(),
                    "currency_code": cur,
                    "currency_symbol": info.symbol,
                    "currency_minor_unit": info.minor_units,
                }
            })
        })
        .collect();
    let coupons: Vec<JsonValue> = o.coupons.iter().map(|c| json!({ "code": c })).collect();
    json!({
        "id": o.id,
        "order_number": o.order_number,
        "order_key": o.order_key,
        "status": o.status,
        "billing_address": o.billing,
        "shipping_address": o.shipping,
        "items": items,
        "coupons": coupons,
        "totals": {
            "subtotal": o.subtotal_cents.to_string(),
            "total_discount": o.discount_total_cents.to_string(),
            "total_shipping": o.shipping_total_cents.to_string(),
            "total_tax": o.tax_total_cents.to_string(),
            "total_price": o.total_cents.to_string(),
            "total_refund": o.refunded_total_cents.to_string(),
            "currency_code": cur,
            "currency_symbol": info.symbol,
            "currency_minor_unit": info.minor_units,
            "currency_decimal_separator": settings.decimal_sep,
            "currency_thousand_separator": settings.thousand_sep,
        },
        "payment_method": o.payment_method,
        "payment_method_title": o.payment_method_title,
        "customer_note": o.customer_note,
        "date_created": o.created_at,
        "date_modified": o.updated_at,
        "needs_payment": matches!(o.status.as_str(), "pending" | "failed"),
        "needs_shipping": !o.shipping_method.is_empty() || o.shipping_total_cents > 0,
    })
}

fn handle_store_get_order<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    id_str: &str,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let Ok(id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid order ID");
    };
    let key = req
        .query_str("key")
        .or_else(|| req.query_str("order_key"))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let Some(provided_key) = key else {
        return json_err(
            401,
            "woocommerce_rest_invalid_order_key",
            "Missing required 'key' parameter.",
        );
    };
    let order = match get_order(cx, id) {
        Ok(Some(o)) => o,
        Ok(None) => {
            return json_err(404, "woocommerce_rest_invalid_order", "Order not found");
        }
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    if order.order_key.is_empty()
        || !constant_time_eq(provided_key.as_bytes(), order.order_key.as_bytes())
    {
        return json_err(
            403,
            "woocommerce_rest_invalid_order_key",
            "Invalid order key.",
        );
    }
    if let Some(email) = req
        .query_str("billing_email")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        && !email.eq_ignore_ascii_case(&order.billing.email)
    {
        return json_err(
            403,
            "woocommerce_rest_invalid_billing_email",
            "Billing email does not match order.",
        );
    }
    json_ok(200, store_order_to_json(&order, settings))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex_val = |b: u8| -> Option<u8> {
                    match b {
                        b'0'..=b'9' => Some(b - b'0'),
                        b'a'..=b'f' => Some(b - b'a' + 10),
                        b'A'..=b'F' => Some(b - b'A' + 10),
                        _ => None,
                    }
                };
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query_to_php_array(query: &str) -> wprs_php::PhpArray {
    let mut arr = wprs_php::PhpArray::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_k, raw_v) = pair.split_once('=').unwrap_or((pair, ""));
        let k = percent_decode(raw_k);
        let v = percent_decode(raw_v);
        if !k.is_empty() {
            arr.insert(
                wprs_php::Key::from_bytes(k.into_bytes()),
                wprs_php::Value::String(v.into_bytes()),
            );
        }
    }
    arr
}

fn handle_store_batch<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    ctx: &StoreRequestCtx<'_>,
    session_key: &str,
    minted: bool,
    pre_parsed_body: Option<&JsonValue>,
) -> StoreDispatchResp {
    let body = match parse_store_body(req, pre_parsed_body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let Some(requests) = body.get("requests").and_then(JsonValue::as_array) else {
        return store_err(
            400,
            "rest_invalid_param",
            "Missing or invalid 'requests' array.",
        );
    };

    let mut current_session_key = session_key.to_owned();
    let mut should_set_cookie = minted;
    let mut session_unpersisted = minted;
    let mut responses = Vec::with_capacity(requests.len().min(25));

    for item in requests.iter().take(25) {
        let raw_path = json_str(item, "path").unwrap_or_default();
        let trimmed = raw_path.trim();
        let stripped = trimmed
            .strip_prefix("/wp-json")
            .or_else(|| trimmed.strip_prefix("wp-json"))
            .unwrap_or(trimmed);
        let normalized = if stripped.starts_with('/') {
            stripped.to_owned()
        } else {
            format!("/{stripped}")
        };
        let (route_part, query_part) = match normalized.split_once('?') {
            Some((r, q)) => (r.to_owned(), Some(q.to_owned())),
            None => (normalized, None),
        };
        let route_clean = route_part.trim_end_matches('/');
        if route_clean != "/wc/store/v1" && !route_clean.starts_with("/wc/store/v1/") {
            responses.push(json!({
                "status": 400,
                "headers": {},
                "body": {
                    "code": "woocommerce_rest_batch_invalid_path",
                    "message": "Batch sub-request path must start with /wc/store/v1.",
                    "data": { "status": 400 }
                }
            }));
            continue;
        }
        if route_clean == "/wc/store/v1/batch" {
            responses.push(json!({
                "status": 400,
                "headers": {},
                "body": {
                    "code": "woocommerce_rest_batch_nested",
                    "message": "Nested batch requests are not allowed.",
                    "data": { "status": 400 }
                }
            }));
            continue;
        }

        let method = json_str(item, "method")
            .unwrap_or_else(|| "GET".into())
            .trim()
            .to_ascii_uppercase();
        let query = query_part
            .as_deref()
            .map_or_else(wprs_php::PhpArray::new, parse_query_to_php_array);
        let (sub_body, sub_pre_parsed): (Vec<u8>, Option<&JsonValue>) = match item.get("body") {
            Some(JsonValue::Null) | None => (Vec::new(), None),
            Some(JsonValue::String(s)) => (s.as_bytes().to_vec(), None),
            Some(val) => (Vec::new(), Some(val)),
        };
        let content_type = if sub_body.is_empty() && sub_pre_parsed.is_none() {
            None
        } else {
            Some("application/json".into())
        };

        let mut sub_headers: Vec<(String, String)> = Vec::new();
        let mut has_cart_token = false;
        if let Some(hdr_obj) = item.get("headers").and_then(JsonValue::as_object) {
            for (k, v) in hdr_obj {
                let lower = k.to_ascii_lowercase();
                if lower == "cart-token" {
                    has_cart_token = true;
                }
                if let Some(s) = v.as_str() {
                    sub_headers.push((lower, s.to_owned()));
                } else if let Some(first) = v
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(JsonValue::as_str)
                {
                    sub_headers.push((lower, first.to_owned()));
                }
            }
        }
        if !has_cart_token && !current_session_key.is_empty() {
            sub_headers.push(("cart-token".into(), current_session_key.clone()));
        }

        let sub_req = PluginRestRequest {
            method,
            route: route_part,
            query,
            body: sub_body,
            content_type,
            headers: sub_headers,
            cookies: req.cookies.clone(),
        };

        let sub_ctx = StoreRequestCtx {
            settings: ctx.settings,
            site_url: ctx.site_url,
            is_https: ctx.is_https,
            store_nonce: ctx.store_nonce,
            unpersisted_session_key: session_unpersisted.then_some(current_session_key.as_str()),
        };
        let is_mutating_sub = sub_req.method != "GET" && sub_req.method != "HEAD";
        let sub_resp =
            dispatch_wc_store_v1(cx, &sub_req, &sub_ctx, sub_pre_parsed).unwrap_or_else(|| {
                store_err(
                    404,
                    "rest_no_route",
                    &format!(
                        "No Store API route matched {} {}",
                        sub_req.method, sub_req.route
                    ),
                )
            });
        if is_mutating_sub {
            session_unpersisted = false;
        }

        let (sub_status, sub_resp_headers, parsed_body) = sub_resp.into_batch_body();
        let mut resp_headers = serde_json::Map::new();
        for (hk, hv) in sub_resp_headers {
            if hk.eq_ignore_ascii_case("cart-token") && !hv.is_empty() {
                if hv != current_session_key {
                    session_unpersisted = false;
                }
                current_session_key = hv.clone();
            }
            if hk.eq_ignore_ascii_case("set-cookie") {
                should_set_cookie = true;
            }
            resp_headers.insert(hk, JsonValue::String(hv));
        }
        responses.push(json!({
            "status": sub_status,
            "headers": resp_headers,
            "body": parsed_body,
        }));
    }

    let mut resp = store_ok(207, json!({ "responses": responses }));
    resp.headers.reserve(if should_set_cookie { 4 } else { 3 });
    resp.headers
        .push(("Cache-Control".into(), "no-store".into()));
    resp.headers
        .push(("Nonce".into(), ctx.store_nonce.to_owned()));
    resp.headers
        .push(("Cart-Token".into(), current_session_key.clone()));
    if should_set_cookie {
        resp.headers.push((
            "Set-Cookie".into(),
            session_cookie_header(&current_session_key, ctx.is_https),
        ));
    }
    resp
}

fn store_billing_address_json(addr: &Address, settings: &CommerceSettings) -> JsonValue {
    json!({
        "first_name": addr.first_name,
        "last_name": addr.last_name,
        "company": addr.company,
        "address_1": addr.address_1,
        "address_2": addr.address_2,
        "city": addr.city,
        "state": if addr.state.is_empty() { settings.store_state.as_str() } else { addr.state.as_str() },
        "postcode": addr.postcode,
        "country": if addr.country.is_empty() { settings.store_country.as_str() } else { addr.country.as_str() },
        "email": addr.email,
        "phone": addr.phone,
    })
}

fn store_shipping_address_json(addr: &Address, settings: &CommerceSettings) -> JsonValue {
    json!({
        "first_name": addr.first_name,
        "last_name": addr.last_name,
        "company": addr.company,
        "address_1": addr.address_1,
        "address_2": addr.address_2,
        "city": addr.city,
        "state": if addr.state.is_empty() { settings.store_state.as_str() } else { addr.state.as_str() },
        "postcode": addr.postcode,
        "country": if addr.country.is_empty() { settings.store_country.as_str() } else { addr.country.as_str() },
        "phone": addr.phone,
    })
}

fn cart_totals_to_store_json<C: PluginHost>(
    cx: &mut C,
    bundle: &ComputedCartBundle,
    session: &CartSession,
    settings: &CommerceSettings,
    site_url: &str,
) -> JsonValue {
    let t = &bundle.totals;
    let base = site_url.trim_end_matches('/');
    let info = crate::money::currency_info(&t.currency);
    let (prefix, suffix) = store_currency_affixes(settings, info.symbol);
    let precision_mul = 10i64.pow(6u32.saturating_sub(u32::from(info.minor_units)));

    let mut items_weight = 0i64;
    let mut items = Vec::with_capacity(t.lines.len());
    for l in &t.lines {
        let prod = bundle.products.get(&l.product_id);
        let variation_rec = (l.variation_id > 0)
            .then(|| bundle.variations.get(&l.variation_id))
            .flatten();
        let reg_cents = variation_rec
            .map(|v| v.regular_price_cents)
            .or_else(|| prod.map(|p| p.regular_price_cents))
            .unwrap_or(l.unit_price_cents)
            .max(l.unit_price_cents);
        let sale_cents = variation_rec
            .and_then(|v| v.sale_price_cents)
            .or_else(|| prod.and_then(|p| p.sale_price_cents))
            .unwrap_or(l.unit_price_cents);
        let short_desc = prod
            .map(|p| wrap_html_paragraph(&p.short_description))
            .unwrap_or_default();
        let desc = prod
            .map(|p| wrap_html_paragraph(&p.description))
            .unwrap_or_default();
        let max_qty = prod
            .filter(|p| p.manage_stock && p.stock_quantity > 0)
            .map_or(9999, |p| p.stock_quantity);
        let backorders_allowed =
            prod.is_some_and(|p| p.backorders == "yes" || p.backorders == "notify");
        let show_backorder_badge =
            prod.is_some_and(|p| p.stock_status == "onbackorder" && p.backorders == "notify");
        let low_stock_remaining = prod.and_then(|p| {
            (p.manage_stock
                && p.stock_quantity > 0
                && p.stock_quantity <= settings.low_stock_threshold)
                .then_some(p.stock_quantity)
        });
        let catalog_visibility = prod
            .map(|p| p.catalog_visibility.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("visible");
        let item_type = if l.variation_id > 0 {
            "variation"
        } else {
            prod.map(|p| p.product_type.as_str()).unwrap_or("simple")
        };
        if let Some(p) = prod {
            items_weight += i64::from(p.weight_grams) * i64::from(l.quantity);
        }
        let images = if l.image_url.is_empty() {
            Vec::new()
        } else {
            vec![json!({
                "id": 1,
                "src": l.image_url,
                "thumbnail": l.image_url,
                "srcset": "",
                "sizes": "",
                "name": l.name,
                "alt": l.name,
            })]
        };
        let variation_arr: Vec<JsonValue> = if l.variation_label.is_empty() {
            Vec::new()
        } else {
            l.variation_label
                .split(',')
                .filter_map(|part| {
                    let (k, v) = part.split_once(':')?;
                    Some(json!({
                        "raw_attribute": k.trim(),
                        "attribute": k.trim(),
                        "value": v.trim(),
                    }))
                })
                .collect()
        };
        let line_discount_share = if t.subtotal_cents > 0 && t.discount_total_cents > 0 {
            (l.line_subtotal_cents * t.discount_total_cents) / t.subtotal_cents
        } else {
            0
        };
        let line_total = (l.line_subtotal_cents - line_discount_share).max(0);
        items.push(json!({
            "key": l.key,
            "parent_item_key": JsonValue::Null,
            "id": l.product_id,
            "variation_id": l.variation_id,
            "type": item_type,
            "quantity": l.quantity,
            "quantity_limits": {
                "minimum": 1,
                "maximum": max_qty,
                "multiple_of": 1,
                "editable": true,
            },
            "name": l.name,
            "short_description": short_desc,
            "description": desc,
            "sku": l.sku,
            "low_stock_remaining": low_stock_remaining,
            "backorders_allowed": backorders_allowed,
            "show_backorder_badge": show_backorder_badge,
            "sold_individually": false,
            "permalink": format!("{base}/product/{}/", l.slug),
            "images": images,
            "variation": variation_arr,
            "item_data": [],
            "prices": {
                "price": l.unit_price_cents.to_string(),
                "regular_price": reg_cents.to_string(),
                "sale_price": sale_cents.to_string(),
                "price_range": JsonValue::Null,
                "currency_code": t.currency,
                "currency_symbol": info.symbol,
                "currency_minor_unit": info.minor_units,
                "currency_decimal_separator": settings.decimal_sep,
                "currency_thousand_separator": settings.thousand_sep,
                "currency_prefix": prefix,
                "currency_suffix": suffix,
                "raw_prices": {
                    "precision": 6,
                    "price": (l.unit_price_cents * precision_mul).to_string(),
                    "regular_price": (reg_cents * precision_mul).to_string(),
                    "sale_price": (sale_cents * precision_mul).to_string(),
                },
                "formatted": settings.format_price(l.unit_price_cents),
            },
            "totals": {
                "line_subtotal": l.line_subtotal_cents.to_string(),
                "line_subtotal_tax": "0",
                "line_total": line_total.to_string(),
                "line_total_tax": "0",
                "currency_code": t.currency,
                "currency_symbol": info.symbol,
                "currency_minor_unit": info.minor_units,
                "currency_decimal_separator": settings.decimal_sep,
                "currency_thousand_separator": settings.thousand_sep,
                "currency_prefix": prefix,
                "currency_suffix": suffix,
                "formatted": settings.format_price(line_total),
            },
            "catalog_visibility": catalog_visibility,
            "extensions": {},
        }));
    }

    let coupons: Vec<JsonValue> = t
        .coupons
        .iter()
        .map(|c| {
            let dtype = bundle
                .coupon_types
                .get(&c.code.to_ascii_uppercase())
                .map(String::as_str)
                .unwrap_or("fixed_cart");
            json!({
                "code": c.code.to_ascii_lowercase(),
                "discount_type": dtype,
                "totals": {
                    "total_discount": c.discount_cents.to_string(),
                    "total_discount_tax": "0",
                    "currency_code": t.currency,
                    "currency_symbol": info.symbol,
                    "currency_minor_unit": info.minor_units,
                    "currency_decimal_separator": settings.decimal_sep,
                    "currency_thousand_separator": settings.thousand_sep,
                    "currency_prefix": prefix,
                    "currency_suffix": suffix,
                },
                "discount_cents": c.discount_cents,
                "discount_formatted": settings.format_price(c.discount_cents),
                "free_shipping": c.free_shipping,
            })
        })
        .collect();

    let shipping_packages: Vec<JsonValue> = if t.needs_shipping && !t.shipping_rates.is_empty() {
        let dest = if session.customer.shipping.is_empty() {
            &session.customer.billing
        } else {
            &session.customer.shipping
        };
        let chosen_id = t
            .chosen_shipping
            .as_ref()
            .map(|r| r.id.as_str())
            .unwrap_or("");
        let pkg_items: Vec<JsonValue> = t
            .lines
            .iter()
            .filter(|l| !l.virtual_product)
            .map(|l| json!({ "key": l.key, "name": l.name, "quantity": l.quantity }))
            .collect();
        let pkg_rates: Vec<JsonValue> = t
            .shipping_rates
            .iter()
            .map(|r| {
                json!({
                    "rate_id": r.id,
                    "name": r.label,
                    "description": "",
                    "delivery_time": "",
                    "price": r.cost_cents.to_string(),
                    "taxes": "0",
                    "instance_id": r.method_id,
                    "method_id": r.method_type,
                    "meta_data": [],
                    "selected": r.id == chosen_id,
                    "currency_code": t.currency,
                    "currency_symbol": info.symbol,
                    "currency_minor_unit": info.minor_units,
                    "currency_decimal_separator": settings.decimal_sep,
                    "currency_thousand_separator": settings.thousand_sep,
                    "currency_prefix": prefix,
                    "currency_suffix": suffix,
                })
            })
            .collect();
        vec![json!({
            "package_id": 0,
            "name": "Shipping",
            "destination": {
                "address_1": dest.address_1,
                "address_2": dest.address_2,
                "city": dest.city,
                "state": if dest.state.is_empty() { settings.store_state.as_str() } else { dest.state.as_str() },
                "postcode": dest.postcode,
                "country": if dest.country.is_empty() { settings.store_country.as_str() } else { dest.country.as_str() },
            },
            "items": pkg_items,
            "shipping_rates": pkg_rates,
        })]
    } else {
        Vec::new()
    };

    let tax_lines: Vec<JsonValue> = t
        .tax_lines
        .iter()
        .map(|tl| {
            json!({
                "name": tl.name,
                "price": tl.amount_cents.to_string(),
                "rate": format!("{:.2}%", tl.rate_bps as f64 / 100.0),
            })
        })
        .collect();

    let payment_methods = enabled_gateway_ids_with_custom(cx, settings);

    let total_shipping_val = if t.needs_shipping {
        JsonValue::String(t.shipping_total_cents.to_string())
    } else {
        JsonValue::Null
    };
    let total_shipping_tax_val = if t.needs_shipping {
        JsonValue::String("0".into())
    } else {
        JsonValue::Null
    };

    json!({
        "items": items,
        "coupons": coupons,
        "fees": [],
        "totals": {
            "total_items": t.subtotal_cents.to_string(),
            "total_items_tax": "0",
            "total_fees": "0",
            "total_fees_tax": "0",
            "total_discount": t.discount_total_cents.to_string(),
            "total_discount_tax": "0",
            "total_shipping": total_shipping_val,
            "total_shipping_tax": total_shipping_tax_val,
            "total_price": t.total_cents.to_string(),
            "total_tax": t.tax_total_cents.to_string(),
            "tax_lines": tax_lines,
            "currency_code": t.currency,
            "currency_symbol": info.symbol,
            "currency_minor_unit": info.minor_units,
            "currency_decimal_separator": settings.decimal_sep,
            "currency_thousand_separator": settings.thousand_sep,
            "currency_prefix": prefix,
            "currency_suffix": suffix,
            "formatted_subtotal": settings.format_price(t.subtotal_cents),
            "formatted_discount": settings.format_price(t.discount_total_cents),
            "formatted_shipping": settings.format_price(t.shipping_total_cents),
            "formatted_tax": settings.format_price(t.tax_total_cents),
            "formatted_total": settings.format_price(t.total_cents),
        },
        "shipping_address": store_shipping_address_json(&session.customer.shipping, settings),
        "billing_address": store_billing_address_json(&session.customer.billing, settings),
        "needs_payment": t.total_cents > 0,
        "needs_shipping": t.needs_shipping,
        "payment_requirements": ["products"],
        "has_calculated_shipping": t.needs_shipping && !t.shipping_rates.is_empty(),
        "shipping_rates": shipping_packages,
        "chosen_shipping": t.chosen_shipping,
        "items_count": t.item_count,
        "items_weight": items_weight,
        "cross_sells": [],
        "errors": [],
        "payment_methods": payment_methods,
        "extensions": {},
    })
}

fn product_from_json(body: &JsonValue, mut p: Product, currency: &str) -> Product {
    if let Some(v) = json_str(body, "name") {
        p.name = v;
    }
    if let Some(v) = json_str(body, "slug") {
        p.slug = v;
    }
    if let Some(v) = json_str(body, "type") {
        p.product_type = ProductType::parse(&v);
    }
    if let Some(v) = json_str(body, "status") {
        p.status = v;
    }
    if let Some(v) = json_str(body, "sku") {
        p.sku = v;
    }
    if let Some(v) = json_str(body, "regular_price")
        && let Some(cents) = parse_decimal_to_cents(&v, currency)
    {
        p.regular_price_cents = cents;
    }
    if let Some(sale_v) = body.get("sale_price") {
        if let Some(s) = sale_v.as_str() {
            p.sale_price_cents = parse_decimal_to_cents(s, currency);
        } else if sale_v.is_null() {
            p.sale_price_cents = None;
        }
    }
    if let Some(v) = json_str(body, "description") {
        p.description = v;
    }
    if let Some(v) = json_str(body, "short_description") {
        p.short_description = v;
    }
    if let Some(v) = json_bool(body, "manage_stock") {
        p.manage_stock = v;
    }
    if let Some(v) = json_i64(body, "stock_quantity") {
        p.stock_quantity = v as i32;
    }
    if let Some(v) = json_str(body, "stock_status") {
        p.stock_status = v;
    }
    if let Some(v) = json_str(body, "backorders") {
        p.backorders = v;
    }
    if let Some(v) = json_bool(body, "virtual") {
        p.virtual_product = v;
    }
    if let Some(v) = json_bool(body, "downloadable") {
        p.downloadable = v;
    }
    if let Some(v) = json_bool(body, "featured") {
        p.featured = v;
    }
    if let Some(v) = json_str(body, "tax_status") {
        p.tax_status = v;
    }
    if let Some(v) = json_str(body, "tax_class") {
        p.tax_class = v;
    }
    if let Some(v) = json_str(body, "external_url") {
        p.external_url = v;
    }
    if let Some(v) = json_str(body, "button_text") {
        p.button_text = v;
    }
    if let Some(arr) = body.get("categories").and_then(JsonValue::as_array) {
        let mut ids = Vec::new();
        for c in arr {
            if let Some(id) = json_i64(c, "id").or_else(|| c.as_i64()) {
                ids.push(id);
            }
        }
        p.category_ids = ids;
    }
    if let Some(arr) = body.get("images").and_then(JsonValue::as_array) {
        let srcs: Vec<String> = arr.iter().filter_map(|img| json_str(img, "src")).collect();
        if let Some((first, rest)) = srcs.split_first() {
            p.image_url = first.clone();
            p.gallery = rest.to_vec();
            p.gallery_urls = rest.to_vec();
        }
    }
    if let Some(v) = json_str(body, "date_on_sale_from") {
        p.sale_start = v.clone();
        p.date_on_sale_from = v;
    }
    if let Some(v) = json_str(body, "date_on_sale_to") {
        p.sale_end = v.clone();
        p.date_on_sale_to = v;
    }
    if let Some(arr) = body.get("grouped_products").and_then(JsonValue::as_array) {
        p.grouped_ids = arr
            .iter()
            .filter_map(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
            })
            .filter(|&id| id > 0)
            .collect();
    }
    if let Some(arr) = body.get("attributes").and_then(JsonValue::as_array) {
        let mut attrs = Vec::new();
        for item in arr {
            if let Some(name) = json_str(item, "name") {
                let options: Vec<String> = item
                    .get("options")
                    .and_then(JsonValue::as_array)
                    .map(|opts| {
                        opts.iter()
                            .filter_map(|o| match o {
                                JsonValue::String(s) => Some(s.clone()),
                                JsonValue::Number(n) => Some(n.to_string()),
                                _ => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                attrs.push(ProductAttribute {
                    name,
                    options,
                    visible: json_bool(item, "visible").unwrap_or(true),
                    variation: json_bool(item, "variation").unwrap_or(false),
                });
            }
        }
        p.attributes = attrs;
    }
    p
}

fn coupon_from_json(body: &JsonValue, mut c: Coupon, currency: &str) -> Coupon {
    if let Some(v) = json_str(body, "code") {
        c.code = v;
    }
    if let Some(v) = json_str(body, "discount_type") {
        c.discount_type = DiscountType::parse(&v);
    }
    if let Some(v) = json_str(body, "amount") {
        c.amount = match c.discount_type {
            DiscountType::Percent => parse_percent_to_bps(&v).unwrap_or(0),
            _ => parse_decimal_to_cents(&v, currency).unwrap_or(0),
        };
    }
    if let Some(v) = json_str(body, "description") {
        c.description = v;
    }
    if let Some(v) = json_str(body, "minimum_amount") {
        c.minimum_amount_cents = parse_decimal_to_cents(&v, currency).unwrap_or(0);
    }
    if let Some(v) = json_str(body, "maximum_amount") {
        c.maximum_amount_cents = parse_decimal_to_cents(&v, currency).unwrap_or(0);
    }
    if let Some(v) = json_bool(body, "individual_use") {
        c.individual_use = v;
    }
    if let Some(v) = json_bool(body, "free_shipping") {
        c.free_shipping = v;
    }
    if let Some(v) = json_i64(body, "usage_limit") {
        c.usage_limit = v as i32;
    }
    if let Some(v) = json_i64(body, "usage_limit_per_user") {
        c.usage_limit_per_user = v as i32;
    }
    if let Some(v) = json_bool(body, "exclude_sale_items") {
        c.exclude_sale_items = v;
    }
    if let Some(arr) = body.get("email_restrictions").and_then(JsonValue::as_array) {
        c.email_restrictions = arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
    }
    if let Some(arr) = body.get("product_ids").and_then(JsonValue::as_array) {
        c.product_ids = arr.iter().filter_map(JsonValue::as_i64).collect();
    }
    if let Some(arr) = body
        .get("excluded_product_ids")
        .and_then(JsonValue::as_array)
    {
        c.excluded_product_ids = arr.iter().filter_map(JsonValue::as_i64).collect();
    }
    if let Some(arr) = body.get("product_categories").and_then(JsonValue::as_array) {
        c.category_ids = arr.iter().filter_map(JsonValue::as_i64).collect();
    }
    if let Some(arr) = body
        .get("excluded_product_categories")
        .and_then(JsonValue::as_array)
    {
        c.excluded_category_ids = arr.iter().filter_map(JsonValue::as_i64).collect();
    }
    if let Some(v) = json_str(body, "date_expires") {
        c.expires_at = v;
    }
    if let Some(v) = json_str(body, "status") {
        c.status = v;
    }
    c
}
